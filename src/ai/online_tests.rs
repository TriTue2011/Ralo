use std::{
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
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
        kb::{Category, CategorySourceInput, KbSourceConfig, KbSourceKind, KbStore, OnlineSyncStatus},
        online_convert::{
            ConvertOutcome, convert_by_content_type, convert_html_to_markdown,
            rewrite_public_doc_url,
        },
        online_sync::{OnlineSyncOptions, should_run_scheduled_sync, sync_online_category},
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
