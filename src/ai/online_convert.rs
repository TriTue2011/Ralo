//! Pure-Rust web document conversion, robots.txt/sitemap parsing, and URL helpers for online knowledge-base ingestion.

use std::collections::HashSet;
use std::fmt::Write as _;

use reqwest::Url;
use serde_json::Value;
use sha2::{Digest, Sha256};

const MAX_DOM_DEPTH: usize = 256_usize;
const MAX_JSON_DEPTH: usize = 5_usize;
const MAX_FILENAME_LEN: usize = 120_usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtmlConvertOutput {
    pub markdown: String,
    pub visible_chars: usize,
    pub script_count: usize,
    pub is_spa: bool,
    pub links: Vec<String>,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertOutcome {
    Markdown(String),
    NeedsJs {
        visible_chars: usize,
        script_count: usize,
    },
    UnsupportedPdf,
    UnsupportedContentType(String),
    Empty,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RobotsRules {
    pub disallow: Vec<String>,
    pub allow: Vec<String>,
    pub sitemaps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SitemapKind {
    UrlSet(Vec<String>),
    SitemapIndex(Vec<String>),
}

/// Rewrites public Google Docs and Sheets URLs into their plain-text or CSV export URLs.
pub fn rewrite_public_doc_url(url: &Url) -> Option<Url> {
    if !url.scheme().eq_ignore_ascii_case("http") && !url.scheme().eq_ignore_ascii_case("https") {
        return None;
    }
    let host = url.host_str()?;
    if !host.eq_ignore_ascii_case("docs.google.com") {
        return None;
    }

    let mut segs = url.path_segments()?;
    let kind = segs.next()?;
    let marker = segs.next()?;
    let doc_id = segs.next()?;
    if marker != "d" || !is_valid_google_doc_id(doc_id) {
        return None;
    }

    match kind {
        "document" => {
            let exported = format!("https://docs.google.com/document/d/{doc_id}/export?format=txt");
            Url::parse(&exported).ok()
        }
        "spreadsheets" => {
            let mut gid: Option<String> = None;
            for (k, v) in url.query_pairs() {
                if k == "gid" && !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
                    gid = Some(v.into_owned());
                    break;
                }
            }
            if gid.is_none()
                && let Some(frag) = url.fragment()
            {
                for part in frag.split('&') {
                    let clean = part.trim_start_matches('?');
                    if let Some(val) = clean.strip_prefix("gid=")
                        && !val.is_empty()
                        && val.bytes().all(|b| b.is_ascii_digit())
                    {
                        gid = Some(val.to_owned());
                        break;
                    }
                }
            }
            let mut exported =
                format!("https://docs.google.com/spreadsheets/d/{doc_id}/export?format=csv");
            if let Some(g) = gid {
                exported.push_str("&gid=");
                exported.push_str(&g);
            }
            Url::parse(&exported).ok()
        }
        _ => None,
    }
}

fn is_valid_google_doc_id(id: &str) -> bool {
    (8_usize..=128_usize).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Converts an HTML document into clean Markdown, counts visible characters and scripts, and extracts same-origin links.
pub fn convert_html_to_markdown(html: &str, base_url: &Url) -> HtmlConvertOutput {
    let clean_html = html.strip_prefix('\u{FEFF}').unwrap_or(html);
    let parsed = parse_html_tree(clean_html);

    let mut links = Vec::new();
    let mut seen_links = HashSet::new();
    collect_links_from_nodes(&parsed.nodes, base_url, &mut seen_links, &mut links);

    let main_nodes = select_main_nodes(&parsed.nodes);

    let mut visible_chars: usize = 0_usize;
    count_visible_chars(main_nodes, &mut visible_chars);

    let structured = extract_structured_product(&parsed.json_ld_blocks, &parsed.meta_tags);
    let main_h1 = extract_first_h1(main_nodes);
    // Máy chủ đã gửi sẵn nội dung (dữ liệu sản phẩm có cấu trúc hoặc tiêu đề h1) ⇒ không phải vỏ SPA,
    // kể cả khi trang ngắn (trang sản phẩm chỉ có tên + giá).
    let has_server_content = structured.is_some() || main_h1.is_some();
    let title = main_h1
        .or_else(|| structured.as_ref().and_then(|p| p.name.clone()))
        .or_else(|| parsed.head_title.clone())
        .unwrap_or_default();

    let mut raw_md = String::new();
    render_nodes(main_nodes, base_url, &mut raw_md);
    let body_markdown = normalize_markdown_newlines(&raw_md);

    let markdown = match structured {
        Some(card) => {
            let card_text = card.format_card();
            if body_markdown.is_empty() {
                card_text
            } else {
                format!("{card_text}\n\n{body_markdown}")
            }
        }
        None => body_markdown,
    };

    let script_count = parsed.script_count;
    let is_spa = !has_server_content
        && ((visible_chars < 200_usize && script_count >= 2_usize)
            || (visible_chars < 40_usize && script_count >= 1_usize));

    HtmlConvertOutput {
        markdown,
        visible_chars,
        script_count,
        is_spa,
        links,
        title,
    }
}

#[derive(Debug, Clone)]
enum HtmlNode {
    Element(HtmlElement),
    Text(String),
}

#[derive(Debug, Clone)]
struct HtmlElement {
    tag: String,
    attrs: Vec<(String, String)>,
    children: Vec<HtmlNode>,
}

impl HtmlElement {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

struct ParsedHtml {
    nodes: Vec<HtmlNode>,
    script_count: usize,
    json_ld_blocks: Vec<String>,
    meta_tags: Vec<(String, String)>,
    head_title: Option<String>,
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw_text_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "template" | "title" | "textarea"
    )
}

fn is_dropped_render_tag(tag: &str) -> bool {
    matches!(
        tag,
        "head"
            | "script"
            | "style"
            | "noscript"
            | "svg"
            | "nav"
            | "header"
            | "footer"
            | "aside"
            | "form"
            | "iframe"
            | "template"
            | "canvas"
            | "dialog"
    )
}

fn is_noise_token(tok: &str) -> bool {
    matches!(
        tok,
        "related"
            | "upsell"
            | "upsells"
            | "up-sell"
            | "cross-sell"
            | "cross-sells"
            | "crosssell"
            | "crosssells"
            | "you-may-like"
            | "recommended-products"
            | "similar-products"
            | "also-bought"
            | "box-products-related"
            | "related-products"
            | "sidebar"
            | "widget-area"
            | "main-menu"
            | "mobile-menu"
            | "menu_mobile"
            | "breadcrumb"
            | "breadcrumbs"
            | "rank-math-breadcrumb"
            | "cookie-banner"
            | "cookie-notice"
            | "social-share"
            | "product-share"
    )
}

fn is_noise_subpart(part: &str) -> bool {
    matches!(
        part,
        "related"
            | "upsell"
            | "upsells"
            | "crosssell"
            | "crosssells"
            | "sidebar"
            | "breadcrumb"
            | "breadcrumbs"
    )
}

fn is_noise_element(el: &HtmlElement) -> bool {
    if matches!(el.tag.as_str(), "html" | "body" | "main" | "article") {
        return false;
    }

    if let Some(aria_hidden) = el.attr("aria-hidden")
        && aria_hidden.trim().eq_ignore_ascii_case("true")
    {
        return true;
    }

    if let Some(role) = el.attr("role") {
        let role_lower = role.trim().to_ascii_lowercase();
        if matches!(
            role_lower.as_str(),
            "navigation" | "banner" | "contentinfo" | "complementary" | "search"
        ) {
            return true;
        }
    }

    for attr_name in ["class", "id"] {
        if let Some(val) = el.attr(attr_name) {
            for raw_tok in val.split_ascii_whitespace() {
                let tok = raw_tok.to_ascii_lowercase();
                let normalized_tok = tok.replace('_', "-");
                if is_noise_token(&tok)
                    || is_noise_token(&normalized_tok)
                    || normalized_tok.contains("cross-sell")
                    || normalized_tok.contains("up-sell")
                {
                    return true;
                }
                let skip_sidebar_subpart = normalized_tok.ends_with("-sidebar")
                    && (normalized_tok.starts_with("has-")
                        || normalized_tok.starts_with("no-")
                        || normalized_tok.starts_with("with-")
                        || normalized_tok.starts_with("without-"));
                for part in tok.split(['-', '_']) {
                    if skip_sidebar_subpart && part == "sidebar" {
                        continue;
                    }
                    if is_noise_subpart(part) {
                        return true;
                    }
                }
            }
        }
    }

    false
}

fn is_link_excluded_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "svg" | "form" | "template"
    )
}

fn is_block_tag_closing_p(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

fn is_p_scope_boundary(tag: &str) -> bool {
    matches!(
        tag,
        "div"
            | "li"
            | "td"
            | "th"
            | "dd"
            | "dt"
            | "blockquote"
            | "section"
            | "article"
            | "main"
            | "aside"
            | "nav"
            | "header"
            | "footer"
            | "form"
            | "body"
            | "html"
            | "table"
    )
}

fn append_node_to_parent(
    stack: &mut [HtmlElement],
    root: &mut Vec<HtmlNode>,
    node: HtmlNode,
) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else {
        root.push(node);
    }
}

fn pop_one_element(stack: &mut Vec<HtmlElement>, root: &mut Vec<HtmlNode>) {
    if let Some(el) = stack.pop() {
        append_node_to_parent(stack, root, HtmlNode::Element(el));
    }
}

fn close_matching_in_scope(
    stack: &mut Vec<HtmlElement>,
    root: &mut Vec<HtmlNode>,
    targets: &[&str],
    boundaries: &[&str],
) {
    let mut found_idx: Option<usize> = None;
    for (idx, el) in stack.iter().enumerate().rev() {
        if targets.contains(&el.tag.as_str()) {
            found_idx = Some(idx);
            break;
        }
        if boundaries.contains(&el.tag.as_str()) {
            break;
        }
    }
    if let Some(idx) = found_idx {
        while stack.len() > idx {
            pop_one_element(stack, root);
        }
    }
}

fn apply_implicit_close(
    opening_tag: &str,
    stack: &mut Vec<HtmlElement>,
    root: &mut Vec<HtmlNode>,
) {
    if is_block_tag_closing_p(opening_tag) {
        let mut found_idx: Option<usize> = None;
        for (idx, el) in stack.iter().enumerate().rev() {
            if el.tag == "p" {
                found_idx = Some(idx);
                break;
            }
            if is_p_scope_boundary(&el.tag) {
                break;
            }
        }
        if let Some(idx) = found_idx {
            while stack.len() > idx {
                pop_one_element(stack, root);
            }
        }
    }

    match opening_tag {
        "li" => close_matching_in_scope(stack, root, &["li"], &["ul", "ol", "menu", "div", "table"]),
        "dt" | "dd" => {
            close_matching_in_scope(stack, root, &["dt", "dd"], &["dl", "div", "table"])
        }
        "td" | "th" => close_matching_in_scope(
            stack,
            root,
            &["td", "th"],
            &["tr", "thead", "tbody", "tfoot", "table"],
        ),
        "tr" => {
            close_matching_in_scope(stack, root, &["tr"], &["thead", "tbody", "tfoot", "table"])
        }
        "thead" | "tbody" | "tfoot" => {
            close_matching_in_scope(stack, root, &["thead", "tbody", "tfoot"], &["table"])
        }
        _ => {}
    }
}

fn parse_html_tree(html: &str) -> ParsedHtml {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut pos: usize = 0_usize;
    let mut root: Vec<HtmlNode> = Vec::new();
    let mut stack: Vec<HtmlElement> = Vec::new();
    let mut script_count: usize = 0_usize;
    let mut json_ld_blocks: Vec<String> = Vec::new();
    let mut meta_tags: Vec<(String, String)> = Vec::new();
    let mut head_title: Option<String> = None;
    let mut overflow_depth: usize = 0_usize;

    while pos < len {
        let Some(rel_lt) = bytes[pos..].iter().position(|&b| b == b'<') else {
            let text = decode_html_entities(&html[pos..]);
            if !text.is_empty() {
                append_node_to_parent(&mut stack, &mut root, HtmlNode::Text(text));
            }
            break;
        };

        if rel_lt > 0_usize {
            let text = decode_html_entities(&html[pos..pos + rel_lt]);
            if !text.is_empty() {
                append_node_to_parent(&mut stack, &mut root, HtmlNode::Text(text));
            }
            pos += rel_lt;
        }

        // At `<`
        if bytes[pos..].starts_with(b"<!--") {
            if let Some(end_rel) = find_bytes(&bytes[pos + 4_usize..], b"-->") {
                pos += 4_usize + end_rel + 3_usize;
            } else {
                pos = len;
            }
            continue;
        }

        if starts_with_ignore_ascii_case(&bytes[pos..], b"<![CDATA[") {
            let start = pos + 9_usize;
            if let Some(end_rel) = find_bytes(&bytes[start..], b"]]>") {
                let cdata = &html[start..start + end_rel];
                if !cdata.is_empty() {
                    append_node_to_parent(
                        &mut stack,
                        &mut root,
                        HtmlNode::Text(cdata.to_owned()),
                    );
                }
                pos = start + end_rel + 3_usize;
            } else {
                let cdata = &html[start..];
                if !cdata.is_empty() {
                    append_node_to_parent(
                        &mut stack,
                        &mut root,
                        HtmlNode::Text(cdata.to_owned()),
                    );
                }
                pos = len;
            }
            continue;
        }

        if bytes[pos..].starts_with(b"<!") || bytes[pos..].starts_with(b"<?") {
            if let Some(gt_rel) = bytes[pos + 2_usize..].iter().position(|&b| b == b'>') {
                pos += 2_usize + gt_rel + 1_usize;
            } else {
                pos = len;
            }
            continue;
        }

        if bytes[pos..].starts_with(b"</")
            && bytes
                .get(pos + 2_usize)
                .is_some_and(|b| b.is_ascii_alphabetic())
        {
            let name_start = pos + 2_usize;
            let mut cursor = name_start;
            while cursor < len && is_tag_name_byte(bytes[cursor]) {
                cursor += 1_usize;
            }
            let close_tag = html[name_start..cursor].to_ascii_lowercase();
            if let Some(gt_rel) = bytes[cursor..].iter().position(|&b| b == b'>') {
                pos = cursor + gt_rel + 1_usize;
            } else {
                pos = len;
            }

            if overflow_depth > 0_usize {
                overflow_depth -= 1_usize;
                continue;
            }

            if let Some(idx) = stack.iter().rposition(|el| el.tag == close_tag) {
                while stack.len() > idx {
                    pop_one_element(&mut stack, &mut root);
                }
            }
            continue;
        }

        if bytes
            .get(pos + 1_usize)
            .is_some_and(|b| b.is_ascii_alphabetic())
        {
            let name_start = pos + 1_usize;
            let mut cursor = name_start;
            while cursor < len && is_tag_name_byte(bytes[cursor]) {
                cursor += 1_usize;
            }
            let open_tag = html[name_start..cursor].to_ascii_lowercase();
            let (attrs, self_closing, next_pos) = parse_html_attributes(html, cursor);
            pos = next_pos;

            if open_tag == "script" {
                let script_type = attrs
                    .iter()
                    .find(|(k, _)| k == "type")
                    .map(|(_, v)| normalize_content_type(Some(v.as_str())));
                if script_type.as_deref() == Some("application/ld+json") {
                    if !self_closing {
                        let (raw_body, next_raw_pos) =
                            extract_raw_tag_body(html, pos, &open_tag);
                        pos = next_raw_pos;
                        let trimmed = raw_body.trim();
                        if !trimmed.is_empty() {
                            json_ld_blocks.push(trimmed.to_owned());
                        }
                    }
                    continue;
                }
                script_count += 1_usize;
            }

            if open_tag == "title" {
                if !self_closing {
                    let (raw_body, next_raw_pos) = extract_raw_tag_body(html, pos, &open_tag);
                    pos = next_raw_pos;
                    let decoded = collapse_to_single_line(&decode_html_entities(raw_body));
                    if !decoded.is_empty()
                        && head_title.is_none()
                        && !stack.iter().any(|el| el.tag == "svg")
                    {
                        head_title = Some(decoded);
                    }
                }
                continue;
            }

            if open_tag == "meta" {
                let meta_key = attrs
                    .iter()
                    .find(|(k, _)| k == "property")
                    .or_else(|| attrs.iter().find(|(k, _)| k == "name"))
                    .map(|(_, v)| v.trim().to_ascii_lowercase());
                let meta_content = attrs
                    .iter()
                    .find(|(k, _)| k == "content")
                    .map(|(_, v)| v.trim().to_owned());
                if let (Some(k), Some(c)) = (meta_key, meta_content)
                    && !k.is_empty()
                    && !c.is_empty()
                {
                    meta_tags.push((k, c));
                }
            }

            if is_raw_text_tag(&open_tag) {
                if !self_closing {
                    pos = skip_until_closing_raw_tag(bytes, pos, &open_tag);
                }
                continue;
            }

            if overflow_depth == 0_usize {
                apply_implicit_close(&open_tag, &mut stack, &mut root);
            }

            let element = HtmlElement {
                tag: open_tag.clone(),
                attrs,
                children: Vec::new(),
            };

            if self_closing || is_void_tag(&open_tag) {
                append_node_to_parent(&mut stack, &mut root, HtmlNode::Element(element));
            } else if stack.len() >= MAX_DOM_DEPTH {
                overflow_depth += 1_usize;
            } else {
                stack.push(element);
            }
            continue;
        }

        // Literal `<` not starting a valid tag
        append_node_to_parent(&mut stack, &mut root, HtmlNode::Text("<".to_owned()));
        pos += 1_usize;
    }

    while !stack.is_empty() {
        pop_one_element(&mut stack, &mut root);
    }

    ParsedHtml {
        nodes: root,
        script_count,
        json_ld_blocks,
        meta_tags,
        head_title,
    }
}

fn is_tag_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b':' || b == b'_'
}

fn parse_html_attributes(html: &str, start: usize) -> (Vec<(String, String)>, bool, usize) {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut pos = start;
    let mut attrs = Vec::new();
    let mut self_closing = false;

    loop {
        while pos < len && bytes[pos].is_ascii_whitespace() {
            pos += 1_usize;
        }
        if pos >= len {
            break;
        }
        if bytes[pos] == b'>' {
            pos += 1_usize;
            break;
        }
        if bytes[pos] == b'/' {
            if bytes.get(pos + 1_usize) == Some(&b'>') {
                self_closing = true;
                pos += 2_usize;
                break;
            }
            pos += 1_usize;
            continue;
        }

        let name_start = pos;
        while pos < len
            && !bytes[pos].is_ascii_whitespace()
            && bytes[pos] != b'='
            && bytes[pos] != b'>'
            && bytes[pos] != b'/'
        {
            pos += 1_usize;
        }
        let attr_name = html[name_start..pos].to_ascii_lowercase();

        while pos < len && bytes[pos].is_ascii_whitespace() {
            pos += 1_usize;
        }

        let attr_val = if pos < len && bytes[pos] == b'=' {
            pos += 1_usize;
            while pos < len && bytes[pos].is_ascii_whitespace() {
                pos += 1_usize;
            }
            if pos < len && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                let quote = bytes[pos];
                pos += 1_usize;
                let val_start = pos;
                while pos < len && bytes[pos] != quote {
                    pos += 1_usize;
                }
                let raw_val = &html[val_start..pos];
                if pos < len {
                    pos += 1_usize;
                }
                decode_html_entities(raw_val)
            } else {
                let val_start = pos;
                while pos < len && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'>' {
                    pos += 1_usize;
                }
                decode_html_entities(&html[val_start..pos])
            }
        } else {
            String::new()
        };

        if !attr_name.is_empty() {
            attrs.push((attr_name, attr_val));
        }
    }

    (attrs, self_closing, pos)
}

fn extract_raw_tag_body<'a>(html: &'a str, start: usize, tag: &str) -> (&'a str, usize) {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let tag_bytes = tag.as_bytes();
    let mut pos = start;
    while pos + 2_usize + tag_bytes.len() <= len {
        if bytes[pos] == b'<' && bytes[pos + 1_usize] == b'/' {
            let after = pos + 2_usize;
            if starts_with_ignore_ascii_case(&bytes[after..], tag_bytes) {
                let end_tag = after + tag_bytes.len();
                if end_tag < len && (bytes[end_tag] == b'>' || bytes[end_tag].is_ascii_whitespace()) {
                    let body = &html[start..pos];
                    if let Some(gt_rel) = bytes[end_tag..].iter().position(|&b| b == b'>') {
                        return (body, end_tag + gt_rel + 1_usize);
                    }
                    return (body, len);
                }
            }
        }
        pos += 1_usize;
    }
    (&html[start..], len)
}

fn skip_until_closing_raw_tag(bytes: &[u8], start: usize, tag: &str) -> usize {
    let len = bytes.len();
    let tag_bytes = tag.as_bytes();
    let mut pos = start;
    while pos + 2_usize + tag_bytes.len() <= len {
        if bytes[pos] == b'<' && bytes[pos + 1_usize] == b'/' {
            let after = pos + 2_usize;
            if starts_with_ignore_ascii_case(&bytes[after..], tag_bytes) {
                let end_tag = after + tag_bytes.len();
                if end_tag < len && (bytes[end_tag] == b'>' || bytes[end_tag].is_ascii_whitespace()) {
                    if let Some(gt_rel) = bytes[end_tag..].iter().position(|&b| b == b'>') {
                        return end_tag + gt_rel + 1_usize;
                    }
                    return len;
                }
            }
        }
        pos += 1_usize;
    }
    len
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0_usize);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn starts_with_ignore_ascii_case(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut pos: usize = 0_usize;

    while pos < len {
        let Some(rel_amp) = bytes[pos..].iter().position(|&b| b == b'&') else {
            out.push_str(&input[pos..]);
            break;
        };
        out.push_str(&input[pos..pos + rel_amp]);
        pos += rel_amp;

        let search_end = (pos + 16_usize).min(len);
        if let Some(rel_semi) = bytes[pos + 1_usize..search_end]
            .iter()
            .position(|&b| b == b';')
        {
            let entity = &input[pos + 1_usize..pos + 1_usize + rel_semi];
            if let Some(ch) = decode_entity_body(entity) {
                out.push(ch);
                pos += 1_usize + rel_semi + 1_usize;
                continue;
            }
        }

        out.push('&');
        pos += 1_usize;
    }

    out
}

fn decode_entity_body(entity: &str) -> Option<char> {
    if let Some(rest) = entity.strip_prefix('#') {
        let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            if hex.is_empty() {
                return None;
            }
            u32::from_str_radix(hex, 16).ok()?
        } else {
            if rest.is_empty() {
                return None;
            }
            rest.parse::<u32>().ok()?
        };
        if code == 0_u32 {
            return None;
        }
        return char::from_u32(code);
    }

    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{00A0}'),
        "rsaquo" => Some('\u{203A}'),
        "lsaquo" => Some('\u{2039}'),
        "middot" => Some('\u{00B7}'),
        "ndash" => Some('\u{2013}'),
        "mdash" => Some('\u{2014}'),
        "hellip" => Some('\u{2026}'),
        "bull" => Some('\u{2022}'),
        "copy" => Some('\u{00A9}'),
        "reg" => Some('\u{00AE}'),
        "trade" => Some('\u{2122}'),
        "times" => Some('\u{00D7}'),
        "plusmn" => Some('\u{00B1}'),
        _ => None,
    }
}

fn collect_links_from_nodes(
    nodes: &[HtmlNode],
    base_url: &Url,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    for node in nodes {
        let HtmlNode::Element(el) = node else {
            continue;
        };
        if is_link_excluded_tag(&el.tag) {
            continue;
        }
        if el.tag == "a"
            && let Some(raw_href) = el.attr("href")
        {
            let href = raw_href.trim();
            if !href.is_empty() && !href.starts_with('#') {
                let lower = href.to_ascii_lowercase();
                if !lower.starts_with("javascript:")
                    && !lower.starts_with("mailto:")
                    && !lower.starts_with("tel:")
                    && let Ok(mut resolved) = base_url.join(href)
                    && (resolved.scheme() == "http" || resolved.scheme() == "https")
                {
                    resolved.set_fragment(None);
                    if same_origin(base_url, &resolved) {
                        let canonical = resolved.to_string();
                        if seen.insert(canonical.clone()) {
                            out.push(canonical);
                        }
                    }
                }
            }
        }
        collect_links_from_nodes(&el.children, base_url, seen, out);
    }
}

#[derive(Debug, Default)]
struct StructuredProduct {
    name: Option<String>,
    sku: Option<String>,
    price: Option<String>,
    availability: Option<String>,
    url: Option<String>,
}

impl StructuredProduct {
    fn has_core_data(&self) -> bool {
        self.name.is_some()
            || self.sku.is_some()
            || self.price.is_some()
            || self.availability.is_some()
    }

    fn format_card(&self) -> String {
        let mut lines = Vec::new();
        if let Some(name) = &self.name {
            lines.push(format!("- Tên: {name}"));
        }
        if let Some(sku) = &self.sku {
            lines.push(format!("- Mã: {sku}"));
        }
        if let Some(price) = &self.price {
            lines.push(format!("- Giá: {price}"));
        }
        if let Some(availability) = &self.availability {
            lines.push(format!("- Tình trạng: {availability}"));
        }
        if let Some(url) = &self.url {
            lines.push(format!("- URL: {url}"));
        }
        lines.join("\n")
    }
}

fn normalize_schema_type(raw: &str) -> &str {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if starts_with_ignore_ascii_case(bytes, b"https://schema.org/") {
        &trimmed["https://schema.org/".len()..]
    } else if starts_with_ignore_ascii_case(bytes, b"http://schema.org/") {
        &trimmed["http://schema.org/".len()..]
    } else {
        trimmed
    }
}

fn has_schema_type(map: &serde_json::Map<String, Value>, target: &str) -> bool {
    match map.get("@type") {
        Some(Value::String(s)) => normalize_schema_type(s).eq_ignore_ascii_case(target),
        Some(Value::Array(arr)) => arr.iter().any(|item| {
            matches!(item, Value::String(s) if normalize_schema_type(s).eq_ignore_ascii_case(target))
        }),
        _ => false,
    }
}

fn walk_json_ld_value<'a>(
    val: &'a Value,
    depth: usize,
    products: &mut Vec<&'a serde_json::Map<String, Value>>,
    offers: &mut Vec<&'a serde_json::Map<String, Value>>,
) {
    if depth > 32_usize {
        return;
    }
    match val {
        Value::Array(arr) => {
            for item in arr {
                walk_json_ld_value(item, depth + 1_usize, products, offers);
            }
        }
        Value::Object(map) => {
            if has_schema_type(map, "Product") {
                products.push(map);
            } else if has_schema_type(map, "Offer") || has_schema_type(map, "AggregateOffer") {
                offers.push(map);
            }
            for child in map.values() {
                walk_json_ld_value(child, depth + 1_usize, products, offers);
            }
        }
        _ => {}
    }
}

fn json_clean_str(val: Option<&Value>) -> Option<String> {
    let Value::String(s) = val? else {
        return None;
    };
    let clean = collapse_to_single_line(&decode_html_entities(s));
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn json_clean_scalar_str(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => {
            let clean = collapse_to_single_line(&decode_html_entities(s));
            if clean.is_empty() {
                None
            } else {
                Some(clean)
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn extract_main_entity_url(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(_) => json_clean_str(val),
        Value::Object(map) => json_clean_str(map.get("@id")),
        _ => None,
    }
}

fn format_price_with_currency(amount: &str, currency: Option<&str>) -> String {
    match currency.map(str::trim).filter(|c| !c.is_empty()) {
        Some(curr) => format!("{amount} {curr}"),
        None => amount.to_owned(),
    }
}

fn normalize_availability(raw: &str) -> Option<String> {
    let cleaned = collapse_to_single_line(&decode_html_entities(raw));
    if cleaned.is_empty() {
        return None;
    }
    let tail = cleaned.rsplit('/').next().unwrap_or(&cleaned).trim();
    if tail.is_empty() {
        return None;
    }
    let mapped = match tail.to_ascii_lowercase().as_str() {
        "instock" | "in stock" => "Còn hàng",
        "outofstock" | "out of stock" => "Hết hàng",
        "preorder" | "pre-order" => "Đặt trước",
        "limitedavailability" | "limited availability" => "Số lượng có hạn",
        _ => return Some(tail.to_owned()),
    };
    Some(mapped.to_owned())
}

fn extract_offer_fields(map: &serde_json::Map<String, Value>) -> (Option<String>, Option<String>) {
    let currency = json_clean_str(map.get("priceCurrency"));
    let mut price = if let Some(p) = json_clean_scalar_str(map.get("price")) {
        Some(format_price_with_currency(&p, currency.as_deref()))
    } else {
        let low = json_clean_scalar_str(map.get("lowPrice"));
        let high = json_clean_scalar_str(map.get("highPrice"));
        match (low, high) {
            (Some(l), Some(h)) => {
                let range = if l == h { l } else { format!("{l} - {h}") };
                Some(format_price_with_currency(&range, currency.as_deref()))
            }
            (Some(l), None) => Some(format_price_with_currency(&l, currency.as_deref())),
            (None, Some(h)) => Some(format_price_with_currency(&h, currency.as_deref())),
            (None, None) => None,
        }
    };

    let mut availability =
        json_clean_str(map.get("availability")).and_then(|raw| normalize_availability(&raw));

    if (price.is_none() || availability.is_none())
        && let Some(nested) = map.get("offers")
    {
        let (nested_price, nested_avail) = extract_from_offers_value(nested);
        if price.is_none() {
            price = nested_price;
        }
        if availability.is_none() {
            availability = nested_avail;
        }
    }

    (price, availability)
}

fn extract_from_offers_value(val: &Value) -> (Option<String>, Option<String>) {
    match val {
        Value::Object(map) => extract_offer_fields(map),
        Value::Array(arr) => {
            let mut price: Option<String> = None;
            let mut availability: Option<String> = None;
            for item in arr {
                let (p, a) = extract_from_offers_value(item);
                if price.is_none() {
                    price = p;
                }
                if availability.is_none() {
                    availability = a;
                }
                if price.is_some() && availability.is_some() {
                    break;
                }
            }
            (price, availability)
        }
        _ => (None, None),
    }
}

fn find_meta_value(meta_tags: &[(String, String)], keys: &[&str]) -> Option<String> {
    for target in keys {
        if let Some((_, val)) = meta_tags.iter().find(|(k, _)| k == target) {
            let clean = collapse_to_single_line(val);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

fn extract_structured_product(
    json_ld_blocks: &[String],
    meta_tags: &[(String, String)],
) -> Option<StructuredProduct> {
    let parsed_docs: Vec<Value> = json_ld_blocks
        .iter()
        .filter_map(|block| serde_json::from_str::<Value>(block).ok())
        .collect();

    let mut products: Vec<&serde_json::Map<String, Value>> = Vec::new();
    let mut standalone_offers: Vec<&serde_json::Map<String, Value>> = Vec::new();
    for doc in &parsed_docs {
        walk_json_ld_value(doc, 0_usize, &mut products, &mut standalone_offers);
    }

    let mut out = StructuredProduct::default();

    if let Some(prod) = products.into_iter().next() {
        out.name = json_clean_str(prod.get("name"));
        out.sku =
            json_clean_scalar_str(prod.get("sku")).or_else(|| json_clean_scalar_str(prod.get("mpn")));
        out.url = json_clean_str(prod.get("url"))
            .or_else(|| extract_main_entity_url(prod.get("mainEntityOfPage")));
        if let Some(offers_val) = prod.get("offers") {
            let (price, availability) = extract_from_offers_value(offers_val);
            out.price = price;
            out.availability = availability;
        }
    } else if !standalone_offers.is_empty() {
        for offer_map in standalone_offers {
            let (p, a) = extract_offer_fields(offer_map);
            if out.price.is_none() {
                out.price = p;
            }
            if out.availability.is_none() {
                out.availability = a;
            }
            if out.price.is_some() && out.availability.is_some() {
                break;
            }
        }
    }

    if out.price.is_none()
        && let Some(amount) = find_meta_value(meta_tags, &["product:price:amount", "og:price:amount"])
    {
        let currency = find_meta_value(
            meta_tags,
            &["product:price:currency", "og:price:currency"],
        );
        out.price = Some(format_price_with_currency(&amount, currency.as_deref()));
    }

    if out.availability.is_none()
        && let Some(avail) = find_meta_value(meta_tags, &["product:availability", "og:availability"])
    {
        out.availability = normalize_availability(&avail);
    }

    if out.has_core_data() {
        Some(out)
    } else {
        None
    }
}

fn collect_elements_by_tag<'a>(
    nodes: &'a [HtmlNode],
    target_tag: &str,
    out: &mut Vec<&'a HtmlElement>,
) {
    for node in nodes {
        let HtmlNode::Element(el) = node else {
            continue;
        };
        if is_dropped_render_tag(&el.tag) || is_noise_element(el) {
            continue;
        }
        if el.tag == target_tag {
            out.push(el);
        } else {
            collect_elements_by_tag(&el.children, target_tag, out);
        }
    }
}

fn select_main_nodes<'a>(nodes: &'a [HtmlNode]) -> &'a [HtmlNode] {
    let mut mains = Vec::new();
    collect_elements_by_tag(nodes, "main", &mut mains);
    for main_el in mains {
        let mut count: usize = 0_usize;
        count_visible_chars(&main_el.children, &mut count);
        if count >= 80_usize {
            return &main_el.children;
        }
    }

    let mut articles = Vec::new();
    collect_elements_by_tag(nodes, "article", &mut articles);
    if articles.len() == 1_usize {
        let mut count: usize = 0_usize;
        count_visible_chars(&articles[0].children, &mut count);
        if count >= 200_usize {
            return &articles[0].children;
        }
    }

    let mut bodies = Vec::new();
    collect_elements_by_tag(nodes, "body", &mut bodies);
    if let Some(body_el) = bodies.into_iter().next() {
        return &body_el.children;
    }

    nodes
}

fn collect_plain_text(nodes: &[HtmlNode], out: &mut String) {
    for node in nodes {
        match node {
            HtmlNode::Text(t) => push_collapsed_text(t, out),
            HtmlNode::Element(el) => {
                if is_dropped_render_tag(&el.tag) || is_noise_element(el) || el.tag == "img" {
                    continue;
                }
                if el.tag == "br" {
                    push_inline_space(out);
                } else {
                    collect_plain_text(&el.children, out);
                }
            }
        }
    }
}

fn extract_first_h1(nodes: &[HtmlNode]) -> Option<String> {
    for node in nodes {
        let HtmlNode::Element(el) = node else {
            continue;
        };
        if is_dropped_render_tag(&el.tag) || is_noise_element(el) {
            continue;
        }
        if el.tag == "h1" {
            let mut raw = String::new();
            collect_plain_text(&el.children, &mut raw);
            let clean = collapse_to_single_line(&raw);
            if !clean.is_empty() {
                return Some(clean);
            }
        } else if let Some(found) = extract_first_h1(&el.children) {
            return Some(found);
        }
    }
    None
}

fn count_visible_chars(nodes: &[HtmlNode], count: &mut usize) {
    for node in nodes {
        match node {
            HtmlNode::Text(t) => {
                *count += t.chars().filter(|c| !c.is_whitespace()).count();
            }
            HtmlNode::Element(el) => {
                if is_dropped_render_tag(&el.tag) || is_noise_element(el) || el.tag == "img" {
                    continue;
                }
                count_visible_chars(&el.children, count);
            }
        }
    }
}

fn render_nodes(nodes: &[HtmlNode], base_url: &Url, out: &mut String) {
    for node in nodes {
        match node {
            HtmlNode::Text(t) => push_collapsed_text(t, out),
            HtmlNode::Element(el) => render_element(el, base_url, out),
        }
    }
}

fn render_element(el: &HtmlElement, base_url: &Url, out: &mut String) {
    let tag = el.tag.as_str();
    if is_dropped_render_tag(tag) || is_noise_element(el) || tag == "img" {
        return;
    }

    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = tag.as_bytes()[1].saturating_sub(b'0') as usize;
            let mut inner = String::new();
            render_nodes(&el.children, base_url, &mut inner);
            let single_line = collapse_to_single_line(&inner);
            if !single_line.is_empty() {
                ensure_blank_line(out);
                for _ in 0_usize..level {
                    out.push('#');
                }
                out.push(' ');
                out.push_str(&single_line);
                ensure_blank_line(out);
            }
        }
        "p" | "div" | "section" | "article" | "main" | "aside" | "figure" | "figcaption" => {
            ensure_blank_line(out);
            render_nodes(&el.children, base_url, out);
            ensure_blank_line(out);
        }
        "blockquote" => {
            let mut inner = String::new();
            render_nodes(&el.children, base_url, &mut inner);
            let trimmed = normalize_markdown_newlines(&inner);
            if !trimmed.is_empty() {
                ensure_blank_line(out);
                for line in trimmed.lines() {
                    if line.is_empty() {
                        out.push_str(">\n");
                    } else {
                        out.push_str("> ");
                        out.push_str(line);
                        out.push('\n');
                    }
                }
                ensure_blank_line(out);
            }
        }
        "b" | "strong" => {
            let inner = render_inline_keep_edges(&el.children, base_url);
            emit_wrapped_inline(&inner, "**", "**", out);
        }
        "i" | "em" => {
            let inner = render_inline_keep_edges(&el.children, base_url);
            emit_wrapped_inline(&inner, "*", "*", out);
        }
        "code" => {
            let mut inner = String::new();
            render_nodes(&el.children, base_url, &mut inner);
            let has_lead = inner.starts_with(' ');
            let has_trail = inner.ends_with(' ');
            let single_line = collapse_to_single_line(&inner);
            if single_line.is_empty() {
                if has_lead || has_trail {
                    push_inline_space(out);
                }
            } else {
                if has_lead {
                    push_inline_space(out);
                }
                push_inline_code(&single_line, out);
                if has_trail {
                    push_inline_space(out);
                }
            }
        }
        "pre" => {
            let mut raw = String::new();
            collect_pre_text(&el.children, &mut raw);
            let trimmed = raw.trim_matches(|c| c == '\n' || c == '\r');
            if !trimmed.trim().is_empty() {
                ensure_blank_line(out);
                let fence = backtick_fence(trimmed, 3_usize);
                out.push_str(&fence);
                out.push('\n');
                out.push_str(trimmed);
                out.push('\n');
                out.push_str(&fence);
                ensure_blank_line(out);
            }
        }
        "br" => {
            trim_trailing_spaces(out);
            out.push('\n');
        }
        "hr" => {
            ensure_blank_line(out);
            out.push_str("---");
            ensure_blank_line(out);
        }
        "ul" => {
            ensure_blank_line(out);
            render_list(el, false, 0_usize, base_url, out);
            ensure_blank_line(out);
        }
        "ol" => {
            ensure_blank_line(out);
            render_list(el, true, 0_usize, base_url, out);
            ensure_blank_line(out);
        }
        "li" => {
            // Fallback for stray `<li>` outside `<ul>`/`<ol>`
            let mut inner = String::new();
            render_nodes(&el.children, base_url, &mut inner);
            let trimmed = normalize_markdown_newlines(&inner);
            if !trimmed.is_empty() {
                ensure_newline(out);
                out.push_str("* ");
                out.push_str(&trimmed);
                out.push('\n');
            }
        }
        "dl" => {
            render_dl(el, base_url, out);
        }
        "a" => {
            let mut inner = String::new();
            render_nodes(&el.children, base_url, &mut inner);
            let has_lead = inner.starts_with(' ');
            let has_trail = inner.ends_with(' ');
            let text = collapse_to_single_line(&inner);
            if text.is_empty() {
                if has_lead || has_trail {
                    push_inline_space(out);
                }
                return;
            }
            if has_lead {
                push_inline_space(out);
            }
            let resolved_http = el
                .attr("href")
                .map(str::trim)
                .filter(|h| !h.is_empty() && !h.starts_with('#'))
                .and_then(|h| base_url.join(h).ok())
                .filter(|u| u.scheme() == "http" || u.scheme() == "https");
            if let Some(target_url) = resolved_http {
                out.push('[');
                out.push_str(&text);
                out.push_str("](");
                out.push_str(target_url.as_str());
                out.push(')');
            } else {
                out.push_str(&text);
            }
            if has_trail {
                push_inline_space(out);
            }
        }
        "table" => {
            render_table(el, base_url, out);
        }
        _ => {
            render_nodes(&el.children, base_url, out);
        }
    }
}

fn collect_pre_text(nodes: &[HtmlNode], out: &mut String) {
    for node in nodes {
        match node {
            HtmlNode::Text(t) => out.push_str(t),
            HtmlNode::Element(el) => {
                if is_dropped_render_tag(&el.tag) || is_noise_element(el) || el.tag == "img" {
                    continue;
                }
                if el.tag == "br" {
                    out.push('\n');
                } else {
                    collect_pre_text(&el.children, out);
                }
            }
        }
    }
}

fn backtick_fence(content: &str, min_len: usize) -> String {
    let mut max_run: usize = 0_usize;
    let mut cur: usize = 0_usize;
    for b in content.bytes() {
        if b == b'`' {
            cur += 1_usize;
            if cur > max_run {
                max_run = cur;
            }
        } else {
            cur = 0_usize;
        }
    }
    let count = min_len.max(max_run + 1_usize);
    "`".repeat(count)
}

fn push_inline_code(code: &str, out: &mut String) {
    let fence = backtick_fence(code, 1_usize);
    out.push_str(&fence);
    if code.starts_with('`') || code.ends_with('`') {
        out.push(' ');
        out.push_str(code);
        out.push(' ');
    } else {
        out.push_str(code);
    }
    out.push_str(&fence);
}

fn render_list(
    list_el: &HtmlElement,
    ordered: bool,
    depth: usize,
    base_url: &Url,
    out: &mut String,
) {
    let mut index: usize = list_el
        .attr("start")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n >= 1_usize)
        .unwrap_or(1_usize);

    for child in &list_el.children {
        let HtmlNode::Element(el) = child else {
            continue;
        };
        if is_dropped_render_tag(&el.tag) || is_noise_element(el) {
            continue;
        }
        if el.tag == "li" {
            let indent = "  ".repeat(depth);
            let marker = if ordered {
                let m = format!("{index}. ");
                index = index.saturating_add(1_usize);
                m
            } else {
                "* ".to_owned()
            };

            let mut item_nodes: Vec<HtmlNode> = Vec::new();
            let mut nested_lists: Vec<&HtmlElement> = Vec::new();
            for li_child in &el.children {
                if let HtmlNode::Element(sub) = li_child
                    && (sub.tag == "ul" || sub.tag == "ol")
                {
                    nested_lists.push(sub);
                } else {
                    item_nodes.push(li_child.clone());
                }
            }

            let mut item_buf = String::new();
            render_nodes(&item_nodes, base_url, &mut item_buf);
            let item_text = normalize_markdown_newlines(&item_buf);

            if !item_text.is_empty() || !nested_lists.is_empty() {
                ensure_newline(out);
                out.push_str(&indent);
                out.push_str(&marker);
                if !item_text.is_empty() {
                    let cont_indent = " ".repeat(indent.len() + marker.len());
                    let mut lines = item_text.lines();
                    if let Some(first) = lines.next() {
                        out.push_str(first);
                    }
                    out.push('\n');
                    for rest in lines {
                        if rest.is_empty() {
                            out.push('\n');
                        } else {
                            out.push_str(&cont_indent);
                            out.push_str(rest);
                            out.push('\n');
                        }
                    }
                } else {
                    out.push('\n');
                }
            }

            for sub in nested_lists {
                render_list(sub, sub.tag == "ol", depth + 1_usize, base_url, out);
            }
        } else if el.tag == "ul" || el.tag == "ol" {
            render_list(el, el.tag == "ol", depth + 1_usize, base_url, out);
        }
    }
}

fn render_dl(dl_el: &HtmlElement, base_url: &Url, out: &mut String) {
    let mut buf = String::new();
    let mut pending_term: Option<String> = None;

    for child in &dl_el.children {
        let HtmlNode::Element(el) = child else {
            continue;
        };
        if el.tag == "dt" {
            if let Some(prev) = pending_term.take() {
                buf.push_str("**");
                buf.push_str(&prev);
                buf.push_str("**\n");
            }
            let mut inner = String::new();
            render_nodes(&el.children, base_url, &mut inner);
            let term = collapse_to_single_line(&inner);
            if !term.is_empty() {
                pending_term = Some(term);
            }
        } else if el.tag == "dd" {
            let mut inner = String::new();
            render_nodes(&el.children, base_url, &mut inner);
            let def = collapse_to_single_line(&inner);
            if let Some(term) = pending_term.take() {
                buf.push_str("**");
                buf.push_str(&term);
                if def.is_empty() {
                    buf.push_str("**\n");
                } else {
                    buf.push_str("**: ");
                    buf.push_str(&def);
                    buf.push('\n');
                }
            } else if !def.is_empty() {
                buf.push_str(&def);
                buf.push('\n');
            }
        }
    }

    if let Some(prev) = pending_term.take() {
        buf.push_str("**");
        buf.push_str(&prev);
        buf.push_str("**\n");
    }

    if !buf.is_empty() {
        ensure_blank_line(out);
        out.push_str(&buf);
        ensure_blank_line(out);
    }
}

struct TableCell {
    is_th: bool,
    text: String,
}

struct TableRow {
    from_thead: bool,
    cells: Vec<TableCell>,
}

fn collect_table_rows(
    nodes: &[HtmlNode],
    in_thead: bool,
    base_url: &Url,
    rows: &mut Vec<TableRow>,
) {
    for node in nodes {
        let HtmlNode::Element(el) = node else {
            continue;
        };
        if is_dropped_render_tag(&el.tag) || is_noise_element(el) {
            continue;
        }
        match el.tag.as_str() {
            "thead" => collect_table_rows(&el.children, true, base_url, rows),
            "tbody" | "tfoot" => collect_table_rows(&el.children, false, base_url, rows),
            "tr" => {
                let mut cells = Vec::new();
                for cell_node in &el.children {
                    if let HtmlNode::Element(cell_el) = cell_node
                        && (cell_el.tag == "th" || cell_el.tag == "td")
                    {
                        let mut raw_cell = String::new();
                        render_nodes(&cell_el.children, base_url, &mut raw_cell);
                        let clean = collapse_to_single_line(&raw_cell).replace('|', "\\|");
                        cells.push(TableCell {
                            is_th: cell_el.tag == "th",
                            text: clean,
                        });
                    }
                }
                if !cells.is_empty() {
                    rows.push(TableRow {
                        from_thead: in_thead,
                        cells,
                    });
                }
            }
            _ => {}
        }
    }
}

fn render_table(table_el: &HtmlElement, base_url: &Url, out: &mut String) {
    let mut rows = Vec::new();
    collect_table_rows(&table_el.children, false, base_url, &mut rows);
    if rows.is_empty() {
        return;
    }

    let max_cols = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0_usize);
    if max_cols == 0_usize {
        return;
    }

    let first_is_header = rows[0].from_thead
        || (!rows[0].cells.is_empty() && rows[0].cells.iter().all(|c| c.is_th));

    ensure_blank_line(out);

    if first_is_header {
        let header_cells: Vec<&str> = (0_usize..max_cols)
            .map(|i| rows[0].cells.get(i).map_or("", |c| c.text.as_str()))
            .collect();
        push_gfm_table_row(&header_cells, out);
        push_gfm_table_sep(max_cols, out);
        for row in &rows[1_usize..] {
            let cells: Vec<&str> = (0_usize..max_cols)
                .map(|i| row.cells.get(i).map_or("", |c| c.text.as_str()))
                .collect();
            push_gfm_table_row(&cells, out);
        }
    } else {
        let empty_header = vec![""; max_cols];
        push_gfm_table_row(&empty_header, out);
        push_gfm_table_sep(max_cols, out);
        for row in &rows {
            let cells: Vec<&str> = (0_usize..max_cols)
                .map(|i| row.cells.get(i).map_or("", |c| c.text.as_str()))
                .collect();
            push_gfm_table_row(&cells, out);
        }
    }

    ensure_blank_line(out);
}

fn push_gfm_table_row(cells: &[&str], out: &mut String) {
    for cell in cells {
        out.push_str("| ");
        out.push_str(cell);
        out.push(' ');
    }
    out.push_str("|\n");
}

fn push_gfm_table_sep(cols: usize, out: &mut String) {
    for _ in 0_usize..cols {
        out.push_str("| --- ");
    }
    out.push_str("|\n");
}

/// Dựng chữ bên trong thẻ nội tuyến mà GIỮ dấu cách ở đầu: `push_inline_space` không thêm dấu cách
/// vào chuỗi rỗng, nên dựng sau một ký tự mốc rồi bỏ mốc (`<b> 100 </b>` ⇒ " 100 ").
fn render_inline_keep_edges(children: &[HtmlNode], base_url: &Url) -> String {
    const MOC: char = '\u{1}';
    let mut inner = String::from(MOC);
    render_nodes(children, base_url, &mut inner);
    inner.strip_prefix(MOC).map(str::to_owned).unwrap_or(inner)
}

fn emit_wrapped_inline(raw_inner: &str, prefix: &str, suffix: &str, out: &mut String) {
    let has_lead = raw_inner.starts_with(' ');
    let has_trail = raw_inner.ends_with(' ');
    let core = raw_inner.trim();
    if core.is_empty() {
        if has_lead || has_trail {
            push_inline_space(out);
        }
        return;
    }
    if has_lead {
        push_inline_space(out);
    }
    if core.contains('\n') {
        let collapsed = collapse_to_single_line(core);
        out.push_str(prefix);
        out.push_str(&collapsed);
        out.push_str(suffix);
    } else {
        out.push_str(prefix);
        out.push_str(core);
        out.push_str(suffix);
    }
    if has_trail {
        push_inline_space(out);
    }
}

fn push_collapsed_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        if ch.is_whitespace() {
            push_inline_space(out);
        } else {
            out.push(ch);
        }
    }
}

fn push_inline_space(out: &mut String) {
    if out.is_empty() || out.ends_with('\n') || out.ends_with(' ') {
        return;
    }
    out.push(' ');
}

fn trim_trailing_spaces(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
}

fn ensure_newline(out: &mut String) {
    trim_trailing_spaces(out);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn ensure_blank_line(out: &mut String) {
    trim_trailing_spaces(out);
    if out.is_empty() || out.ends_with("\n\n") {
        return;
    }
    if out.ends_with('\n') {
        out.push('\n');
    } else {
        out.push_str("\n\n");
    }
}

fn collapse_to_single_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn normalize_markdown_newlines(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut newline_run: usize = 0_usize;
    for ch in raw.chars() {
        if ch == '\n' {
            newline_run += 1_usize;
            if newline_run <= 2_usize {
                out.push('\n');
            }
        } else {
            newline_run = 0_usize;
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// Parses an RFC 4180 CSV document and formats it as a GFM Markdown table.
pub fn convert_csv_to_markdown(csv: &str) -> String {
    let input = csv.strip_prefix('\u{FEFF}').unwrap_or(csv);
    if input.trim().is_empty() {
        return String::new();
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = input.chars().peekable();
    let mut at_field_start = true;
    let mut in_quotes = false;
    let mut row_has_content = false;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if at_field_start && ch == '"' {
            in_quotes = true;
            at_field_start = false;
            row_has_content = true;
        } else if ch == ',' {
            current_row.push(std::mem::take(&mut field));
            at_field_start = true;
            row_has_content = true;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            current_row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut current_row));
            at_field_start = true;
            row_has_content = false;
        } else {
            field.push(ch);
            at_field_start = false;
            row_has_content = true;
        }
    }

    if row_has_content || !field.is_empty() || !current_row.is_empty() {
        current_row.push(field);
        rows.push(current_row);
    }

    while rows
        .last()
        .is_some_and(|r| r.iter().all(|c| c.trim().is_empty()))
    {
        rows.pop();
    }

    if rows.is_empty() {
        return String::new();
    }

    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0_usize);
    if max_cols == 0_usize {
        return String::new();
    }

    let sanitized_rows: Vec<Vec<String>> = rows
        .into_iter()
        .map(|row| {
            (0_usize..max_cols)
                .map(|i| {
                    row.get(i)
                        .map(|s| collapse_to_single_line(s).replace('|', "\\|"))
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect();

    let mut out = String::new();
    let header_refs: Vec<&str> = sanitized_rows[0].iter().map(String::as_str).collect();
    push_gfm_table_row(&header_refs, &mut out);
    push_gfm_table_sep(max_cols, &mut out);
    for row in &sanitized_rows[1_usize..] {
        let refs: Vec<&str> = row.iter().map(String::as_str).collect();
        push_gfm_table_row(&refs, &mut out);
    }

    out.trim().to_owned()
}

/// Renders a JSON payload into structured Markdown lists or a fenced JSON code block.
pub fn convert_json_to_markdown(raw: &str) -> String {
    let trimmed = raw.strip_prefix('\u{FEFF}').unwrap_or(raw).trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return format_fenced_json_raw(trimmed);
    };

    match &value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            let formatted = serde_json::to_string_pretty(&value).unwrap_or_else(|_| trimmed.to_owned());
            format_fenced_json_raw(&formatted)
        }
        Value::Object(map) => {
            if map.is_empty() {
                return String::new();
            }
            let mut out = String::new();
            render_json_value(&value, 0_usize, &mut out);
            out.trim().to_owned()
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return String::new();
            }
            let mut out = String::new();
            render_json_value(&value, 0_usize, &mut out);
            out.trim().to_owned()
        }
    }
}

fn format_fenced_json_raw(body: &str) -> String {
    let fence = backtick_fence(body, 3_usize);
    format!("{fence}json\n{body}\n{fence}")
}

fn format_json_scalar(val: &Value) -> String {
    match val {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => collapse_to_single_line(s),
        Value::Object(_) => "{}".to_owned(),
        Value::Array(_) => "[]".to_owned(),
    }
}

fn is_empty_json_container(val: &Value) -> bool {
    match val {
        Value::Object(m) => m.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn is_json_container(val: &Value) -> bool {
    matches!(val, Value::Object(_) | Value::Array(_))
}

fn render_json_value(val: &Value, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let key = collapse_to_single_line(k);
                if !is_json_container(v) || is_empty_json_container(v) {
                    let scalar = format_json_scalar(v);
                    let _ = writeln!(out, "{indent}- **{key}**: {scalar}");
                } else if depth + 1_usize >= MAX_JSON_DEPTH {
                    let pretty = serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string());
                    let _ = writeln!(out, "{indent}- **{key}**:");
                    let _ = writeln!(out, "{}", format_fenced_json_raw(&pretty));
                } else {
                    let _ = writeln!(out, "{indent}- **{key}**:");
                    render_json_value(v, depth + 1_usize, out);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                if !is_json_container(item) || is_empty_json_container(item) {
                    let scalar = format_json_scalar(item);
                    let _ = writeln!(out, "{indent}- {scalar}");
                } else if depth + 1_usize >= MAX_JSON_DEPTH {
                    let pretty =
                        serde_json::to_string_pretty(item).unwrap_or_else(|_| item.to_string());
                    let _ = writeln!(out, "{indent}-");
                    let _ = writeln!(out, "{}", format_fenced_json_raw(&pretty));
                } else {
                    let _ = writeln!(out, "{indent}-");
                    render_json_value(item, depth + 1_usize, out);
                }
            }
        }
        _ => {
            let scalar = format_json_scalar(val);
            let _ = writeln!(out, "{indent}- {scalar}");
        }
    }
}

/// Extracts and normalizes the lowercase MIME type from an HTTP Content-Type header value.
pub fn normalize_content_type(raw: Option<&str>) -> String {
    raw.unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn extract_first_markdown_heading(text: &str) -> String {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('#')
            && rest.starts_with(char::is_whitespace)
        {
            let clean = collapse_to_single_line(rest);
            if !clean.is_empty() {
                return clean;
            }
        }
    }
    String::new()
}

/// Converts a fetched HTTP body into a Markdown outcome and discovered same-origin links based on MIME type.
pub fn convert_by_content_type(
    content_type: Option<&str>,
    body: &[u8],
    url: &Url,
) -> (ConvertOutcome, Vec<String>) {
    let (outcome, links, _title) = convert_by_content_type_with_title(content_type, body, url);
    (outcome, links)
}

/// Converts a fetched HTTP body into a Markdown outcome, discovered same-origin links, and extracted page title.
pub fn convert_by_content_type_with_title(
    content_type: Option<&str>,
    body: &[u8],
    url: &Url,
) -> (ConvertOutcome, Vec<String>, String) {
    let mime = normalize_content_type(content_type);
    match mime.as_str() {
        "application/pdf" => (ConvertOutcome::UnsupportedPdf, Vec::new(), String::new()),
        "text/html" | "application/xhtml+xml" => {
            if body.contains(&0_u8) {
                return (ConvertOutcome::Empty, Vec::new(), String::new());
            }
            let html = String::from_utf8_lossy(body);
            let converted = convert_html_to_markdown(&html, url);
            if converted.is_spa {
                (
                    ConvertOutcome::NeedsJs {
                        visible_chars: converted.visible_chars,
                        script_count: converted.script_count,
                    },
                    converted.links,
                    converted.title,
                )
            } else if converted.markdown.trim().is_empty() {
                (ConvertOutcome::Empty, converted.links, converted.title)
            } else {
                (
                    ConvertOutcome::Markdown(converted.markdown),
                    converted.links,
                    converted.title,
                )
            }
        }
        "text/markdown" | "text/x-markdown" | "text/plain" => {
            if body.contains(&0_u8) {
                return (ConvertOutcome::Empty, Vec::new(), String::new());
            }
            let decoded = String::from_utf8_lossy(body);
            let trimmed = decoded.strip_prefix('\u{FEFF}').unwrap_or(&decoded).trim();
            if trimmed.is_empty() {
                (ConvertOutcome::Empty, Vec::new(), String::new())
            } else {
                let title = extract_first_markdown_heading(trimmed);
                (
                    ConvertOutcome::Markdown(trimmed.to_owned()),
                    Vec::new(),
                    title,
                )
            }
        }
        "text/csv" | "application/csv" | "text/tab-separated-values" => {
            if body.contains(&0_u8) {
                return (ConvertOutcome::Empty, Vec::new(), String::new());
            }
            let decoded = String::from_utf8_lossy(body);
            let md = convert_csv_to_markdown(&decoded);
            if md.trim().is_empty() {
                (ConvertOutcome::Empty, Vec::new(), String::new())
            } else {
                (ConvertOutcome::Markdown(md), Vec::new(), String::new())
            }
        }
        _ if mime == "application/json" || mime == "text/json" || mime.ends_with("+json") => {
            if body.contains(&0_u8) {
                return (ConvertOutcome::Empty, Vec::new(), String::new());
            }
            let decoded = String::from_utf8_lossy(body);
            let md = convert_json_to_markdown(&decoded);
            if md.trim().is_empty() {
                (ConvertOutcome::Empty, Vec::new(), String::new())
            } else {
                (ConvertOutcome::Markdown(md), Vec::new(), String::new())
            }
        }
        _ => (
            ConvertOutcome::UnsupportedContentType(mime),
            Vec::new(),
            String::new(),
        ),
    }
}

/// Parses a `robots.txt` file for global sitemaps and rules matching `ralo` or `*`.
pub fn parse_robots_txt(raw: &str) -> RobotsRules {
    let input = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);
    let mut sitemaps: Vec<String> = Vec::new();
    let mut star_disallow: Vec<String> = Vec::new();
    let mut star_allow: Vec<String> = Vec::new();
    let mut ralo_disallow: Vec<String> = Vec::new();
    let mut ralo_allow: Vec<String> = Vec::new();

    let mut has_ralo_group = false;
    let mut current_star = false;
    let mut current_ralo = false;
    let mut seen_rule = false;

    for raw_line in input.lines() {
        let no_comment = match raw_line.find('#') {
            Some(idx) => &raw_line[..idx],
            None => raw_line,
        };
        let line = no_comment.trim();
        if line.is_empty() {
            if seen_rule {
                current_star = false;
                current_ralo = false;
                seen_rule = false;
            }
            continue;
        }

        let Some((raw_key, raw_val)) = line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val = raw_val.trim();

        match key.as_str() {
            "sitemap" => {
                if !val.is_empty() && !sitemaps.iter().any(|s| s == val) {
                    sitemaps.push(val.to_owned());
                }
            }
            "user-agent" => {
                if seen_rule {
                    current_star = false;
                    current_ralo = false;
                    seen_rule = false;
                }
                let token = val.split('/').next().unwrap_or("").trim();
                if token == "*" {
                    current_star = true;
                } else if token.eq_ignore_ascii_case("ralo")
                    || token.eq_ignore_ascii_case("ralokb")
                {
                    current_ralo = true;
                    has_ralo_group = true;
                }
            }
            "disallow" => {
                seen_rule = true;
                if !val.is_empty() {
                    if current_star {
                        star_disallow.push(val.to_owned());
                    }
                    if current_ralo {
                        ralo_disallow.push(val.to_owned());
                    }
                }
            }
            "allow" => {
                seen_rule = true;
                if !val.is_empty() {
                    if current_star {
                        star_allow.push(val.to_owned());
                    }
                    if current_ralo {
                        ralo_allow.push(val.to_owned());
                    }
                }
            }
            _ => {
                seen_rule = true;
            }
        }
    }

    if has_ralo_group {
        RobotsRules {
            disallow: ralo_disallow,
            allow: ralo_allow,
            sitemaps,
        }
    } else {
        RobotsRules {
            disallow: star_disallow,
            allow: star_allow,
            sitemaps,
        }
    }
}

impl RobotsRules {
    /// Checks whether `path_and_query` is allowed under longest-match rules (`Allow` wins ties).
    pub fn is_allowed(&self, path_and_query: &str) -> bool {
        let target = if path_and_query.is_empty() {
            "/"
        } else {
            path_and_query
        };

        let best_allow = self
            .allow
            .iter()
            .filter(|pat| robots_pattern_matches(pat, target))
            .map(String::len)
            .max();
        let best_disallow = self
            .disallow
            .iter()
            .filter(|pat| robots_pattern_matches(pat, target))
            .map(String::len)
            .max();

        match (best_allow, best_disallow) {
            (None, None) => true,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(a), Some(d)) => a >= d,
        }
    }
}

fn robots_pattern_matches(pattern: &str, path: &str) -> bool {
    let (pat, anchored) = match pattern.strip_suffix('$') {
        Some(p) => (p.as_bytes(), true),
        None => (pattern.as_bytes(), false),
    };
    let text = path.as_bytes();
    let mut pi: usize = 0_usize;
    let mut ti: usize = 0_usize;
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0_usize;

    while ti < text.len() {
        if pi < pat.len() && pat[pi] == b'*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1_usize;
        } else if pi < pat.len() && pat[pi] == text[ti] {
            pi += 1_usize;
            ti += 1_usize;
        } else if !anchored && pi == pat.len() {
            return true;
        } else if let Some(sp) = star_pi {
            pi = sp + 1_usize;
            star_ti += 1_usize;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1_usize;
    }
    pi == pat.len()
}

/// Parses an XML sitemap or sitemap index and extracts all `<loc>` entries.
pub fn parse_sitemap_xml(xml: &str) -> SitemapKind {
    let stripped = strip_xml_comments(xml.strip_prefix('\u{FEFF}').unwrap_or(xml));
    let is_index = has_xml_tag_ci(&stripped, "sitemapindex");
    let locs = extract_xml_loc_elements(&stripped);
    if is_index {
        SitemapKind::SitemapIndex(locs)
    } else {
        SitemapKind::UrlSet(locs)
    }
}

fn strip_xml_comments(xml: &str) -> String {
    let bytes = xml.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut pos: usize = 0_usize;

    while pos < len {
        if let Some(rel) = find_bytes(&bytes[pos..], b"<!--") {
            out.push_str(&xml[pos..pos + rel]);
            let after = pos + rel + 4_usize;
            if let Some(end_rel) = find_bytes(&bytes[after..], b"-->") {
                pos = after + end_rel + 3_usize;
            } else {
                break;
            }
        } else {
            out.push_str(&xml[pos..]);
            break;
        }
    }

    out
}

fn has_xml_tag_ci(xml: &str, local_name: &str) -> bool {
    let bytes = xml.as_bytes();
    let len = bytes.len();
    let mut pos: usize = 0_usize;

    while pos < len {
        let Some(rel_lt) = bytes[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        let tag_start = pos + rel_lt + 1_usize;
        if tag_start >= len {
            break;
        }
        if bytes[tag_start] == b'!' || bytes[tag_start] == b'?' || bytes[tag_start] == b'/' {
            pos = tag_start;
            continue;
        }
        let mut cursor = tag_start;
        while cursor < len && is_tag_name_byte(bytes[cursor]) {
            cursor += 1_usize;
        }
        let full_name = &xml[tag_start..cursor];
        let local = full_name.rsplit(':').next().unwrap_or(full_name);
        if local.eq_ignore_ascii_case(local_name) {
            return true;
        }
        pos = cursor.max(tag_start);
    }

    false
}

fn extract_xml_loc_elements(xml: &str) -> Vec<String> {
    let bytes = xml.as_bytes();
    let len = bytes.len();
    let mut pos: usize = 0_usize;
    let mut locs = Vec::new();

    while pos < len {
        let Some(rel_lt) = bytes[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        let open_start = pos + rel_lt + 1_usize;
        if open_start >= len {
            break;
        }
        if bytes[open_start] == b'/' || bytes[open_start] == b'!' || bytes[open_start] == b'?' {
            pos = open_start;
            continue;
        }

        let mut cursor = open_start;
        while cursor < len && is_tag_name_byte(bytes[cursor]) {
            cursor += 1_usize;
        }
        let full_name = &xml[open_start..cursor];
        let local = full_name.rsplit(':').next().unwrap_or(full_name);

        let Some(gt_rel) = bytes[cursor..].iter().position(|&b| b == b'>') else {
            break;
        };
        let tag_end = cursor + gt_rel + 1_usize;

        if !local.eq_ignore_ascii_case("loc") {
            pos = tag_end;
            continue;
        }

        // Check self-closing `<loc/>`
        if tag_end >= 2_usize && bytes[tag_end - 2_usize] == b'/' {
            pos = tag_end;
            continue;
        }

        let content_start = tag_end;
        let mut scan = content_start;
        let mut inner = String::new();
        let mut closed = false;

        while scan < len {
            if starts_with_ignore_ascii_case(&bytes[scan..], b"<![CDATA[") {
                let cdata_start = scan + 9_usize;
                if let Some(end_rel) = find_bytes(&bytes[cdata_start..], b"]]>") {
                    inner.push_str(&xml[cdata_start..cdata_start + end_rel]);
                    scan = cdata_start + end_rel + 3_usize;
                    continue;
                }
                inner.push_str(&xml[cdata_start..]);
                scan = len;
                break;
            }
            if bytes[scan..].starts_with(b"</") {
                let close_name_start = scan + 2_usize;
                let mut close_cursor = close_name_start;
                while close_cursor < len && is_tag_name_byte(bytes[close_cursor]) {
                    close_cursor += 1_usize;
                }
                let close_full = &xml[close_name_start..close_cursor];
                let close_local = close_full.rsplit(':').next().unwrap_or(close_full);
                if close_local.eq_ignore_ascii_case("loc") {
                    if let Some(c_gt) = bytes[close_cursor..].iter().position(|&b| b == b'>') {
                        pos = close_cursor + c_gt + 1_usize;
                    } else {
                        pos = len;
                    }
                    closed = true;
                    break;
                }
            }

            let next_lt = bytes[scan + 1_usize..]
                .iter()
                .position(|&b| b == b'<')
                .map_or(len, |r| scan + 1_usize + r);
            inner.push_str(&decode_html_entities(&xml[scan..next_lt]));
            scan = next_lt;
        }

        if !closed {
            pos = scan;
        }

        let trimmed = inner.trim();
        if !trimmed.is_empty() {
            locs.push(trimmed.to_owned());
        }
    }

    locs
}

/// Returns true when both URLs have matching scheme, host (case-insensitive), and effective port.
pub fn same_origin(a: &Url, b: &Url) -> bool {
    let (Some(ha), Some(hb)) = (a.host_str(), b.host_str()) else {
        return false;
    };
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && ha.eq_ignore_ascii_case(hb)
        && a.port_or_known_default() == b.port_or_known_default()
}

/// Canonicalizes a crawl URL by removing any `#fragment`.
pub fn canonicalize_crawl_url(url: &Url) -> String {
    let mut cloned = url.clone();
    cloned.set_fragment(None);
    cloned.to_string()
}

/// Derives a deterministic `url-<16-hex>` document ID from a canonical URL using SHA-256.
pub fn url_to_doc_id(canonical_url: &str) -> String {
    let digest: [u8; 32] = Sha256::digest(canonical_url.as_bytes()).into();
    let mut hex = String::with_capacity(16_usize);
    for b in &digest[..8_usize] {
        let _ = write!(hex, "{b:02x}");
    }
    format!("url-{hex}")
}

/// Builds a clean, filesystem-safe `.md` filename (`<= 120` chars) from a URL's host and path.
pub fn url_to_filename(url: &Url) -> String {
    let host = url.host_str().unwrap_or("site");
    let path = url.path().trim_matches('/');
    let combined = if path.is_empty() {
        host.to_owned()
    } else {
        format!("{host}-{path}")
    };

    let mut stem = String::with_capacity(combined.len().min(MAX_FILENAME_LEN));
    let mut prev_dash = true;
    for b in combined.bytes() {
        if b.is_ascii_alphanumeric() {
            stem.push(b.to_ascii_lowercase() as char);
            prev_dash = false;
        } else if b == b'_' {
            stem.push('_');
            prev_dash = false;
        } else if !prev_dash {
            stem.push('-');
            prev_dash = true;
        }
    }

    let trimmed = stem.trim_matches('-');
    let max_stem_len = MAX_FILENAME_LEN.saturating_sub(3_usize);
    let capped = if trimmed.len() > max_stem_len {
        trimmed[..max_stem_len].trim_end_matches('-')
    } else {
        trimmed
    };

    if capped.is_empty() {
        "page.md".to_owned()
    } else {
        format!("{capped}.md")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_google_docs_and_sheets() {
        let doc = Url::parse("https://Docs.Google.com/document/d/1AbCdEfGhIjKlMnOp/edit").unwrap();
        assert_eq!(
            rewrite_public_doc_url(&doc).unwrap().as_str(),
            "https://docs.google.com/document/d/1AbCdEfGhIjKlMnOp/export?format=txt"
        );

        let sheet_frag =
            Url::parse("https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/edit#gid=98765")
                .unwrap();
        assert_eq!(
            rewrite_public_doc_url(&sheet_frag).unwrap().as_str(),
            "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/export?format=csv&gid=98765"
        );

        let sheet_query = Url::parse(
            "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/view?usp=sharing&gid=42",
        )
        .unwrap();
        assert_eq!(
            rewrite_public_doc_url(&sheet_query).unwrap().as_str(),
            "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/export?format=csv&gid=42"
        );

        let short_id = Url::parse("https://docs.google.com/document/d/abc/edit").unwrap();
        assert!(rewrite_public_doc_url(&short_id).is_none());

        let other_host = Url::parse("https://example.com/document/d/1AbCdEfGhIjKlMnOp").unwrap();
        assert!(rewrite_public_doc_url(&other_host).is_none());
    }

    #[test]
    fn html_conversion_handles_semantic_tags_tables_and_links() {
        let html = r##"<!doctype html>
<html>
<head>
  <title>Ignored Title</title>
  <script>const x = "<a href='/nope'>fake</a>";</script>
  <style>body { color: #000; }</style>
</head>
<body>
  <nav><a href="/nav-only">Menu</a></nav>
  <main>
    <p><a href="/">Home</a> &rsaquo; <a href="/catalog">Catalog</a></p>
    <h1>Smart Hub &amp; Bridge</h1>
    <img src="https://example.com/hub.png" alt="Hub">
    <p>Brand: <b>Acme</b> &middot; Code: <code>HUB-10</code></p>
    <p>Total: <b>$49.00</b> &middot; In stock</p>
    <p>Compact wired gateway bridging local smart sensors with low-latency LAN control and automatic failover.</p>
    <h2>Highlights</h2>
    <ul>
      <li>Wired Ethernet</li>
      <li>Low latency<ul><li>Sub-millisecond</li></ul></li>
    </ul>
    <h2>Specs</h2>
    <table>
      <tr><th>Brand</th><td>Acme</td></tr>
      <tr><th>Protocol</th><td>Zigbee &amp; Thread</td></tr>
    </table>
    <dl>
      <dt>Warranty</dt>
      <dd>12 months</dd>
    </dl>
  </main>
  <footer><a href="https://other.example/out">External</a></footer>
  <script src="/app.js"></script>
</body>
</html>"##;
        let base = Url::parse("https://example.com/items/hub").unwrap();
        let out = convert_html_to_markdown(html, &base);

        assert_eq!(out.script_count, 2_usize);
        assert!(!out.is_spa);
        assert_eq!(out.title, "Smart Hub & Bridge");
        assert!(out.markdown.contains("# Smart Hub & Bridge"));
        assert!(out.markdown.contains("Brand: **Acme** · Code: `HUB-10`"));
        assert!(out.markdown.contains("Total: **$49.00** · In stock"));
        assert!(out.markdown.contains("* Wired Ethernet\n* Low latency\n  * Sub-millisecond"));
        assert!(out.markdown.contains("|  |  |\n| --- | --- |\n| Brand | Acme |"));
        assert!(out.markdown.contains("**Warranty**: 12 months"));
        assert!(!out.markdown.contains("hub.png"));
        assert!(!out.markdown.contains("Ignored Title"));
        assert!(!out.markdown.contains("Menu"));
        assert_eq!(
            out.links,
            vec![
                "https://example.com/nav-only".to_owned(),
                "https://example.com/".to_owned(),
                "https://example.com/catalog".to_owned(),
            ]
        );
    }

    #[test]
    fn html_bold_spaces_and_spa_detection() {
        let base = Url::parse("https://example.com/").unwrap();
        let bold_html = "<p>Price:<b> 100 </b>USD</p>";
        let bold_out = convert_html_to_markdown(bold_html, &base);
        assert_eq!(bold_out.markdown, "Price: **100** USD");

        let spa_html = "<html><body><div id='root'></div><script src='a.js'></script><script src='b.js'></script></body></html>";
        let spa_out = convert_html_to_markdown(spa_html, &base);
        assert!(spa_out.is_spa);
        assert_eq!(spa_out.visible_chars, 0_usize);
        assert_eq!(spa_out.script_count, 2_usize);

        // Trang sản phẩm ngắn do máy chủ dựng sẵn (h1 + giá, nhiều script) KHÔNG phải SPA.
        let short_product = "<html><body><main><h1>Công Tắc Basic mini Wifi 16A</h1><p>Giá: 100.000₫ · Còn hàng</p></main><script src='a.js'></script><script src='b.js'></script><script src='c.js'></script></body></html>";
        let sp_out = convert_html_to_markdown(short_product, &base);
        assert!(sp_out.visible_chars < 200_usize);
        assert!(!sp_out.is_spa);
        assert!(sp_out.markdown.contains("100.000₫"));

        // Chỉ có JSON-LD Product, thân trang trống ⇒ vẫn đọc được từ dữ liệu cấu trúc.
        let ld_only = r#"<html><head><script type="application/ld+json">{"@type":"Product","name":"Ổ cắm Zigbee","offers":{"price":"250000","priceCurrency":"VND"}}</script></head><body><div id="app"></div><script src="a.js"></script><script src="b.js"></script></body></html>"#;
        let ld_out = convert_html_to_markdown(ld_only, &base);
        assert!(!ld_out.is_spa);
        assert!(ld_out.markdown.contains("Ổ cắm Zigbee"));
    }

    #[test]
    fn csv_and_json_conversion() {
        let csv = "\u{FEFF}Name,Note\r\n\"Item, A\",\"a|b\"\r\nOnlyOne\r\n\r\n";
        let md = convert_csv_to_markdown(csv);
        assert_eq!(
            md,
            "| Name | Note |\n| --- | --- |\n| Item, A | a\\|b |\n| OnlyOne |  |"
        );

        let json_raw = r#"{"title":"Guide","tags":["a","b"],"nested":{"ok":true}}"#;
        let json_md = convert_json_to_markdown(json_raw);
        assert!(json_md.contains("- **title**: Guide"));
        assert!(json_md.contains("- **tags**:\n  - a\n  - b"));
        assert!(json_md.contains("- **nested**:\n  - **ok**: true"));

        let scalar_md = convert_json_to_markdown("42");
        assert_eq!(scalar_md, "```json\n42\n```");
    }

    #[test]
    fn content_type_dispatch_and_nul_rejection() {
        let url = Url::parse("https://example.com/doc").unwrap();
        assert_eq!(
            normalize_content_type(Some("Text/HTML; charset=utf-8")),
            "text/html"
        );
        assert_eq!(
            convert_by_content_type(Some("application/pdf"), b"%PDF-1.4", &url),
            (ConvertOutcome::UnsupportedPdf, Vec::new())
        );
        assert_eq!(
            convert_by_content_type(Some("text/plain"), b"bad\0text", &url),
            (ConvertOutcome::Empty, Vec::new())
        );
        assert_eq!(
            convert_by_content_type(Some("image/png"), b"\x89PNG", &url),
            (
                ConvertOutcome::UnsupportedContentType("image/png".to_owned()),
                Vec::new()
            )
        );

        let (md_outcome, md_links, md_title) = convert_by_content_type_with_title(
            Some("text/markdown; charset=utf-8"),
            b"Intro text\n# Guide Overview\nDetails here.\n",
            &url,
        );
        assert!(matches!(md_outcome, ConvertOutcome::Markdown(_)));
        assert!(md_links.is_empty());
        assert_eq!(md_title, "Guide Overview");

        let (_plain_outcome, _plain_links, plain_title) = convert_by_content_type_with_title(
            Some("text/plain"),
            b"Plain document without heading",
            &url,
        );
        assert_eq!(plain_title, "");

        let (_csv_outcome, _csv_links, csv_title) =
            convert_by_content_type_with_title(Some("text/csv"), b"A,B\n1,2\n", &url);
        assert_eq!(csv_title, "");

        let (_json_outcome, _json_links, json_title) =
            convert_by_content_type_with_title(Some("application/json"), br#"{"a":1}"#, &url);
        assert_eq!(json_title, "");
    }

    #[test]
    fn json_ld_graph_product_without_price_and_meta_fallback() {
        let html = r##"<!doctype html>
<html>
<head>
  <title>Head Title Fallback</title>
  <meta name="twitter:data1" content="999.000">
  <meta name="twitter:data2" content="OutOfStock">
  <script type="application/ld+json">
  {
    "@context": "https://schema.org",
    "@graph": [
      {"@type": "WebSite", "name": "Example Shop"},
      {
        "@type": "Product",
        "name": "Alpha &amp; Beta Bedding",
        "sku": "AB-100",
        "mainEntityOfPage": {"@id": "https://example.com/items/ab-100/#webpage"},
        "offers": {
          "shippingDetails": {"@type": "OfferShippingDetails"}
        }
      }
    ]
  }
  </script>
</head>
<body>
  <main>
    <h1>Alpha &amp; Beta Bedding</h1>
    <p>Detailed product overview with plenty of text so main container selection succeeds cleanly without noise.</p>
    <table>
      <tr><th>Size</th><th>List Price</th></tr>
      <tr><td>Queen</td><td>1,250,000</td></tr>
    </table>
  </main>
</body>
</html>"##;
        let base = Url::parse("https://example.com/items/ab-100").unwrap();
        let out = convert_html_to_markdown(html, &base);

        assert_eq!(out.script_count, 0_usize);
        assert_eq!(out.title, "Alpha & Beta Bedding");
        assert!(out.markdown.contains("- Tên: Alpha & Beta Bedding"));
        assert!(out.markdown.contains("- Mã: AB-100"));
        assert!(out.markdown.contains("- URL: https://example.com/items/ab-100/#webpage"));
        assert!(!out.markdown.contains("- Giá:"));
        assert!(!out.markdown.contains("- Tình trạng:"));
        assert!(!out.markdown.contains("không có giá"));
        assert!(!out.markdown.contains("999.000"));
        assert!(out.markdown.contains("| Queen | 1,250,000 |"));

        let agg_html = r##"<!doctype html>
<html>
<head>
  <title>Aggregate Offer Title</title>
  <meta property="og:price:amount" content="450000">
  <meta property="og:price:currency" content="VND">
  <meta property="product:availability" content="https://schema.org/PreOrder">
  <script type="application/ld+json">
  {
    "@context": "https://schema.org",
    "@type": "https://schema.org/Product",
    "name": "Catalog Bundle",
    "mpn": "CAT-42",
    "offers": {
      "@type": "AggregateOffer",
      "lowPrice": 150000,
      "highPrice": 350000,
      "priceCurrency": "VND",
      "availability": "https://schema.org/LimitedAvailability"
    }
  }
  </script>
</head>
<body><p>Short body</p></body>
</html>"##;
        let agg_out = convert_html_to_markdown(agg_html, &base);
        assert_eq!(agg_out.title, "Catalog Bundle");
        assert!(agg_out.markdown.contains("- Tên: Catalog Bundle"));
        assert!(agg_out.markdown.contains("- Mã: CAT-42"));
        assert!(agg_out.markdown.contains("- Giá: 150000 - 350000 VND"));
        assert!(agg_out.markdown.contains("- Tình trạng: Số lượng có hạn"));

        let meta_html = r##"<!doctype html>
<html>
<head>
  <title>Meta Fallback Page</title>
  <meta property="product:price:amount" content="199.00">
  <meta property="product:price:currency" content="USD">
  <meta property="og:availability" content="OutOfStock">
</head>
<body><p>Body without heading</p></body>
</html>"##;
        let (_, _, meta_title) =
            convert_by_content_type_with_title(Some("text/html"), meta_html.as_bytes(), &base);
        assert_eq!(meta_title, "Meta Fallback Page");
        let meta_out = convert_html_to_markdown(meta_html, &base);
        assert!(meta_out.markdown.contains("- Giá: 199.00 USD"));
        assert!(meta_out.markdown.contains("- Tình trạng: Hết hàng"));
    }

    #[test]
    fn filters_aside_noise_classes_and_selects_main_container() {
        let html = r##"<!doctype html>
<html>
<head><title>Main Content Test</title></head>
<body>
  <header><p>Site Header Chrome</p></header>
  <section class="box-breadcrumb"><p>Home / Category / Item</p></section>
  <main>
    <div class="product-detail">
      <h1>Primary Sensor Module</h1>
      <p>Compact sensor module designed for indoor monitoring with wired connectivity and low power consumption.</p>
      <div class="product-share">Share buttons here</div>
    </div>
    <aside><p>Sidebar promotional widget</p></aside>
    <div aria-hidden="true"><p>Hidden accessibility text</p></div>
    <div role="complementary"><p>Complementary promo</p></div>
    <section class="box-home-products box-products-related">
      <h2>Related Products</h2>
      <p>Other item you do not want indexed</p>
    </section>
  </main>
  <div class="sidebar-right"><p>Outer sidebar text</p></div>
  <footer><p>Copyright Notice</p></footer>
</body>
</html>"##;
        let base = Url::parse("https://example.com/products/sensor").unwrap();
        let out = convert_html_to_markdown(html, &base);

        assert_eq!(out.title, "Primary Sensor Module");
        assert!(out.markdown.contains("# Primary Sensor Module"));
        assert!(out.markdown.contains("Compact sensor module"));
        assert!(!out.markdown.contains("Site Header Chrome"));
        assert!(!out.markdown.contains("Home / Category"));
        assert!(!out.markdown.contains("Share buttons"));
        assert!(!out.markdown.contains("Sidebar promotional"));
        assert!(!out.markdown.contains("Hidden accessibility"));
        assert!(!out.markdown.contains("Complementary promo"));
        assert!(!out.markdown.contains("Related Products"));
        assert!(!out.markdown.contains("Outer sidebar"));
        assert!(!out.markdown.contains("Copyright Notice"));

        let article_html = format!(
            "<html><body><div class=\"sidebar\"><p>Nav links</p></div><article><h1>Long Article Title</h1><p>{}</p></article></body></html>",
            "Word ".repeat(60_usize)
        );
        let article_out = convert_html_to_markdown(&article_html, &base);
        assert_eq!(article_out.title, "Long Article Title");
        assert!(article_out.markdown.contains("# Long Article Title"));
        assert!(!article_out.markdown.contains("Nav links"));
    }

    #[test]
    fn robots_and_sitemap_and_url_helpers() {
        let robots_raw = "\
User-agent: *
Disallow: /

User-agent: OtherBot
User-agent: ralo
Disallow: /admin
Allow: /admin/public$
Disallow: /*.pdf$
Sitemap: https://example.com/sitemap.xml
";
        let rules = parse_robots_txt(robots_raw);
        assert_eq!(rules.sitemaps, vec!["https://example.com/sitemap.xml".to_owned()]);
        assert!(rules.is_allowed("/"));
        assert!(!rules.is_allowed("/admin/secret"));
        assert!(rules.is_allowed("/admin/public"));
        assert!(!rules.is_allowed("/admin/public/extra"));
        assert!(!rules.is_allowed("/files/manual.pdf"));
        assert!(rules.is_allowed("/files/manual.pdf?download=1"));

        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>https://example.com/a?x=1&amp;y=2</loc></url>
  <url><loc><![CDATA[https://example.com/b?x=1&y=2]]></loc></url>
</urlset>"#;
        assert_eq!(
            parse_sitemap_xml(xml),
            SitemapKind::UrlSet(vec![
                "https://example.com/a?x=1&y=2".to_owned(),
                "https://example.com/b?x=1&y=2".to_owned(),
            ])
        );

        let a = Url::parse("https://Example.COM:443/path#frag").unwrap();
        let b = Url::parse("https://example.com/other").unwrap();
        assert!(same_origin(&a, &b));
        assert_eq!(canonicalize_crawl_url(&a), "https://example.com/path");
        let id = url_to_doc_id("https://example.com/path");
        assert!(id.starts_with("url-"));
        assert_eq!(id.len(), 20_usize);
        let fname = url_to_filename(&a);
        assert!(fname.ends_with(".md"));
        assert!(fname.len() <= 120_usize);
    }
}
