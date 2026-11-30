//! The web app at `/` over real HTTP: the packaged site from
//! `METRO_WEB_DIR` (a small stand-in here), its cache and security headers,
//! precompressed copies, links into the app, and the paths it never shadows.

use std::sync::Arc;

use metro_server::db::Db;
use metro_server::web_app::WebApp;
use metro_server::{AppState, Config, Limits, router};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, HeaderMap};

// Test-only placeholder, not a real credential.
const JM: &str = "jm-dev-token-0000000000000001";

fn config() -> Config {
    Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        db_path: ":memory:".into(),
        model: None,
        limits: Limits::default(),
        org_admins: vec!["jm".to_owned()],
    }
}

/// A site shaped like `nsh package --target web`'s output.
fn site() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::write(p.join("index.html"), "<!doctype html><title>Metro</title>").unwrap();
    std::fs::write(p.join("index.html.gz"), "GZ-INDEX").unwrap();
    std::fs::write(p.join("manifest.webmanifest"), "{}").unwrap();
    std::fs::write(p.join("nsh.7505c0ebb4.wasm"), "WASM").unwrap();
    std::fs::write(p.join("nsh.7505c0ebb4.wasm.br"), "BR-WASM").unwrap();
    std::fs::write(p.join("nsh.7505c0ebb4.wasm.gz"), "GZ-WASM").unwrap();
    std::fs::create_dir(p.join("browser.b998e17dc5")).unwrap();
    std::fs::write(p.join("browser.b998e17dc5").join("dom.js"), "export {}").unwrap();
    dir
}

async fn start(web: Option<&std::path::Path>) -> (String, reqwest::Client) {
    let users = format!(r#"{{"jm":"{JM}"}}"#);
    let auth = metro_auth::Authenticator::from_lookup(move |name| {
        Ok((name == metro_auth::env::DEV_USERS).then(|| users.clone()))
    })
    .await
    .unwrap();
    let mut state = AppState::new(config(), Db::open_in_memory().unwrap(), Arc::new(auth))
        .await
        .unwrap();
    if let Some(dir) = web {
        state = state.with_web_app(Arc::new(WebApp::load(dir).unwrap()));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    (base, http)
}

async fn get(
    http: &reqwest::Client,
    url: String,
    headers: &[(reqwest::header::HeaderName, &str)],
) -> (StatusCode, HeaderMap, String) {
    let mut req = http.get(url);
    for (k, v) in headers {
        req = req.header(k, *v);
    }
    let r = req.send().await.unwrap();
    let status = r.status();
    let h = r.headers().clone();
    (status, h, r.text().await.unwrap())
}

const HTML: (reqwest::header::HeaderName, &str) = (ACCEPT, "text/html,application/xhtml+xml");

#[tokio::test]
async fn without_the_web_app_root_redirects_to_admin() {
    let (base, http) = start(None).await;
    let (status, h, _) = get(&http, format!("{base}/"), &[HTML]).await;
    assert!(status.is_redirection());
    assert_eq!(h["location"], "/admin");
    let (status, _, _) = get(&http, format!("{base}/spaces/x"), &[HTML]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn serves_the_page_and_its_files() {
    let dir = site();
    let (base, http) = start(Some(dir.path())).await;

    let (status, h, body) = get(&http, format!("{base}/"), &[HTML]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<title>Metro</title>"));
    assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
    assert_eq!(h["cache-control"], "no-store");
    let csp = h["content-security-policy"].to_str().unwrap();
    assert!(
        csp.contains("script-src 'self' 'wasm-unsafe-eval'"),
        "{csp}"
    );
    assert!(csp.contains("connect-src 'self'") && csp.contains("frame-ancestors 'none'"));
    assert!(csp.contains("media-src 'self' blob:"), "{csp}");
    assert!(!csp.contains("unsafe-inline") && !csp.contains("'unsafe-eval'"));
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["x-frame-options"], "DENY");
    assert_eq!(h["referrer-policy"], "no-referrer");

    // Precompressed copies, by what the browser accepts.
    let wasm = format!("{base}/nsh.7505c0ebb4.wasm");
    let (status, h, body) = get(&http, wasm.clone(), &[(ACCEPT_ENCODING, "gzip, br")]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "BR-WASM");
    assert_eq!(h["content-encoding"], "br");
    assert_eq!(h["content-type"], "application/wasm");
    assert_eq!(h["cache-control"], "public, max-age=31536000, immutable");
    assert_eq!(h["vary"], "accept-encoding");
    let (_, h, body) = get(&http, wasm.clone(), &[(ACCEPT_ENCODING, "gzip")]).await;
    assert_eq!(
        (body.as_str(), &h["content-encoding"]),
        ("GZ-WASM", &"gzip".parse().unwrap())
    );
    let (_, h, body) = get(&http, wasm, &[(ACCEPT_ENCODING, "identity")]).await;
    assert_eq!(body, "WASM");
    assert!(h.get("content-encoding").is_none());
    // The copies themselves are not files of the site.
    let (status, _, _) = get(&http, format!("{base}/nsh.7505c0ebb4.wasm.br"), &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, h, _) = get(&http, format!("{base}/browser.b998e17dc5/dom.js"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        h["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    let (_, h, _) = get(&http, format!("{base}/manifest.webmanifest"), &[]).await;
    assert_eq!(h["cache-control"], "no-cache");
}

#[tokio::test]
async fn links_into_the_app_never_shadow_the_server() {
    let dir = site();
    let (base, http) = start(Some(dir.path())).await;

    // A reload at one of the app's own paths gets the page.
    let (status, h, body) = get(&http, format!("{base}/spaces/abc"), &[HTML]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<title>Metro</title>"));
    assert_eq!(h["cache-control"], "no-store");
    // Not for a missing file, nor for a request that isn't for a page.
    for (path, headers) in [
        ("/missing.js", &[HTML][..]),
        ("/spaces/abc", &[][..]),
        ("/../index.html", &[HTML][..]),
        ("/browser.b998e17dc5/../index.html.gz", &[HTML][..]),
    ] {
        let (status, _, _) = get(&http, format!("{base}{path}"), headers).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    // The API, the admin shell and the health check keep their answers.
    let (status, _, body) = get(&http, format!("{base}/healthz"), &[HTML]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("ok"), "{body}");
    let (status, h, _) = get(&http, format!("{base}/admin"), &[HTML]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .starts_with("default-src 'none'; script-src 'self';")
    );
    for path in ["/v1/nope", "/v1", "/admin/nope", "/healthz/x"] {
        let (status, _, body) = get(&http, format!("{base}{path}"), &[HTML]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(!body.contains("<title>Metro</title>"), "{path}");
    }
    let (status, _, _) = get(&http, format!("{base}/v1/me"), &[HTML]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let r = http
        .get(format!("{base}/v1/me"))
        .bearer_auth(JM)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // Only GET and HEAD reach the site.
    let r = http
        .post(format!("{base}/spaces/abc"))
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = http.head(format!("{base}/")).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
}
