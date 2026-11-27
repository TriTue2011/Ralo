//! Hỗ trợ Home Assistant Ingress (`ZALO_PC_INGRESS=1`): tin Supervisor 172.30.32.2, viết lại HTML/CSS và tiêm shim đường dẫn.
use axum::http::HeaderMap;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr};

pub const SUPERVISOR_IP: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 30, 32, 2));

pub fn env_enabled(raw: Option<&str>) -> bool {
    raw.is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

pub fn is_supervisor(ip: IpAddr) -> bool {
    let target = Ipv4Addr::new(172, 30, 32, 2);
    match ip {
        IpAddr::V4(v4) => v4 == target,
        IpAddr::V6(v6) => v6.to_ipv4_mapped() == Some(target),
    }
}

pub fn valid_prefix(raw: &str) -> Option<String> {
    let cleaned = raw.trim().trim_end_matches('/');
    let token = cleaned.strip_prefix("/api/hassio_ingress/")?;
    if !(8..=128).contains(&token.len()) { return None; }
    if !token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') { return None; }
    Some(cleaned.to_owned())
}

pub fn prefix_for(enabled: bool, peer: Option<IpAddr>, headers: &HeaderMap) -> Option<String> {
    if !enabled { return None; }
    let ip = peer?;
    if !is_supervisor(ip) { return None; }
    let mut values = headers.get_all("x-ingress-path").iter();
    let first = values.next()?;
    if values.next().is_some() { return None; }
    valid_prefix(first.to_str().ok()?)
}

pub fn shim_js(prefix: &str) -> String {
    let Some(prefix) = valid_prefix(prefix) else { return String::new(); };
    format!(
        "(function(){{var P='{prefix}';window.__zIng=P;\
function fix(u){{return(typeof u==='string'&&u.charAt(0)==='/'&&u.charAt(1)!=='/'&&u.indexOf(P+'/')!==0)?P+u:u}}\
var F=window.fetch;if(F)window.fetch=function(i,o){{return F.call(this,fix(i),o)}};\
var X=XMLHttpRequest.prototype.open;XMLHttpRequest.prototype.open=function(m,u){{arguments[1]=fix(u);return X.apply(this,arguments)}};\
function prop(C,n){{var d=Object.getOwnPropertyDescriptor(C.prototype,n);if(d&&d.set)Object.defineProperty(C.prototype,n,{{configurable:true,enumerable:d.enumerable,get:d.get,set:function(v){{d.set.call(this,fix(v))}}}})}}\
[[HTMLImageElement,'src'],[HTMLMediaElement,'src'],[HTMLSourceElement,'src'],[HTMLScriptElement,'src'],[HTMLAnchorElement,'href'],[HTMLLinkElement,'href'],[HTMLFormElement,'action'],[HTMLIFrameElement,'src']].forEach(function(a){{prop(a[0],a[1])}});\
var S=Element.prototype.setAttribute;Element.prototype.setAttribute=function(n,v){{if(/^(src|href|action)$/i.test(n))v=fix(v);return S.call(this,n,v)}};\
var E=window.EventSource;if(E){{var NE=function(u,o){{return new E(fix(u),o)}};NE.prototype=E.prototype;NE.CONNECTING=0;NE.OPEN=1;NE.CLOSED=2;window.EventSource=NE}}\
var O=window.open;window.open=function(u){{arguments[0]=fix(u);return O.apply(window,arguments)}};}})();"
    )
}

pub fn shim_csp_hash(prefix: &str) -> String {
    let js = shim_js(prefix);
    if js.is_empty() { return String::new(); }
    let digest = Sha256::digest(js.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

pub fn rewrite_html(html: &str, prefix: &str) -> String {
    let Some(prefix) = valid_prefix(prefix) else { return html.to_owned(); };
    let js = shim_js(&prefix);
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len() + js.len() + 64);
    let mut last = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let attr_len = match bytes[i] {
            b'h' if html[i..].starts_with("href") => 4,
            b's' if html[i..].starts_with("src") => 3,
            b'a' if html[i..].starts_with("action") => 6,
            _ => {
                i += 1;
                continue;
            }
        };
        let boundary = html[..i]
            .chars()
            .next_back()
            .is_none_or(|c| c != '_' && !c.is_alphanumeric());
        if !boundary {
            i += 1;
            continue;
        }
        let trimmed = html[i + attr_len..].trim_start();
        if !trimmed.starts_with('=') {
            i += 1;
            continue;
        }
        let after_eq = trimmed[1..].trim_start();
        if !after_eq.starts_with(['"', '\'']) {
            i += 1;
            continue;
        }
        let slash_offset = html.len() - after_eq.len() + 1;
        if bytes.get(slash_offset) == Some(&b'/') && bytes.get(slash_offset + 1) != Some(&b'/') {
            out.push_str(&html[last..slash_offset]);
            out.push_str(&prefix);
            out.push('/');
            last = slash_offset + 1;
            i = last;
            continue;
        }
        i += 1;
    }
    out.push_str(&html[last..]);

    let tag = format!("<script>{js}</script>");
    if let Some(pos) = out.as_bytes().windows(6).position(|w| w.eq_ignore_ascii_case(b"<head>")) {
        let mut final_out = String::with_capacity(out.len() + tag.len());
        final_out.push_str(&out[..pos + 6]);
        final_out.push_str(&tag);
        final_out.push_str(&out[pos + 6..]);
        final_out
    } else {
        format!("{tag}{out}")
    }
}

pub fn rewrite_css(css: &str, prefix: &str) -> String {
    let Some(prefix) = valid_prefix(prefix) else { return css.to_owned(); };
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len() + 128);
    let mut last = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'u' || !css[i..].starts_with("url(") {
            i += 1;
            continue;
        }
        let after_paren = css[i + 4..].trim_start();
        let after_quote = after_paren.strip_prefix(['"', '\'']).unwrap_or(after_paren);
        let slash_offset = css.len() - after_quote.len();
        if bytes.get(slash_offset) == Some(&b'/') && bytes.get(slash_offset + 1) != Some(&b'/') {
            out.push_str(&css[last..slash_offset]);
            out.push_str(&prefix);
            out.push('/');
            last = slash_offset + 1;
            i = last;
            continue;
        }
        i += 1;
    }
    out.push_str(&css[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderName, HeaderValue};
    use serde_json::Value;

    #[test]
    fn python_ingress_vectors_match_byte_for_byte() {
        let raw = include_str!("../tests/contract/b55-ingress-vectors.json");
        let doc: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(doc["supervisor_ip"].as_str().unwrap(), SUPERVISOR_IP.to_string());

        for case in doc["prefix_cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let enabled = case["enabled"].as_bool().unwrap();
            let ip = case["client_ip"].as_str().map(|s| s.parse::<IpAddr>().unwrap());
            let mut headers = HeaderMap::new();
            for (k, v) in case["headers"].as_object().unwrap() {
                let val = v.as_str().unwrap();
                if let Ok(hv) = HeaderValue::from_str(val) {
                    headers.insert(HeaderName::from_bytes(k.as_bytes()).unwrap(), hv);
                } else {
                    assert!(valid_prefix(val).is_none(), "{name}");
                }
            }
            let got = prefix_for(enabled, ip, &headers).unwrap_or_default();
            assert_eq!(got, case["expected"].as_str().unwrap(), "{name}");
        }

        for case in doc["html_cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let got = rewrite_html(case["input"].as_str().unwrap(), case["prefix"].as_str().unwrap());
            assert_eq!(got, case["expected"].as_str().unwrap(), "{name}");
        }

        for case in doc["css_cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let got = rewrite_css(case["input"].as_str().unwrap(), case["prefix"].as_str().unwrap());
            assert_eq!(got, case["expected"].as_str().unwrap(), "{name}");
        }

        for case in doc["shim_cases"].as_array().unwrap() {
            let p = case["prefix"].as_str().unwrap();
            assert_eq!(shim_js(p), case["expected_js"].as_str().unwrap(), "{p}");
            assert_eq!(shim_csp_hash(p), case["expected_csp_sha256"].as_str().unwrap(), "{p}");
        }
    }

    #[test]
    fn duplicate_header_and_ipv4_mapped_supervisor_checks() {
        let mut headers = HeaderMap::new();
        headers.append("x-ingress-path", HeaderValue::from_static("/api/hassio_ingress/fake_token-1234"));
        headers.append("x-ingress-path", HeaderValue::from_static("/api/hassio_ingress/other_token-5678"));
        assert!(prefix_for(true, Some(SUPERVISOR_IP), &headers).is_none());

        let mut single = HeaderMap::new();
        single.insert("x-ingress-path", HeaderValue::from_static("/api/hassio_ingress/fake_token-1234"));
        let mapped_ok: IpAddr = "::ffff:172.30.32.2".parse().unwrap();
        let mapped_bad: IpAddr = "::ffff:172.30.32.3".parse().unwrap();
        assert_eq!(prefix_for(true, Some(mapped_ok), &single).as_deref(), Some("/api/hassio_ingress/fake_token-1234"));
        assert!(prefix_for(true, Some(mapped_bad), &single).is_none());
        assert!(env_enabled(Some("yes")));
        assert!(!env_enabled(Some("0")));
    }
}
