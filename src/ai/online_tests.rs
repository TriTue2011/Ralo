use std::{
    collections::HashMap,
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use reqwest::Url;

use crate::{
    ai::{
        kb::{
            Category, CategorySourceInput, DocMeta, KbSourceConfig, KbSourceKind, KbStore,
            MAX_ONLINE_TOTAL_BYTES, OnlineCategoryState, OnlineSyncError, OnlineSyncStatus,
        },
        online_convert::{
            ConvertOutcome, convert_by_content_type, convert_html_to_markdown,
            rewrite_public_doc_url,
        },
        online_sync::{
            OnlineSyncOptions, compute_round_retry_wait_ms, is_retryable_http_status,
            parse_retry_after_value, should_run_scheduled_sync, sync_online_category,
        },
    },
    net_guard,
    test_support::Fixture,
};

const SP_HTML: &str = include_str!("../../tests/fixtures/kho-online/sp.html");
const MAU2_HTML: &str = include_str!("../../tests/fixtures/kho-online/mau2-wordpress-sp.html");

struct LocalMockServer {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl LocalMockServer {
    async fn spawn(router: Router) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        Self { addr, task }
    }
}

impl Drop for LocalMockServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn setup_local_online_kb(
    root: &Path,
    label: &str,
    cong_khai: bool,
    online_url: &str,
) -> (Arc<KbStore>, Category) {
    let seed = KbStore::new(root);
    let mut cat = seed
        .create_category_with_source(
            label,
            cong_khai,
            "local test online kb",
            Some("online-test"),
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://placeholder.example/".to_owned(),
                    online_auth_type: "none".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            0_u16,
        )
        .unwrap();
    drop(seed);
    cat.source_config.online_url = online_url.to_owned();
    let cats_path = root.join("ai_kb").join("categories.json");
    let bytes = serde_json::to_vec_pretty(&vec![cat.clone()]).unwrap();
    std::fs::write(&cats_path, bytes).unwrap();
    let kb = Arc::new(KbStore::new(root));
    (kb, cat)
}

#[tokio::test]
async fn convert_sp_html_matches_sp_md_and_retrieves_price_with_source() {
    let base = Url::parse(
        "https://app.kinhbacsys.io.vn/sp/bo-dieu-khien-trung-tam-lan-tuya-moes-ho-tro-zigbee-ny8vezoznmtsrdj",
    )
    .unwrap();
    let out = convert_html_to_markdown(SP_HTML, &base);

    assert!(!out.is_spa);
    assert!(out.markdown.len() < 4000_usize);
    assert!(
        out.markdown
            .contains("# Bộ điều khiển trung tâm LAN Tuya Moes hỗ trợ zigbee")
    );
    assert!(out.markdown.contains("Mã: TUYA-228"));
    assert!(out.markdown.contains("Giá: **959.000₫**"));
    assert!(out.markdown.contains("| Thương hiệu | Moes |"));
    assert!(out.markdown.contains("| Hệ sinh thái | Tuya / Smart Life |"));
    assert!(out.markdown.contains("| Kết nối | Zigbee |"));
    assert!(out.markdown.contains("| Bảo hành | 12 tháng 1 đổi 1 |"));
    assert!(out.markdown.contains("https://app.kinhbacsys.io.vn/"));

    let lower_md = out.markdown.to_ascii_lowercase();
    assert!(!lower_md.contains("<script"));
    assert!(!lower_md.contains("<style"));
    assert!(!lower_md.contains("<svg"));
    assert!(!lower_md.contains("<form"));

    let server = LocalMockServer::spawn(Router::new().route(
        "/sp/bo-dieu-khien-trung-tam-lan-tuya-moes-ho-tro-zigbee-ny8vezoznmtsrdj",
        get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], SP_HTML) }),
    ))
    .await;

    let root = Fixture::new();
    let url = format!(
        "http://{}/sp/bo-dieu-khien-trung-tam-lan-tuya-moes-ho-tro-zigbee-ny8vezoznmtsrdj",
        server.addr
    );
    let (kb, cat) = setup_local_online_kb(&root.0, "Sản phẩm mẫu", true, &url);

    let status = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    assert_eq!(status.page_count, 1_usize);

    let res = kb.retrieve("giá bộ điều khiển trung tâm moes", &[cat.id], true, 0.25_f64);
    assert!(res.grounded);
    assert_eq!(res.reason, "ok");
    assert!(!res.chunks.is_empty());
    assert!(res.chunks[0].text.contains("Nguồn: http://127.0.0.1:"));
    assert!(
        res.chunks
            .iter()
            .any(|c| c.text.contains("959.000₫") && c.text.contains("Nguồn: http://127.0.0.1:"))
    );
}

#[tokio::test]
async fn sitemap_with_robots_and_cross_domain_filters_exact_3_docs() {
    let fetched_private = Arc::new(AtomicBool::new(false));
    let fetched_private_c = Arc::clone(&fetched_private);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let robots_body = format!(
        "User-agent: *\nDisallow: /private/\nSitemap: http://{addr}/sitemap.xml\n"
    );
    let sitemap_body = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/p1</loc></url>
  <url><loc>http://{addr}/p2</loc></url>
  <url><loc>http://{addr}/p3</loc></url>
  <url><loc>http://{addr}/private/secret</loc></url>
  <url><loc>https://other.example/x</loc></url>
</urlset>"##
    );

    let router = Router::new()
        .route(
            "/robots.txt",
            get(move || {
                let robots_body = robots_body.clone();
                async move { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], robots_body) }
            }),
        )
        .route(
            "/sitemap.xml",
            get(move || {
                let sitemap_body = sitemap_body.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        sitemap_body,
                    )
                }
            }),
        )
        .route(
            "/p1",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Trang P1</h1><p>Thông tin sản phẩm số một đầy đủ chi tiết.</p></body></html>",
                )
            }),
        )
        .route(
            "/p2",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Trang P2</h1><p>Thông tin sản phẩm số hai đầy đủ chi tiết.</p></body></html>",
                )
            }),
        )
        .route(
            "/p3",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Trang P3</h1><p>Thông tin sản phẩm số ba đầy đủ chi tiết.</p></body></html>",
                )
            }),
        )
        .route(
            "/private/secret",
            get(move || {
                let fetched_private_c = Arc::clone(&fetched_private_c);
                async move {
                    fetched_private_c.store(true, Ordering::SeqCst);
                    (
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html><body><h1>Secret</h1><p>Nội dung mật không được thu thập.</p></body></html>",
                    )
                }
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "Sitemap Test", true, &format!("http://{addr}/"));

    let status = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();

    assert_eq!(status.discovery_mode, "sitemap");
    assert_eq!(status.page_count, 3_usize);
    assert!(!fetched_private.load(Ordering::SeqCst));

    let docs = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs.len(), 3_usize);

    let urls: Vec<&str> = docs.iter().map(|d| d.source_url.as_str()).collect();
    assert!(urls.contains(&format!("http://{addr}/p1").as_str()));
    assert!(urls.contains(&format!("http://{addr}/p2").as_str()));
    assert!(urls.contains(&format!("http://{addr}/p3").as_str()));
    assert!(!urls.iter().any(|u| u.contains("/private/secret")));
    assert!(!urls.iter().any(|u| u.contains("other.example")));

    for doc in &docs {
        let body = std::fs::read_to_string(kb.kb_dir().join(&cat.id).join(format!("{}.txt", doc.id)))
            .unwrap();
        assert!(body.contains("Nguồn: http://127.0.0.1:"));
    }
}

#[tokio::test]
async fn sitemap_index_one_level_nested() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let index_xml = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <sitemap><loc>http://{addr}/sm-a.xml</loc></sitemap>
  <sitemap><loc>http://{addr}/sm-b.xml</loc></sitemap>
</sitemapindex>"##
    );
    let sm_a_xml = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/a1</loc></url>
  <url><loc>http://{addr}/a2</loc></url>
</urlset>"##
    );
    let sm_b_xml = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/b1</loc></url>
  <url><loc>http://{addr}/b2</loc></url>
</urlset>"##
    );

    let router = Router::new()
        .route(
            "/sitemap.xml",
            get(move || {
                let index_xml = index_xml.clone();
                async move { ([(header::CONTENT_TYPE, "application/xml")], index_xml) }
            }),
        )
        .route(
            "/sm-a.xml",
            get(move || {
                let sm_a_xml = sm_a_xml.clone();
                async move { ([(header::CONTENT_TYPE, "application/xml")], sm_a_xml) }
            }),
        )
        .route(
            "/sm-b.xml",
            get(move || {
                let sm_b_xml = sm_b_xml.clone();
                async move { ([(header::CONTENT_TYPE, "application/xml")], sm_b_xml) }
            }),
        )
        .route(
            "/a1",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Mục A1</h1><p>Nội dung nhánh A trang một đầy đủ thông tin.</p></body></html>",
                )
            }),
        )
        .route(
            "/a2",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Mục A2</h1><p>Nội dung nhánh A trang hai đầy đủ thông tin.</p></body></html>",
                )
            }),
        )
        .route(
            "/b1",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Mục B1</h1><p>Nội dung nhánh B trang một đầy đủ thông tin.</p></body></html>",
                )
            }),
        )
        .route(
            "/b2",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Mục B2</h1><p>Nội dung nhánh B trang hai đầy đủ thông tin.</p></body></html>",
                )
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "Sitemap Index", true, &format!("http://{addr}/"));

    let status = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();

    assert_eq!(status.discovery_mode, "sitemap");
    assert_eq!(status.page_count, 4_usize);
    let docs = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs.len(), 4_usize);
    let urls: Vec<&str> = docs.iter().map(|d| d.source_url.as_str()).collect();
    for path in ["/a1", "/a2", "/b1", "/b2"] {
        assert!(urls.contains(&format!("http://{addr}{path}").as_str()));
    }
}

#[tokio::test]
async fn four_diverse_self_created_fixtures() {
    // 1) Blog without sitemap -> discovery_mode == "single_and_links", 3 docs, external ignored
    {
        let server = LocalMockServer::spawn(
            Router::new()
                .route(
                    "/blog",
                    get(|| async {
                        (
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            r##"<html><body>
                                <h1>Nhật ký kỹ thuật</h1>
                                <p>Tổng hợp bài viết hướng dẫn sử dụng hệ thống.</p>
                                <ul>
                                    <li><a href="/blog/post-1">Bài 1</a></li>
                                    <li><a href="/blog/post-2">Bài 2</a></li>
                                    <li><a href="https://external.example/ad">Quảng cáo ngoài</a></li>
                                </ul>
                            </body></html>"##,
                        )
                    }),
                )
                .route(
                    "/blog/post-1",
                    get(|| async {
                        (
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            "<html><body><h1>Bài viết một</h1><p>Hướng dẫn cấu hình ban đầu chi tiết.</p></body></html>",
                        )
                    }),
                )
                .route(
                    "/blog/post-2",
                    get(|| async {
                        (
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            "<html><body><h1>Bài viết hai</h1><p>Hướng dẫn vận hành định kỳ hằng tuần.</p></body></html>",
                        )
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        let (kb, cat) = setup_local_online_kb(
            &root.0,
            "Blog",
            true,
            &format!("http://{}/blog", server.addr),
        );
        let status = sync_online_category(
            Arc::clone(&kb),
            &cat.id,
            0_u16,
            OnlineSyncOptions::for_local_test(),
        )
        .await
        .unwrap();

        assert_eq!(status.discovery_mode, "single_and_links");
        assert_eq!(status.page_count, 3_usize);
        let docs = kb.list_docs(&cat.id).unwrap();
        assert_eq!(docs.len(), 3_usize);
        assert!(!docs.iter().any(|d| d.source_url.contains("external.example")));
    }

    // 2) HTML price table <table><thead>...<tbody> -> GFM table & grounded retrieval
    {
        let price_html = r##"<html><body>
            <h1>Bảng giá dịch vụ bảo trì</h1>
            <table>
                <thead>
                    <tr><th>Gói dịch vụ</th><th>Đơn giá bảo trì định kỳ</th></tr>
                </thead>
                <tbody>
                    <tr><td>Gói Cơ Bản</td><td>500.000đ/tháng</td></tr>
                    <tr><td>Gói Doanh Nghiệp</td><td>1.200.000đ/tháng</td></tr>
                </tbody>
            </table>
        </body></html>"##;
        let conv = convert_html_to_markdown(
            price_html,
            &Url::parse("https://pricing.example.com/bang-gia").unwrap(),
        );
        assert!(conv.markdown.contains("| Gói dịch vụ | Đơn giá bảo trì định kỳ |"));
        assert!(conv.markdown.contains("| --- | --- |"));
        assert!(conv.markdown.contains("| Gói Cơ Bản | 500.000đ/tháng |"));

        let server = LocalMockServer::spawn(Router::new().route(
            "/bang-gia",
            get(move || async move {
                ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], price_html)
            }),
        ))
        .await;

        let root = Fixture::new();
        let (kb, cat) = setup_local_online_kb(
            &root.0,
            "Bảng giá",
            true,
            &format!("http://{}/bang-gia", server.addr),
        );
        let status = sync_online_category(
            Arc::clone(&kb),
            &cat.id,
            0_u16,
            OnlineSyncOptions::for_local_test(),
        )
        .await
        .unwrap();
        assert_eq!(status.page_count, 1_usize);

        let res = kb.retrieve("đơn giá bảo trì định kỳ", &[cat.id], true, 0.25_f64);
        assert!(res.grounded);
        assert_eq!(res.reason, "ok");
        assert!(res.chunks[0].text.contains("500.000đ/tháng"));
        assert!(res.chunks[0].text.contains("Nguồn: http://127.0.0.1:"));
    }

    // 3) Empty JS SPA -> 0 docs, error_count >= 1, message contains "trang cần JavaScript, chưa đọc được"
    {
        let server = LocalMockServer::spawn(Router::new().route(
            "/",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    r##"<html><body><div id="root"></div><script src="/a.js"></script><script src="/b.js"></script><script src="/c.js"></script></body></html>"##,
                )
            }),
        ))
        .await;

        let root = Fixture::new();
        let (kb, cat) = setup_local_online_kb(
            &root.0,
            "SPA Site",
            true,
            &format!("http://{}/", server.addr),
        );
        let status = sync_online_category(
            Arc::clone(&kb),
            &cat.id,
            0_u16,
            OnlineSyncOptions::for_local_test(),
        )
        .await
        .unwrap();

        assert_eq!(status.page_count, 0_usize);
        assert!(status.error_count >= 1_usize);
        assert!(
            status
                .recent_errors
                .iter()
                .any(|e| e.message.contains("trang cần JavaScript, chưa đọc được"))
        );
    }

    // 4) Direct CSV without .csv extension -> GFM table & retrievable
    {
        let server = LocalMockServer::spawn(Router::new().route(
            "/bang-cuoc",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/csv; charset=utf-8")],
                    "Tuyến vận chuyển,Đơn giá cước\nNội thành,25.000đ\nLiên tỉnh,45.000đ\n",
                )
            }),
        ))
        .await;

        let root = Fixture::new();
        let (kb, cat) = setup_local_online_kb(
            &root.0,
            "Bảng cước CSV",
            true,
            &format!("http://{}/bang-cuoc", server.addr),
        );
        let status = sync_online_category(
            Arc::clone(&kb),
            &cat.id,
            0_u16,
            OnlineSyncOptions::for_local_test(),
        )
        .await
        .unwrap();
        assert_eq!(status.discovery_mode, "direct");
        assert_eq!(status.page_count, 1_usize);

        let res = kb.retrieve("đơn giá cước nội thành", &[cat.id], true, 0.25_f64);
        assert!(res.grounded);
        assert!(res.chunks[0].text.contains("25.000đ"));
        assert!(res.chunks[0].text.contains("Nguồn: http://127.0.0.1:"));
    }

    // 5) Direct JSON, Markdown, PDF (both conversion helper and sync), and rewrite_public_doc_url
    {
        let dummy_url = Url::parse("https://docs.example.com/item").unwrap();

        let (json_out, json_links) = convert_by_content_type(
            Some("application/json; charset=utf-8"),
            br##"{"service":"BaoTri","price":"300000"}"##,
            &dummy_url,
        );
        assert!(json_links.is_empty());
        match json_out {
            ConvertOutcome::Markdown(md) => {
                assert!(md.contains("- **service**: BaoTri"));
                assert!(md.contains("- **price**: 300000"));
            }
            other => panic!("Expected Markdown for JSON, got {other:?}"),
        }

        let (md_out, _) = convert_by_content_type(
            Some("text/markdown; charset=utf-8"),
            b"# Quy trinh\n\nBuoc 1: Kiem tra thiet bi.\n",
            &dummy_url,
        );
        match md_out {
            ConvertOutcome::Markdown(md) => assert!(md.contains("# Quy trinh")),
            other => panic!("Expected Markdown for text/markdown, got {other:?}"),
        }

        let (pdf_out, _) =
            convert_by_content_type(Some("application/pdf"), b"%PDF-1.4\n...", &dummy_url);
        assert_eq!(pdf_out, ConvertOutcome::UnsupportedPdf);

        let server = LocalMockServer::spawn(Router::new().route(
            "/doc.pdf",
            get(|| async { ([(header::CONTENT_TYPE, "application/pdf")], b"%PDF-1.4\n".as_slice()) }),
        ))
        .await;
        let root = Fixture::new();
        let (kb, cat) = setup_local_online_kb(
            &root.0,
            "PDF Test",
            true,
            &format!("http://{}/doc.pdf", server.addr),
        );
        let pdf_status = sync_online_category(
            Arc::clone(&kb),
            &cat.id,
            0_u16,
            OnlineSyncOptions::for_local_test(),
        )
        .await
        .unwrap();
        assert_eq!(pdf_status.page_count, 0_usize);
        assert!(pdf_status.error_count >= 1_usize);
        assert!(
            pdf_status
                .recent_errors
                .iter()
                .any(|e| e.message.contains("chưa hỗ trợ PDF"))
        );

        let gdoc = Url::parse("https://docs.google.com/document/d/1AbCdEfGhIjKlMnOp/edit").unwrap();
        assert_eq!(
            rewrite_public_doc_url(&gdoc).unwrap().as_str(),
            "https://docs.google.com/document/d/1AbCdEfGhIjKlMnOp/export?format=txt"
        );

        let gsheet_frag =
            Url::parse("https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/edit#gid=12345")
                .unwrap();
        assert_eq!(
            rewrite_public_doc_url(&gsheet_frag).unwrap().as_str(),
            "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/export?format=csv&gid=12345"
        );

        let gsheet_query = Url::parse(
            "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/view?usp=sharing&gid=678",
        )
        .unwrap();
        assert_eq!(
            rewrite_public_doc_url(&gsheet_query).unwrap().as_str(),
            "https://docs.google.com/spreadsheets/d/1AbCdEfGhIjKlMnOp/export?format=csv&gid=678"
        );
    }
}

#[derive(Clone)]
struct Sync304State {
    addr_str: String,
    phase_two: Arc<AtomicBool>,
    a_requests: Arc<AtomicUsize>,
    saw_if_none_match: Arc<AtomicBool>,
}

async fn handle_304_sitemap(State(st): State<Sync304State>) -> Response {
    let body = if st.phase_two.load(Ordering::SeqCst) {
        format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{}/a</loc></url>
</urlset>"##,
            st.addr_str
        )
    } else {
        format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{}/a</loc></url>
  <url><loc>http://{}/b</loc></url>
</urlset>"##,
            st.addr_str, st.addr_str
        )
    };
    ([(header::CONTENT_TYPE, "application/xml")], body).into_response()
}

async fn handle_304_a(State(st): State<Sync304State>, headers: HeaderMap) -> Response {
    st.a_requests.fetch_add(1_usize, Ordering::SeqCst);
    let inm = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    if st.phase_two.load(Ordering::SeqCst) && inm == Some("\"v1\"") {
        st.saw_if_none_match.store(true, Ordering::SeqCst);
        return StatusCode::NOT_MODIFIED.into_response();
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::ETAG, "\"v1\""),
        ],
        "<html><body><h1>Tài liệu Alpha</h1><p>Nội dung tài liệu alpha phiên bản một đầy đủ.</p></body></html>",
    )
        .into_response()
}

async fn handle_304_b() -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        "<html><body><h1>Tài liệu Beta</h1><p>Nội dung tài liệu beta riêng biệt hoàn toàn.</p></body></html>",
    )
        .into_response()
}

#[tokio::test]
async fn conditional_304_no_rewrite_and_removed_from_sitemap_deletes_doc() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let state = Sync304State {
        addr_str: addr.to_string(),
        phase_two: Arc::new(AtomicBool::new(false)),
        a_requests: Arc::new(AtomicUsize::new(0_usize)),
        saw_if_none_match: Arc::new(AtomicBool::new(false)),
    };

    let router = Router::new()
        .route("/sitemap.xml", get(handle_304_sitemap))
        .route("/a", get(handle_304_a))
        .route("/b", get(handle_304_b))
        .with_state(state.clone());

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "Sync 304", true, &format!("http://{addr}/"));

    // Sync 1: fetches /a (with ETag "v1") and /b
    let st1 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    assert_eq!(st1.page_count, 2_usize);
    assert_eq!(st1.unchanged_count, 0_usize);

    let docs1 = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs1.len(), 2_usize);
    let doc_a = docs1
        .iter()
        .find(|d| d.source_url.ends_with("/a"))
        .unwrap()
        .clone();
    let doc_b = docs1
        .iter()
        .find(|d| d.source_url.ends_with("/b"))
        .unwrap()
        .clone();

    let doc_a_path = kb.kb_dir().join(&cat.id).join(format!("{}.txt", doc_a.id));
    let doc_b_path = kb.kb_dir().join(&cat.id).join(format!("{}.txt", doc_b.id));
    assert!(doc_a_path.is_file());
    assert!(doc_b_path.is_file());

    let snap1 = kb.online_state_snapshot(&cat.id);
    let cache_a_updated_at_1 = snap1.pages.get(&doc_a.source_url).unwrap().updated_at;
    #[cfg(unix)]
    let doc_a_ino_1 = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&doc_a_path).unwrap().ino()
    };

    // Sync 2: /b removed from sitemap, /a returns 304 Not Modified on If-None-Match: "v1"
    state.phase_two.store(true, Ordering::SeqCst);
    let st2 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();

    assert!(state.saw_if_none_match.load(Ordering::SeqCst));
    assert_eq!(state.a_requests.load(Ordering::SeqCst), 2_usize);
    assert_eq!(st2.unchanged_count, 1_usize);
    assert_eq!(st2.removed_count, 1_usize);
    assert_eq!(st2.page_count, 1_usize);

    let docs2 = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs2.len(), 1_usize);
    assert_eq!(docs2[0].id, doc_a.id);
    assert_eq!(docs2[0].uploaded_at, doc_a.uploaded_at);

    let snap2 = kb.online_state_snapshot(&cat.id);
    assert_eq!(
        snap2.pages.get(&doc_a.source_url).unwrap().updated_at,
        cache_a_updated_at_1
    );
    assert!(doc_a_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&doc_a_path).unwrap().ino(), doc_a_ino_1);
    }
    assert!(!doc_b_path.exists());

    let res_b = kb.retrieve("tài liệu beta riêng biệt", &[cat.id.clone()], true, 0.25_f64);
    assert!(!res_b.grounded);

    let res_a = kb.retrieve("tài liệu alpha phiên bản một", &[cat.id], true, 0.25_f64);
    assert!(res_a.grounded);
    assert!(res_a.chunks[0].text.contains("Tài liệu Alpha"));
}

#[tokio::test]
async fn ssrf_blocks_internal_and_private_urls_and_scheduler_check() {
    let blocked_urls = [
        "http://127.0.0.1/a",
        "http://169.254.169.254/latest",
        "http://10.0.0.1/x",
        "http://172.16.0.1/x",
        "http://192.168.1.1/x",
        "http://[::1]/x",
        "http://[fe80::1]/x",
        "http://localhost/x",
    ];

    for raw in blocked_urls {
        assert_eq!(
            net_guard::validate_online_url(raw, 8080_u16, false).unwrap_err(),
            "ai_dich_bi_chan",
            "validate_online_url should block {raw}"
        );

        let root = Fixture::new();
        let (kb, cat) = setup_local_online_kb(&root.0, "SSRF Check", false, raw);
        let err = sync_online_category(
            Arc::clone(&kb),
            &cat.id,
            8080_u16,
            OnlineSyncOptions::production(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, "ai_dich_bi_chan", "sync should block {raw}");
    }

    // Scheduler check: configured "04:30" at 04:25 vs 04:35 local time (UTC+7 = 420 min)
    let root = Fixture::new();
    let kb = KbStore::new(&root.0);
    let cat = kb
        .create_category_with_source(
            "Scheduled Online",
            true,
            "",
            None,
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://docs.example.com/guide".to_owned(),
                    online_auth_type: "none".to_owned(),
                    online_refresh_time: "04:30".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            8080_u16,
        )
        .unwrap();

    // 2026-12-15 04:25:00 UTC+7 = 1797283500
    // 2026-12-15 04:35:00 UTC+7 = 1797284100
    let ts_0425: u64 = 1_797_283_500_u64;
    let ts_0435: u64 = 1_797_284_100_u64;

    let mut status = OnlineSyncStatus::default();
    assert_eq!(
        should_run_scheduled_sync(&cat, &status, ts_0425, 420_i32),
        None
    );
    assert_eq!(
        should_run_scheduled_sync(&cat, &status, ts_0435, 420_i32),
        Some("2026-12-15".to_owned())
    );

    status.last_scheduled_date = "2026-12-15".to_owned();
    assert_eq!(
        should_run_scheduled_sync(&cat, &status, ts_0435, 420_i32),
        None
    );
}

#[tokio::test]
async fn convert_mau2_wordpress_filters_related_and_retrieves_table_price_with_title() {
    let base = Url::parse("https://everonvn.net/bo-everon-estmc-27011/").unwrap();
    let out = convert_html_to_markdown(MAU2_HTML, &base);

    assert!(!out.is_spa);
    assert_eq!(out.title, "Bộ Everon ESTMC-27011");
    assert!(out.markdown.contains("Bộ Everon ESTMC-27011"));
    assert!(out.markdown.contains("- Mã: ESTMC-27011"));
    assert!(!out.markdown.contains("- Giá:"));
    assert!(!out.markdown.to_lowercase().contains("không có giá"));
    assert!(out.markdown.contains("1m6x2m"));
    assert!(out.markdown.contains("2,079,000"));
    assert!(!out.markdown.contains("279,000₫"));
    assert!(!out.markdown.contains("18,169,000₫"));
    assert!(!out.markdown.contains("SẢN PHẨM LIÊN QUAN"));

    let server = LocalMockServer::spawn(Router::new().route(
        "/bo-everon-estmc-27011/",
        get(|| async { ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], MAU2_HTML) }),
    ))
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/bo-everon-estmc-27011/", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Mẫu WordPress", true, &url);

    let status = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    assert_eq!(status.page_count, 1_usize);

    let docs = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs[0].title, "Bộ Everon ESTMC-27011");

    let res = kb.retrieve("giá bộ everon estmc-27011 1m6x2m", &[cat.id], true, 0.25_f64);
    assert!(res.grounded);
    assert_eq!(res.reason, "ok");
    assert!(!res.chunks.is_empty());
    assert!(res.chunks.iter().any(|c| {
        c.text
            .starts_with("# Bộ Everon ESTMC-27011\nNguồn: http://127.0.0.1:")
            && c.text.contains("2,079,000")
            && c.text.contains("1m6x2m")
    }));
}

#[tokio::test]
async fn robots_sitemap_directive_to_sitemap_index_nested() {
    let fetched_blocked = Arc::new(AtomicBool::new(false));
    let fetched_blocked_c = Arc::clone(&fetched_blocked);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let robots_body = format!(
        "User-agent: *\nDisallow: /blocked/\nSitemap: http://{addr}/sitemap_index.xml\n"
    );
    let sitemap_index_body = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <sitemap><loc>http://{addr}/product-sitemap.xml</loc></sitemap>
  <sitemap><loc>http://{addr}/post-sitemap.xml</loc></sitemap>
</sitemapindex>"##
    );
    let product_sitemap_body = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/san-pham-a</loc></url>
  <url><loc>http://{addr}/san-pham-b</loc></url>
  <url><loc>http://{addr}/blocked/secret</loc></url>
</urlset>"##
    );
    let post_sitemap_body = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/bai-viet-a</loc></url>
  <url><loc>http://{addr}/blocked/secret</loc></url>
</urlset>"##
    );

    let router = Router::new()
        .route(
            "/robots.txt",
            get(move || {
                let robots_body = robots_body.clone();
                async move { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], robots_body) }
            }),
        )
        .route(
            "/sitemap_index.xml",
            get(move || {
                let sitemap_index_body = sitemap_index_body.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        sitemap_index_body,
                    )
                }
            }),
        )
        .route(
            "/product-sitemap.xml",
            get(move || {
                let product_sitemap_body = product_sitemap_body.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        product_sitemap_body,
                    )
                }
            }),
        )
        .route(
            "/post-sitemap.xml",
            get(move || {
                let post_sitemap_body = post_sitemap_body.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        post_sitemap_body,
                    )
                }
            }),
        )
        .route(
            "/san-pham-a",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Sản phẩm A</h1><p>Thông tin chi tiết sản phẩm A trong sitemap.</p></body></html>",
                )
            }),
        )
        .route(
            "/san-pham-b",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Sản phẩm B</h1><p>Thông tin chi tiết sản phẩm B trong sitemap.</p></body></html>",
                )
            }),
        )
        .route(
            "/bai-viet-a",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Bài viết A</h1><p>Nội dung hướng dẫn sử dụng chi tiết.</p></body></html>",
                )
            }),
        )
        .route(
            "/blocked/secret",
            get(move || {
                let fetched_blocked_c = Arc::clone(&fetched_blocked_c);
                async move {
                    fetched_blocked_c.store(true, Ordering::SeqCst);
                    (
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html><body><h1>Blocked</h1><p>Nội dung bị chặn bởi robots.txt.</p></body></html>",
                    )
                }
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(
        &root.0,
        "Robots Sitemap Index Test",
        true,
        &format!("http://{addr}/"),
    );

    let status = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();

    assert_eq!(status.discovery_mode, "sitemap");
    assert_eq!(status.page_count, 3_usize);
    assert!(!fetched_blocked.load(Ordering::SeqCst));

    let docs = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs.len(), 3_usize);

    let mut urls: Vec<&str> = docs.iter().map(|d| d.source_url.as_str()).collect();
    urls.sort_unstable();
    let mut expected = vec![
        format!("http://{addr}/bai-viet-a"),
        format!("http://{addr}/san-pham-a"),
        format!("http://{addr}/san-pham-b"),
    ];
    expected.sort_unstable();
    assert_eq!(
        urls,
        expected.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert!(!urls.iter().any(|u| u.contains("/blocked/secret")));
}

#[tokio::test]
async fn retry_502_then_200_succeeds_and_clears_error() {
    let requests = Arc::new(AtomicUsize::new(0_usize));
    let requests_c = Arc::clone(&requests);

    let server = LocalMockServer::spawn(Router::new().route(
        "/flaky",
        get(move || {
            let requests_c = Arc::clone(&requests_c);
            async move {
                let n = requests_c.fetch_add(1_usize, Ordering::SeqCst);
                if n == 0_usize {
                    (StatusCode::BAD_GATEWAY, "temporary upstream error").into_response()
                } else {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html><body><h1>Trang Flaky</h1><p>Thông tin sản phẩm dự phòng đã khôi phục thành công sau lỗi tạm thời.</p></body></html>",
                    )
                        .into_response()
                }
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/flaky", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Retry Flaky", true, &url);

    let status = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();

    assert_eq!(requests.load(Ordering::SeqCst), 2_usize);
    assert_eq!(status.error_count, 0_usize);
    assert!(status.recent_errors.is_empty());
    assert_eq!(status.page_count, 1_usize);

    let res = kb.retrieve(
        "sản phẩm dự phòng khôi phục thành công",
        &[cat.id],
        true,
        0.25_f64,
    );
    assert!(res.grounded);
    assert!(
        res.chunks
            .iter()
            .any(|c| c.text.contains("khôi phục thành công"))
    );
}

#[tokio::test]
async fn retry_502_always_keeps_old_doc_and_records_attempts() {
    let fail_mode = Arc::new(AtomicBool::new(false));
    let fail_mode_c = Arc::clone(&fail_mode);
    let requests = Arc::new(AtomicUsize::new(0_usize));
    let requests_c = Arc::clone(&requests);

    let server = LocalMockServer::spawn(Router::new().route(
        "/steady",
        get(move || {
            let fail_mode_c = Arc::clone(&fail_mode_c);
            let requests_c = Arc::clone(&requests_c);
            async move {
                requests_c.fetch_add(1_usize, Ordering::SeqCst);
                if fail_mode_c.load(Ordering::SeqCst) {
                    (StatusCode::BAD_GATEWAY, "upstream unavailable").into_response()
                } else {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html><body><h1>Tài liệu ổn định</h1><p>Dữ liệu hướng dẫn bảo hành thiết bị phiên bản cũ cần được giữ lại.</p></body></html>",
                    )
                        .into_response()
                }
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/steady", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Keep Old On 502", true, &url);

    let st1 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    assert_eq!(st1.page_count, 1_usize);
    assert_eq!(st1.error_count, 0_usize);

    requests.store(0_usize, Ordering::SeqCst);
    fail_mode.store(true, Ordering::SeqCst);

    let st2 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();

    assert_eq!(requests.load(Ordering::SeqCst), 3_usize);
    assert_eq!(st2.error_count, 1_usize);
    assert_eq!(st2.recent_errors.len(), 1_usize);
    assert_eq!(st2.recent_errors[0].code, "http_loi");
    assert_eq!(st2.recent_errors[0].message, "HTTP 502");
    assert_eq!(st2.recent_errors[0].attempts, 3_u32);
    assert!(st2.recent_errors[0].kept_old_at > 0_u64);
    assert_eq!(st2.page_count, 1_usize);

    let res = kb.retrieve(
        "hướng dẫn bảo hành thiết bị phiên bản cũ",
        &[cat.id],
        true,
        0.25_f64,
    );
    assert!(res.grounded);
    assert!(
        res.chunks
            .iter()
            .any(|c| c.text.contains("bảo hành thiết bị phiên bản cũ"))
    );
}

#[tokio::test]
async fn no_retry_on_404_and_other_4xx() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let count_404 = Arc::new(AtomicUsize::new(0_usize));
    let count_403 = Arc::new(AtomicUsize::new(0_usize));
    let count_400 = Arc::new(AtomicUsize::new(0_usize));
    let c404 = Arc::clone(&count_404);
    let c403 = Arc::clone(&count_403);
    let c400 = Arc::clone(&count_400);

    let sitemap_body = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/gone-404</loc></url>
  <url><loc>http://{addr}/forbid-403</loc></url>
  <url><loc>http://{addr}/bad-400</loc></url>
</urlset>"##
    );

    let router = Router::new()
        .route(
            "/sitemap.xml",
            get(move || {
                let sitemap_body = sitemap_body.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        sitemap_body,
                    )
                }
            }),
        )
        .route(
            "/gone-404",
            get(move || {
                let c404 = Arc::clone(&c404);
                async move {
                    c404.fetch_add(1_usize, Ordering::SeqCst);
                    StatusCode::NOT_FOUND
                }
            }),
        )
        .route(
            "/forbid-403",
            get(move || {
                let c403 = Arc::clone(&c403);
                async move {
                    c403.fetch_add(1_usize, Ordering::SeqCst);
                    StatusCode::FORBIDDEN
                }
            }),
        )
        .route(
            "/bad-400",
            get(move || {
                let c400 = Arc::clone(&c400);
                async move {
                    c400.fetch_add(1_usize, Ordering::SeqCst);
                    StatusCode::BAD_REQUEST
                }
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "No Retry 4xx", true, &format!("http://{addr}/"));

    let status = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();

    assert_eq!(count_404.load(Ordering::SeqCst), 1_usize);
    assert_eq!(count_403.load(Ordering::SeqCst), 1_usize);
    assert_eq!(count_400.load(Ordering::SeqCst), 1_usize);
    assert_eq!(status.error_count, 3_usize);
    assert_eq!(status.recent_errors.len(), 3_usize);
    assert!(status.recent_errors.iter().all(|e| e.attempts == 1_u32));
}

#[tokio::test]
async fn retry_429_respects_and_caps_retry_after() {
    // Subcase A: 429 with Retry-After: 1 then 200
    {
        let requests = Arc::new(AtomicUsize::new(0_usize));
        let requests_c = Arc::clone(&requests);

        let server = LocalMockServer::spawn(Router::new().route(
            "/limited-a",
            get(move || {
                let requests_c = Arc::clone(&requests_c);
                async move {
                    let n = requests_c.fetch_add(1_usize, Ordering::SeqCst);
                    if n == 0_usize {
                        (
                            StatusCode::TOO_MANY_REQUESTS,
                            [(header::RETRY_AFTER, "1")],
                            "slow down",
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            "<html><body><h1>Subcase A</h1><p>Nội dung phản hồi hợp lệ sau khi chờ retry after một giây.</p></body></html>",
                        )
                            .into_response()
                    }
                }
            }),
        ))
        .await;

        let root = Fixture::new();
        let url = format!("http://{}/limited-a", server.addr);
        let (kb, cat) = setup_local_online_kb(&root.0, "Retry 429 A", true, &url);

        let opts = OnlineSyncOptions {
            retry_delay_ms: 0_u64,
            retry_max_delay_ms: 2_000_u64,
            retry_max_total_ms: 10_000_u64,
            ..OnlineSyncOptions::for_local_test()
        };
        let started = Instant::now();
        let status = sync_online_category(Arc::clone(&kb), &cat.id, 0_u16, opts)
            .await
            .unwrap();
        let elapsed = started.elapsed();

        assert_eq!(requests.load(Ordering::SeqCst), 2_usize);
        assert_eq!(status.error_count, 0_usize);
        assert!(elapsed >= Duration::from_millis(850_u64));
    }

    // Subcase B: 429 with Retry-After: 9999 capped to 200ms then 200
    {
        let requests = Arc::new(AtomicUsize::new(0_usize));
        let requests_c = Arc::clone(&requests);

        let server = LocalMockServer::spawn(Router::new().route(
            "/limited-b",
            get(move || {
                let requests_c = Arc::clone(&requests_c);
                async move {
                    let n = requests_c.fetch_add(1_usize, Ordering::SeqCst);
                    if n == 0_usize {
                        (
                            StatusCode::TOO_MANY_REQUESTS,
                            [(header::RETRY_AFTER, "9999")],
                            "slow down hard",
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            "<html><body><h1>Subcase B</h1><p>Nội dung phản hồi hợp lệ sau khi giới hạn thời gian chờ.</p></body></html>",
                        )
                            .into_response()
                    }
                }
            }),
        ))
        .await;

        let root = Fixture::new();
        let url = format!("http://{}/limited-b", server.addr);
        let (kb, cat) = setup_local_online_kb(&root.0, "Retry 429 B", true, &url);

        let opts = OnlineSyncOptions {
            retry_delay_ms: 0_u64,
            retry_max_delay_ms: 200_u64,
            retry_max_total_ms: 5_000_u64,
            ..OnlineSyncOptions::for_local_test()
        };
        let started = Instant::now();
        let status = sync_online_category(Arc::clone(&kb), &cat.id, 0_u16, opts)
            .await
            .unwrap();
        let elapsed = started.elapsed();

        assert_eq!(requests.load(Ordering::SeqCst), 2_usize);
        assert_eq!(status.error_count, 0_usize);
        assert!(elapsed >= Duration::from_millis(150_u64));
        assert!(elapsed < Duration::from_millis(1_500_u64));
    }
}

#[tokio::test]
async fn retry_budget_exhausted_stops_retrying_and_records_error() {
    let requests = Arc::new(AtomicUsize::new(0_usize));
    let requests_c = Arc::clone(&requests);

    let server = LocalMockServer::spawn(Router::new().route(
        "/budget",
        get(move || {
            let requests_c = Arc::clone(&requests_c);
            async move {
                requests_c.fetch_add(1_usize, Ordering::SeqCst);
                (StatusCode::BAD_GATEWAY, "always down")
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/budget", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Budget Exhausted", true, &url);

    let opts = OnlineSyncOptions {
        retry_delay_ms: 500_u64,
        retry_max_delay_ms: 500_u64,
        retry_max_total_ms: 100_u64,
        ..OnlineSyncOptions::for_local_test()
    };
    let status = sync_online_category(Arc::clone(&kb), &cat.id, 0_u16, opts)
        .await
        .unwrap();

    assert_eq!(requests.load(Ordering::SeqCst), 1_usize);
    assert_eq!(status.error_count, 1_usize);
    assert_eq!(status.recent_errors.len(), 1_usize);
    assert_eq!(status.recent_errors[0].attempts, 1_u32);
}

#[test]
fn online_sync_error_json_compat_and_helpers() {
    let legacy_json = r##"{"url":"https://example.com/p","message":"HTTP 502","code":"http_loi","at":1700000000}"##;
    let parsed: OnlineSyncError = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(parsed.attempts, 0_u32);
    assert_eq!(parsed.kept_old_at, 0_u64);

    let roundtrip = serde_json::to_string(&parsed).unwrap();
    assert!(!roundtrip.contains("attempts"));
    assert!(!roundtrip.contains("kept_old_at"));

    let with_retry = OnlineSyncError {
        url: "https://example.com/p".to_owned(),
        message: "HTTP 502".to_owned(),
        code: "http_loi".to_owned(),
        at: 1_700_000_000_u64,
        attempts: 3_u32,
        kept_old_at: 1_699_990_000_u64,
    };
    let serialized = serde_json::to_string(&with_retry).unwrap();
    assert!(serialized.contains("\"attempts\":3"));
    assert!(serialized.contains("\"kept_old_at\":1699990000"));

    for code in [408_u16, 429_u16, 500_u16, 502_u16, 503_u16, 504_u16] {
        assert!(is_retryable_http_status(code), "expected {code} retryable");
    }
    for code in [
        200_u16, 304_u16, 400_u16, 401_u16, 403_u16, 404_u16, 405_u16, 410_u16, 422_u16,
    ] {
        assert!(
            !is_retryable_http_status(code),
            "expected {code} non-retryable"
        );
    }

    assert_eq!(parse_retry_after_value("5", 1_000_u64), Some(5_u64));
    assert_eq!(parse_retry_after_value(" 120 ", 1_000_u64), Some(120_u64));
    assert_eq!(parse_retry_after_value("-1", 1_000_u64), None);
    assert_eq!(parse_retry_after_value("abc", 1_000_u64), None);
    assert_eq!(
        parse_retry_after_value("Wed, 21 Oct 2015 07:28:00 GMT", 1_445_412_400_u64),
        Some(80_u64)
    );

    assert_eq!(
        compute_round_retry_wait_ms(std::iter::empty(), 30_000_u64, 120_000_u64),
        0_u64
    );
    assert_eq!(
        compute_round_retry_wait_ms([None, None], 30_000_u64, 120_000_u64),
        30_000_u64
    );
    assert_eq!(
        compute_round_retry_wait_ms([Some(45_u64)], 30_000_u64, 120_000_u64),
        45_000_u64
    );
    assert_eq!(
        compute_round_retry_wait_ms([Some(9_999_u64)], 30_000_u64, 120_000_u64),
        120_000_u64
    );
    assert_eq!(
        compute_round_retry_wait_ms([None, Some(60_u64), Some(5_u64)], 30_000_u64, 120_000_u64),
        60_000_u64
    );
}

#[tokio::test]
async fn retry_root_502_then_200_without_sitemap_discovers_and_keeps_child_links() {
    let root_reqs = Arc::new(AtomicUsize::new(0_usize));
    let child_reqs = Arc::new(AtomicUsize::new(0_usize));
    let fail_once = Arc::new(AtomicBool::new(false));

    let root_reqs_c = Arc::clone(&root_reqs);
    let child_reqs_c = Arc::clone(&child_reqs);
    let fail_once_c = Arc::clone(&fail_once);

    let server = LocalMockServer::spawn(
        Router::new()
            .route(
                "/",
                get(move || {
                    let root_reqs_c = Arc::clone(&root_reqs_c);
                    let fail_once_c = Arc::clone(&fail_once_c);
                    async move {
                        root_reqs_c.fetch_add(1_usize, Ordering::SeqCst);
                        if fail_once_c.swap(false, Ordering::SeqCst) {
                            (StatusCode::BAD_GATEWAY, "temporary root error").into_response()
                        } else {
                            (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                                r##"<html><body><h1>Trang chủ</h1><p>Giới thiệu danh mục sản phẩm chính hãng và tài liệu hướng dẫn.</p><a href="/child">Trang con</a></body></html>"##,
                            )
                                .into_response()
                        }
                    }
                }),
            )
            .route(
                "/child",
                get(move || {
                    let child_reqs_c = Arc::clone(&child_reqs_c);
                    async move {
                        child_reqs_c.fetch_add(1_usize, Ordering::SeqCst);
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            "<html><body><h1>Trang con</h1><p>Nội dung hướng dẫn chi tiết cho trang con bằng tiếng Việt đầy đủ thông tin.</p></body></html>",
                        )
                            .into_response()
                    }
                }),
            ),
    )
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Retry Root Links", true, &url);

    let st1 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    assert_eq!(st1.discovery_mode, "single_and_links");
    assert_eq!(st1.page_count, 2_usize);
    assert_eq!(st1.error_count, 0_usize);

    root_reqs.store(0_usize, Ordering::SeqCst);
    child_reqs.store(0_usize, Ordering::SeqCst);
    fail_once.store(true, Ordering::SeqCst);

    let st2 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    assert_eq!(st2.discovery_mode, "single_and_links");
    assert_eq!(st2.error_count, 0_usize);
    assert_eq!(st2.page_count, 2_usize);
    assert_eq!(st2.removed_count, 0_usize);
    assert_eq!(root_reqs.load(Ordering::SeqCst), 2_usize);
    assert_eq!(child_reqs.load(Ordering::SeqCst), 1_usize);

    let docs = kb.list_docs(&cat.id).unwrap();
    assert!(docs.iter().any(|d| d.source_url.ends_with("/child")));
}

#[tokio::test]
async fn retry_502_reserves_old_doc_bytes_near_storage_limit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let include_b = Arc::new(AtomicBool::new(false));
    let fail_a = Arc::new(AtomicBool::new(false));

    let include_b_c = Arc::clone(&include_b);
    let fail_a_c = Arc::clone(&fail_a);

    let body_a = format!(
        "<html><body><h1>Trang A</h1><p>{}</p></body></html>",
        "Thông tin kỹ thuật chi tiết thiết bị mạng doanh nghiệp. ".repeat(35_usize)
    );
    let body_b = format!(
        "<html><body><h1>Trang B</h1><p>{}</p></body></html>",
        "Nội dung hướng dẫn cấu hình hệ thống mới bổ sung. ".repeat(20_usize)
    );

    let router = Router::new()
        .route(
            "/sitemap.xml",
            get(move || {
                let include_b_c = Arc::clone(&include_b_c);
                async move {
                    let b_entry = if include_b_c.load(Ordering::SeqCst) {
                        format!("<url><loc>http://{addr}/b</loc></url>")
                    } else {
                        String::new()
                    };
                    let xml = format!(
                        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/a</loc></url>
  {b_entry}
</urlset>"##
                    );
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        xml,
                    )
                }
            }),
        )
        .route(
            "/a",
            get(move || {
                let fail_a_c = Arc::clone(&fail_a_c);
                let body_a = body_a.clone();
                async move {
                    if fail_a_c.load(Ordering::SeqCst) {
                        (StatusCode::BAD_GATEWAY, "upstream 502").into_response()
                    } else {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            body_a,
                        )
                            .into_response()
                    }
                }
            }),
        )
        .route(
            "/b",
            get(move || {
                let body_b = body_b.clone();
                async move {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        body_b,
                    )
                }
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "Near Limit", true, &format!("http://{addr}/"));

    let _st1 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    let docs1 = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs1.len(), 1_usize);
    let doc_a_id = docs1[0].id.clone();
    let doc_a_bytes = docs1[0].size_bytes;
    assert!(doc_a_bytes > 1_000_usize);

    let filler_cat = kb
        .create_category_with_source(
            "Filler Online KB",
            true,
            "filler",
            Some("online-filler"),
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://placeholder.example/".to_owned(),
                    online_auth_type: "none".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            0_u16,
        )
        .unwrap();

    kb.commit_online_sync(
        &filler_cat.id,
        vec![DocMeta {
            id: "doc_filler".to_owned(),
            category_id: filler_cat.id.clone(),
            filename: "filler.txt".to_owned(),
            size_bytes: MAX_ONLINE_TOTAL_BYTES - doc_a_bytes - 50_usize,
            chunk_count: 1_usize,
            uploaded_at: 1_u64,
            source_url: "https://placeholder.example/".to_owned(),
            title: "Filler".to_owned(),
        }],
        HashMap::new(),
        Vec::new(),
        OnlineCategoryState::default(),
    )
    .unwrap();

    fail_a.store(true, Ordering::SeqCst);
    include_b.store(true, Ordering::SeqCst);

    let st2 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    let docs2 = kb.list_docs(&cat.id).unwrap();

    assert_eq!(st2.removed_count, 0_usize);
    assert_eq!(docs2.len(), 1_usize);
    assert_eq!(docs2[0].id, doc_a_id);
    assert!(
        st2.recent_errors
            .iter()
            .any(|e| e.code == "http_loi" && e.kept_old_at > 0_u64)
    );
    assert!(st2.recent_errors.iter().any(|e| e.code == "kho_du_lieu_day"));
}

#[tokio::test]
async fn retry_fetch_is_bounded_by_remaining_retry_budget() {
    let requests = Arc::new(AtomicUsize::new(0_usize));
    let requests_c = Arc::clone(&requests);

    let server = LocalMockServer::spawn(Router::new().route(
        "/slow-retry",
        get(move || {
            let requests_c = Arc::clone(&requests_c);
            async move {
                let n = requests_c.fetch_add(1_usize, Ordering::SeqCst);
                if n == 0_usize {
                    (StatusCode::BAD_GATEWAY, "temporary error").into_response()
                } else {
                    tokio::time::sleep(Duration::from_secs(3_u64)).await;
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<html><body><h1>Slow Retry</h1><p>Phản hồi chậm sau khi đã hết ngân sách thời gian thử lại.</p></body></html>",
                    )
                        .into_response()
                }
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/slow-retry", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Bounded Retry", true, &url);

    let opts = OnlineSyncOptions {
        page_timeout_s: 10_u64,
        retry_max_rounds: 2_usize,
        retry_delay_ms: 50_u64,
        retry_max_delay_ms: 50_u64,
        retry_max_total_ms: 300_u64,
        ..OnlineSyncOptions::for_local_test()
    };

    let started = Instant::now();
    let status = sync_online_category(Arc::clone(&kb), &cat.id, 0_u16, opts)
        .await
        .unwrap();
    let elapsed = started.elapsed();

    assert!(elapsed < Duration::from_millis(1_500_u64));
    assert_eq!(status.error_count, 1_usize);
    assert_eq!(status.page_count, 0_usize);
    assert_eq!(status.recent_errors.len(), 1_usize);
    assert_eq!(status.recent_errors[0].code, "ai_het_gio");
}

#[tokio::test]
async fn retry_pending_items_not_counted_in_progress_error_count() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let flaky_reqs = Arc::new(AtomicUsize::new(0_usize));
    let flaky_reqs_c = Arc::clone(&flaky_reqs);

    let sitemap_body = format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/ok</loc></url>
  <url><loc>http://{addr}/flaky</loc></url>
</urlset>"##
    );

    let router = Router::new()
        .route(
            "/sitemap.xml",
            get(move || {
                let sitemap_body = sitemap_body.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        sitemap_body,
                    )
                }
            }),
        )
        .route(
            "/ok",
            get(|| async {
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body><h1>Trang OK</h1><p>Tài liệu hợp lệ phản hồi ngay lập tức không có lỗi.</p></body></html>",
                )
            }),
        )
        .route(
            "/flaky",
            get(move || {
                let flaky_reqs_c = Arc::clone(&flaky_reqs_c);
                async move {
                    let n = flaky_reqs_c.fetch_add(1_usize, Ordering::SeqCst);
                    if n < 2_usize {
                        (StatusCode::BAD_GATEWAY, "flaky 502").into_response()
                    } else {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                            "<html><body><h1>Trang Flaky</h1><p>Tài liệu đã khôi phục thành công ở lần thử lại thứ hai.</p></body></html>",
                        )
                            .into_response()
                    }
                }
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "Pending Progress", true, &format!("http://{addr}/"));

    let opts = OnlineSyncOptions {
        retry_max_rounds: 2_usize,
        retry_delay_ms: 300_u64,
        retry_max_delay_ms: 300_u64,
        retry_max_total_ms: 5_000_u64,
        ..OnlineSyncOptions::for_local_test()
    };

    let kb_c = Arc::clone(&kb);
    let cat_id_c = cat.id.clone();
    let handle = tokio::spawn(async move { sync_online_category(kb_c, &cat_id_c, 0_u16, opts).await });

    let mut saw_waiting_snapshot = false;
    let mut saw_between_rounds_snapshot = false;
    let poll_start = Instant::now();
    while !handle.is_finished() {
        assert!(poll_start.elapsed() < Duration::from_secs(5_u64));
        let snap = kb.online_state_snapshot(&cat.id);
        if snap.status.syncing && snap.status.page_count == 1_usize {
            assert_eq!(snap.status.error_count, 0_usize);
            let req_count = flaky_reqs.load(Ordering::SeqCst);
            if req_count == 1_usize {
                saw_waiting_snapshot = true;
            } else if req_count == 2_usize {
                saw_between_rounds_snapshot = true;
            }
        }
        tokio::time::sleep(Duration::from_millis(10_u64)).await;
    }

    assert!(saw_waiting_snapshot);
    assert!(saw_between_rounds_snapshot);
    let status = handle.await.unwrap().unwrap();
    assert_eq!(status.error_count, 0_usize);
    assert_eq!(status.page_count, 2_usize);
}

#[tokio::test]
async fn retry_reserved_page_retries_after_storage_limit_and_recovers_on_304() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let include_b = Arc::new(AtomicBool::new(false));
    let phase_two = Arc::new(AtomicBool::new(false));
    let a_reqs = Arc::new(AtomicUsize::new(0_usize));
    let saw_inm = Arc::new(AtomicBool::new(false));

    let include_b_c = Arc::clone(&include_b);
    let phase_two_c = Arc::clone(&phase_two);
    let a_reqs_c = Arc::clone(&a_reqs);
    let saw_inm_c = Arc::clone(&saw_inm);

    let body_a = format!(
        "<html><body><h1>Trang A</h1><p>{}</p></body></html>",
        "Thông tin kỹ thuật chi tiết thiết bị mạng doanh nghiệp. ".repeat(35_usize)
    );
    let body_b = format!(
        "<html><body><h1>Trang B</h1><p>{}</p></body></html>",
        "Nội dung hướng dẫn cấu hình hệ thống mới bổ sung. ".repeat(20_usize)
    );

    let router = Router::new()
        .route(
            "/sitemap.xml",
            get(move || {
                let include_b_c = Arc::clone(&include_b_c);
                async move {
                    let b_entry = if include_b_c.load(Ordering::SeqCst) {
                        format!("<url><loc>http://{addr}/b</loc></url>")
                    } else {
                        String::new()
                    };
                    let xml = format!(
                        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/a</loc></url>
  {b_entry}
</urlset>"##
                    );
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        xml,
                    )
                }
            }),
        )
        .route(
            "/a",
            get(move |headers: HeaderMap| {
                let phase_two_c = Arc::clone(&phase_two_c);
                let a_reqs_c = Arc::clone(&a_reqs_c);
                let saw_inm_c = Arc::clone(&saw_inm_c);
                let body_a = body_a.clone();
                async move {
                    if phase_two_c.load(Ordering::SeqCst) {
                        let n = a_reqs_c.fetch_add(1_usize, Ordering::SeqCst);
                        if n == 0_usize {
                            (StatusCode::BAD_GATEWAY, "upstream 502").into_response()
                        } else if headers
                            .get(header::IF_NONE_MATCH)
                            .and_then(|v| v.to_str().ok())
                            == Some("\"v1-a\"")
                        {
                            saw_inm_c.store(true, Ordering::SeqCst);
                            StatusCode::NOT_MODIFIED.into_response()
                        } else {
                            (StatusCode::INTERNAL_SERVER_ERROR, "missing etag").into_response()
                        }
                    } else {
                        (
                            StatusCode::OK,
                            [
                                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                                (header::ETAG, "\"v1-a\""),
                            ],
                            body_a,
                        )
                            .into_response()
                    }
                }
            }),
        )
        .route(
            "/b",
            get(move || {
                let body_b = body_b.clone();
                async move {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        body_b,
                    )
                }
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "Near Limit 304", true, &format!("http://{addr}/"));

    let _st1 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    let docs1 = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs1.len(), 1_usize);
    let doc_a_id = docs1[0].id.clone();
    let doc_a_bytes = docs1[0].size_bytes;
    assert!(doc_a_bytes > 1_000_usize);

    let filler_cat = kb
        .create_category_with_source(
            "Filler Online KB",
            true,
            "filler",
            Some("online-filler"),
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://placeholder.example/".to_owned(),
                    online_auth_type: "none".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            0_u16,
        )
        .unwrap();

    kb.commit_online_sync(
        &filler_cat.id,
        vec![DocMeta {
            id: "doc_filler".to_owned(),
            category_id: filler_cat.id.clone(),
            filename: "filler.txt".to_owned(),
            size_bytes: MAX_ONLINE_TOTAL_BYTES - doc_a_bytes - 50_usize,
            chunk_count: 1_usize,
            uploaded_at: 1_u64,
            source_url: "https://placeholder.example/".to_owned(),
            title: "Filler".to_owned(),
        }],
        HashMap::new(),
        Vec::new(),
        OnlineCategoryState::default(),
    )
    .unwrap();

    include_b.store(true, Ordering::SeqCst);
    phase_two.store(true, Ordering::SeqCst);
    a_reqs.store(0_usize, Ordering::SeqCst);

    let st2 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    let docs2 = kb.list_docs(&cat.id).unwrap();

    assert_eq!(a_reqs.load(Ordering::SeqCst), 2_usize);
    assert!(saw_inm.load(Ordering::SeqCst));
    assert_eq!(st2.removed_count, 0_usize);
    assert_eq!(st2.unchanged_count, 1_usize);
    assert_eq!(st2.error_count, 1_usize);
    assert_eq!(docs2.len(), 1_usize);
    assert_eq!(docs2[0].id, doc_a_id);
    assert!(!st2.recent_errors.iter().any(|e| e.code == "http_loi"));
    assert!(st2.recent_errors.iter().any(|e| e.code == "kho_du_lieu_day"));
}

#[tokio::test]
async fn retry_root_502_502_200_still_retries_discovered_child_502_200() {
    let root_reqs = Arc::new(AtomicUsize::new(0_usize));
    let child_reqs = Arc::new(AtomicUsize::new(0_usize));

    let root_reqs_c = Arc::clone(&root_reqs);
    let child_reqs_c = Arc::clone(&child_reqs);

    let server = LocalMockServer::spawn(
        Router::new()
            .route(
                "/",
                get(move || {
                    let root_reqs_c = Arc::clone(&root_reqs_c);
                    async move {
                        let n = root_reqs_c.fetch_add(1_usize, Ordering::SeqCst);
                        if n < 2_usize {
                            (StatusCode::BAD_GATEWAY, "temporary root error").into_response()
                        } else {
                            (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                                r##"<html><body><h1>Trang chủ</h1><p>Giới thiệu danh mục sản phẩm chính hãng và tài liệu hướng dẫn.</p><a href="/child">Trang con</a></body></html>"##,
                            )
                                .into_response()
                        }
                    }
                }),
            )
            .route(
                "/child",
                get(move || {
                    let child_reqs_c = Arc::clone(&child_reqs_c);
                    async move {
                        let n = child_reqs_c.fetch_add(1_usize, Ordering::SeqCst);
                        if n == 0_usize {
                            (StatusCode::BAD_GATEWAY, "temporary child error").into_response()
                        } else {
                            (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                                "<html><body><h1>Trang con</h1><p>Nội dung hướng dẫn chi tiết cho trang con bằng tiếng Việt đầy đủ thông tin.</p></body></html>",
                            )
                                .into_response()
                        }
                    }
                }),
            ),
    )
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Retry Root And Child", true, &url);

    let opts = OnlineSyncOptions {
        retry_max_rounds: 2_usize,
        retry_delay_ms: 0_u64,
        retry_max_delay_ms: 50_u64,
        retry_max_total_ms: 5_000_u64,
        ..OnlineSyncOptions::for_local_test()
    };

    let status = sync_online_category(Arc::clone(&kb), &cat.id, 0_u16, opts)
        .await
        .unwrap();

    assert_eq!(status.discovery_mode, "single_and_links");
    assert_eq!(status.error_count, 0_usize);
    assert_eq!(status.page_count, 2_usize);
    assert_eq!(root_reqs.load(Ordering::SeqCst), 3_usize);
    assert_eq!(child_reqs.load(Ordering::SeqCst), 2_usize);

    let docs = kb.list_docs(&cat.id).unwrap();
    assert!(docs.iter().any(|d| d.source_url.ends_with("/child")));
}

#[tokio::test]
async fn retry_timeout_during_rate_limiter_wait_does_not_increment_attempts() {
    let requests = Arc::new(AtomicUsize::new(0_usize));
    let requests_c = Arc::clone(&requests);

    let server = LocalMockServer::spawn(Router::new().route(
        "/limited",
        get(move || {
            let requests_c = Arc::clone(&requests_c);
            async move {
                requests_c.fetch_add(1_usize, Ordering::SeqCst);
                (StatusCode::BAD_GATEWAY, "temporary error")
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let url = format!("http://{}/limited", server.addr);
    let (kb, cat) = setup_local_online_kb(&root.0, "Rate Limited Retry", true, &url);

    let opts = OnlineSyncOptions {
        min_interval_ms: 800_u64,
        page_timeout_s: 10_u64,
        retry_max_rounds: 2_usize,
        retry_delay_ms: 10_u64,
        retry_max_delay_ms: 10_u64,
        retry_max_total_ms: 150_u64,
        ..OnlineSyncOptions::for_local_test()
    };

    let started = Instant::now();
    let status = sync_online_category(Arc::clone(&kb), &cat.id, 0_u16, opts)
        .await
        .unwrap();
    let elapsed = started.elapsed();

    let server_hits = requests.load(Ordering::SeqCst);
    assert_eq!(server_hits, 1_usize);
    assert_eq!(status.error_count, 1_usize);
    assert_eq!(status.recent_errors.len(), 1_usize);
    assert_eq!(status.recent_errors[0].attempts, 1_u32);
    assert_eq!(
        status.recent_errors[0].attempts,
        u32::try_from(server_hits).unwrap()
    );
    assert_eq!(status.recent_errors[0].code, "http_loi");
    assert!(elapsed < Duration::from_millis(3_500_u64));
}

#[tokio::test]
async fn retry_reserved_page_keeps_old_doc_when_200_exceeds_storage_limit() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let include_b = Arc::new(AtomicBool::new(false));
    let phase_two = Arc::new(AtomicBool::new(false));
    let a_reqs = Arc::new(AtomicUsize::new(0_usize));

    let include_b_c = Arc::clone(&include_b);
    let phase_two_c = Arc::clone(&phase_two);
    let a_reqs_c = Arc::clone(&a_reqs);

    let body_a_v1 = format!(
        "<html><body><h1>Trang A</h1><p>Phiên bản gốc ổn định của tài liệu A. {}</p></body></html>",
        "Thông tin kỹ thuật chi tiết thiết bị mạng doanh nghiệp. ".repeat(35_usize)
    );
    let body_a_v2_large = format!(
        "<html><body><h1>Trang A v2</h1><p>Nội dung mới vượt trần dung lượng kho online. {}</p></body></html>",
        "Thông tin kỹ thuật mở rộng vượt quá giới hạn dung lượng kho online. ".repeat(80_usize)
    );
    let body_b = format!(
        "<html><body><h1>Trang B</h1><p>{}</p></body></html>",
        "Nội dung hướng dẫn cấu hình hệ thống mới bổ sung. ".repeat(20_usize)
    );

    let router = Router::new()
        .route(
            "/sitemap.xml",
            get(move || {
                let include_b_c = Arc::clone(&include_b_c);
                async move {
                    let b_entry = if include_b_c.load(Ordering::SeqCst) {
                        format!("<url><loc>http://{addr}/b</loc></url>")
                    } else {
                        String::new()
                    };
                    let xml = format!(
                        r##"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url><loc>http://{addr}/a</loc></url>
  {b_entry}
</urlset>"##
                    );
                    (
                        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                        xml,
                    )
                }
            }),
        )
        .route(
            "/a",
            get(move || {
                let phase_two_c = Arc::clone(&phase_two_c);
                let a_reqs_c = Arc::clone(&a_reqs_c);
                let body_a_v1 = body_a_v1.clone();
                let body_a_v2_large = body_a_v2_large.clone();
                async move {
                    if phase_two_c.load(Ordering::SeqCst) {
                        let n = a_reqs_c.fetch_add(1_usize, Ordering::SeqCst);
                        if n == 0_usize {
                            (StatusCode::BAD_GATEWAY, "upstream 502").into_response()
                        } else {
                            (
                                StatusCode::OK,
                                [
                                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                                    (header::ETAG, "\"v2-a\""),
                                ],
                                body_a_v2_large,
                            )
                                .into_response()
                        }
                    } else {
                        (
                            StatusCode::OK,
                            [
                                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                                (header::ETAG, "\"v1-a\""),
                            ],
                            body_a_v1,
                        )
                            .into_response()
                    }
                }
            }),
        )
        .route(
            "/b",
            get(move || {
                let body_b = body_b.clone();
                async move {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        body_b,
                    )
                }
            }),
        );

    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let _server = LocalMockServer { addr, task };

    let root = Fixture::new();
    let (kb, cat) = setup_local_online_kb(&root.0, "Near Limit 200", true, &format!("http://{addr}/"));

    let _st1 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    let docs1 = kb.list_docs(&cat.id).unwrap();
    assert_eq!(docs1.len(), 1_usize);
    let doc_a_id = docs1[0].id.clone();
    let doc_a_bytes = docs1[0].size_bytes;
    assert!(doc_a_bytes > 1_000_usize);
    let doc_a_path = kb.kb_dir().join(&cat.id).join(format!("{doc_a_id}.txt"));
    let old_text_a = std::fs::read_to_string(&doc_a_path).unwrap();
    assert!(old_text_a.contains("Phiên bản gốc ổn định của tài liệu A"));

    let filler_cat = kb
        .create_category_with_source(
            "Filler Online KB",
            true,
            "filler",
            Some("online-filler"),
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://placeholder.example/".to_owned(),
                    online_auth_type: "none".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            0_u16,
        )
        .unwrap();

    kb.commit_online_sync(
        &filler_cat.id,
        vec![DocMeta {
            id: "doc_filler".to_owned(),
            category_id: filler_cat.id.clone(),
            filename: "filler.txt".to_owned(),
            size_bytes: MAX_ONLINE_TOTAL_BYTES - doc_a_bytes - 50_usize,
            chunk_count: 1_usize,
            uploaded_at: 1_u64,
            source_url: "https://placeholder.example/".to_owned(),
            title: "Filler".to_owned(),
        }],
        HashMap::new(),
        Vec::new(),
        OnlineCategoryState::default(),
    )
    .unwrap();

    include_b.store(true, Ordering::SeqCst);
    phase_two.store(true, Ordering::SeqCst);
    a_reqs.store(0_usize, Ordering::SeqCst);

    let st2 = sync_online_category(
        Arc::clone(&kb),
        &cat.id,
        0_u16,
        OnlineSyncOptions::for_local_test(),
    )
    .await
    .unwrap();
    let docs2 = kb.list_docs(&cat.id).unwrap();
    let url_a = format!("http://{addr}/a");

    assert_eq!(a_reqs.load(Ordering::SeqCst), 2_usize);
    assert_eq!(st2.removed_count, 0_usize);
    assert_eq!(st2.page_count, 1_usize);
    assert_eq!(st2.error_count, 2_usize);
    assert_eq!(docs2.len(), 1_usize);
    assert_eq!(docs2[0].id, doc_a_id);
    assert_eq!(docs2[0].size_bytes, doc_a_bytes);

    let after_text_a = std::fs::read_to_string(&doc_a_path).unwrap();
    assert_eq!(after_text_a, old_text_a);
    assert!(!after_text_a.contains("Nội dung mới vượt trần dung lượng kho online"));

    let snap2 = kb.online_state_snapshot(&cat.id);
    assert_eq!(
        snap2.pages.get(&url_a).map(|p| p.etag.as_str()),
        Some("\"v1-a\"")
    );
    assert!(!st2.recent_errors.iter().any(|e| e.code == "http_loi"));
    assert!(st2.recent_errors.iter().any(|e| {
        e.url == url_a
            && e.code == "kho_du_lieu_day"
            && e.attempts == 2_u32
            && e.kept_old_at > 0_u64
    }));

    let res_a = kb.retrieve(
        "phiên bản gốc ổn định của tài liệu a",
        &[cat.id.clone()],
        true,
        0.25_f64,
    );
    assert!(res_a.grounded);
    assert!(
        res_a
            .chunks
            .iter()
            .any(|c| c.text.contains("Phiên bản gốc ổn định của tài liệu A"))
    );
}
