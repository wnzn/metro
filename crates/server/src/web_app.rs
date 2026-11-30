//! The web app: the desktop app's NSH web build (`nsh package --target web`),
//! served at `/` from the same origin as the API, so the browser needs no
//! CORS and the page sends the person's token only to this server.
//!
//! The server never builds it. An operator (or the server image) points
//! `METRO_WEB_DIR` at the packaged site; [`WebApp::load`] reads it once at
//! startup into memory, so requests are answered by exact file name only
//! (no filesystem path is ever built from a request). Without it, `/` keeps
//! redirecting to `/admin`.
//!
//! - `index.html`: `no-store`, so a new release shows at once.
//!   `manifest.webmanifest`: `no-cache`. Files named by their content
//!   (`nsh.<digest>.wasm`, `browser.<digest>/…`): `immutable`. Others (icons
//!   and assets under their own names): `no-cache`.
//! - The precompressed `.br` / `.gz` copies NSH writes are sent to browsers
//!   that accept them; they are never served under their own names.
//! - Links into the app (a `GET` for `text/html` whose last segment has no
//!   extension) get `index.html`, except under `/v1`, `/admin` and
//!   `/healthz`, which keep their own answers (404 for unknown paths).
//! - The policy is the one `nsh package` reports for this app (its native
//!   modules are linked, so it needs no `'unsafe-inline'` or `blob:`
//!   scripts): `script-src 'self' 'wasm-unsafe-eval'` compiles the runtime's
//!   WebAssembly, `img-src blob: data:` shows its in-memory images and
//!   `media-src blob:` plays in-memory audio (Read aloud, Library previews).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, bail};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::AppState;

/// The environment variable naming the packaged site's directory.
pub const WEB_DIR_ENV: &str = "METRO_WEB_DIR";

/// Bounds on what [`WebApp::load`] reads: far above NSH's output for Metro
/// (about 25 MB in 160 files with its compressed copies).
const MAX_FILES: usize = 4096;
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DEPTH: usize = 8;

/// Same-origin code only; WebAssembly compilation for the NSH runtime; no
/// framing, no form posts, no plugins.
pub const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; \
                       style-src 'self'; img-src 'self' blob: data:; media-src 'self' blob:; \
                       font-src 'self' data:; \
                       connect-src 'self'; manifest-src 'self'; frame-src 'self'; \
                       base-uri 'none'; form-action 'none'; frame-ancestors 'none'; \
                       object-src 'none'";

const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// Whether NSH named the file (or a folder on its path) by its content:
/// a `.`-separated part after the first that is 8 or more hex digits, as in
/// `app.a8bf617bcc.js` or `browser.b998e17dc5/dom.js`.
fn has_digest(name: &str) -> bool {
    name.split('/').any(|seg| {
        seg.split('.')
            .skip(1)
            .any(|p| p.len() >= 8 && p.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

struct File {
    body: Bytes,
    br: Option<Bytes>,
    gzip: Option<Bytes>,
    content_type: &'static str,
    cache: &'static str,
}

/// The packaged web build, in memory.
pub struct WebApp {
    files: HashMap<String, File>,
}

impl std::fmt::Debug for WebApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebApp")
            .field("files", &self.files.len())
            .finish()
    }
}

impl WebApp {
    /// Reads the site at `dir`. Fails (the server does not start) when it
    /// isn't a packaged NSH web build: no `index.html`, a symlink or special
    /// file, a name outside `[A-Za-z0-9._-]` per segment, or past the bounds.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let meta = std::fs::symlink_metadata(dir)
            .with_context(|| format!("{WEB_DIR_ENV}: reading {}", dir.display()))?;
        if !meta.is_dir() {
            bail!(
                "{WEB_DIR_ENV} must name a directory (not a link): {}",
                dir.display()
            );
        }
        let mut raw: HashMap<String, Bytes> = HashMap::new();
        let mut total = 0u64;
        walk(dir, "", 0, &mut raw, &mut total)?;
        Self::from_files(raw)
    }

    fn from_files(mut raw: HashMap<String, Bytes>) -> anyhow::Result<Self> {
        if !raw.contains_key("index.html") {
            bail!(
                "{WEB_DIR_ENV} has no index.html: point it at the directory `nsh package --target web` wrote (…/Metro)"
            );
        }
        let names: Vec<String> = raw
            .keys()
            .filter(|n| !is_compressed_copy(n, &raw))
            .cloned()
            .collect();
        let mut files = HashMap::with_capacity(names.len());
        for name in names {
            let body = raw.remove(&name).expect("listed");
            let br = raw.remove(&format!("{name}.br"));
            let gzip = raw.remove(&format!("{name}.gz"));
            let cache = match name.as_str() {
                "index.html" => "no-store",
                "manifest.webmanifest" => "no-cache",
                n if has_digest(n) => IMMUTABLE,
                // Icons and other assets keep their own names.
                _ => "no-cache",
            };
            files.insert(
                name.clone(),
                File {
                    body,
                    br,
                    gzip,
                    content_type: content_type(&name),
                    cache,
                },
            );
        }
        Ok(Self { files })
    }

    /// Files served (compressed copies not counted).
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    fn respond(&self, name: &str, request: &HeaderMap) -> Option<Response> {
        let file = self.files.get(name)?;
        let accepts = accepted_encodings(request);
        let (body, encoding) = match (&file.br, &file.gzip) {
            (Some(br), _) if accepts.br => (br.clone(), Some("br")),
            (_, Some(gz)) if accepts.gzip => (gz.clone(), Some("gzip")),
            _ => (file.body.clone(), None),
        };
        let mut response = Response::new(Body::from(body));
        let h = response.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(file.content_type),
        );
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(file.cache));
        if let Some(encoding) = encoding {
            h.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
        }
        if file.br.is_some() || file.gzip.is_some() {
            h.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
        }
        security_headers(h);
        Some(response)
    }
}

/// `x.br` / `x.gz` beside an `x`: sent for `x`, never as itself.
fn is_compressed_copy(name: &str, all: &HashMap<String, Bytes>) -> bool {
    [".br", ".gz"].iter().any(|ext| {
        name.strip_suffix(ext)
            .is_some_and(|base| all.contains_key(base))
    })
}

fn walk(
    dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut HashMap<String, Bytes>,
    total: &mut u64,
) -> anyhow::Result<()> {
    if depth > MAX_DEPTH {
        bail!("{WEB_DIR_ENV}: directories nested deeper than {MAX_DEPTH}");
    }
    let entries = std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let segment = entry.file_name().into_string().map_err(|_| {
            anyhow::anyhow!(
                "{WEB_DIR_ENV}: a file name that isn't UTF-8 in {}",
                dir.display()
            )
        })?;
        if !valid_segment(&segment) {
            bail!(
                "{WEB_DIR_ENV}: unexpected file name {segment:?} in {}",
                dir.display()
            );
        }
        let name = if prefix.is_empty() {
            segment
        } else {
            format!("{prefix}/{segment}")
        };
        // Not followed: a link could reach outside the site.
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(&entry.path(), &name, depth + 1, out, total)?;
        } else if kind.is_file() {
            if out.len() >= MAX_FILES {
                bail!("{WEB_DIR_ENV}: more than {MAX_FILES} files");
            }
            let bytes = std::fs::read(entry.path())
                .with_context(|| format!("reading {}", entry.path().display()))?;
            *total += bytes.len() as u64;
            if *total > MAX_TOTAL_BYTES {
                bail!("{WEB_DIR_ENV}: more than {MAX_TOTAL_BYTES} bytes");
            }
            out.insert(name, Bytes::from(bytes));
        } else {
            bail!("{WEB_DIR_ENV}: {name} is a link or special file; only regular files are served");
        }
    }
    Ok(())
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn content_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[derive(Default)]
struct Accepts {
    br: bool,
    gzip: bool,
}

fn accepted_encodings(headers: &HeaderMap) -> Accepts {
    let mut accepts = Accepts::default();
    for value in headers.get_all(header::ACCEPT_ENCODING) {
        let Ok(value) = value.to_str() else { continue };
        for item in value.split(',') {
            let mut parts = item.split(';');
            let coding = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            let refused = parts.any(|p| {
                let p = p.trim();
                p.strip_prefix("q=")
                    .and_then(|q| q.trim().parse::<f32>().ok())
                    .is_some_and(|q| q <= 0.0)
            });
            if refused {
                continue;
            }
            match coding.as_str() {
                "br" => accepts.br = true,
                "gzip" => accepts.gzip = true,
                _ => {}
            }
        }
    }
    accepts
}

fn security_headers(h: &mut HeaderMap) {
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
}

/// Paths the app never answers, so an unknown API path stays a plain 404.
fn reserved(path: &str) -> bool {
    ["/v1", "/admin", "/healthz"].iter().any(|p| {
        path == *p
            || path
                .strip_prefix(p)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn wants_html(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.to_ascii_lowercase().contains("text/html"))
}

fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

async fn index(State(app): State<Arc<WebApp>>, headers: HeaderMap) -> Response {
    app.respond("index.html", &headers)
        .unwrap_or_else(not_found)
}

async fn fallback(State(app): State<Arc<WebApp>>, request: Request) -> Response {
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return not_found();
    }
    let path = request.uri().path();
    if reserved(path) {
        return not_found();
    }
    let name = &path[1..];
    // `index.html` is only ever served as the page, at `/` or a link into the app.
    if name != "index.html"
        && let Some(response) = app.respond(name, request.headers())
    {
        return response;
    }
    let last = path.rsplit('/').next().unwrap_or("");
    if !last.contains('.') && wants_html(request.headers()) {
        return app
            .respond("index.html", request.headers())
            .unwrap_or_else(not_found);
    }
    not_found()
}

/// `/` and the app's files, plus links into the app. Merged last: every
/// other route keeps its own answer.
pub fn router(app: Arc<WebApp>) -> Router<AppState> {
    Router::new()
        .route("/", get(index))
        .fallback(fallback)
        .with_state(app)
}

/// Reads `METRO_WEB_DIR`, when set. An unreadable or invalid site stops the
/// server: the operator asked for the web app, and silently serving
/// nothing would look like a broken deployment.
pub fn from_env() -> anyhow::Result<Option<Arc<WebApp>>> {
    match std::env::var_os(WEB_DIR_ENV) {
        Some(dir) if !dir.is_empty() => {
            let app = WebApp::load(Path::new(&dir))?;
            Ok(Some(Arc::new(app)))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(files: &[(&str, &[u8])]) -> WebApp {
        WebApp::from_files(
            files
                .iter()
                .map(|(n, b)| ((*n).to_owned(), Bytes::copy_from_slice(b)))
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn needs_index_html() {
        let err = WebApp::from_files(HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("index.html"));
    }

    #[test]
    fn compressed_copies_attach_to_their_file() {
        let app = site(&[
            ("index.html", b"<html>"),
            ("nsh.abc.wasm", b"wasm"),
            ("nsh.abc.wasm.br", b"BR"),
            ("nsh.abc.wasm.gz", b"GZ"),
            ("lonely.gz", b"x"),
        ]);
        assert_eq!(app.len(), 3, "the .br/.gz copies aren't files of their own");
        assert!(app.files["nsh.abc.wasm"].br.is_some());
        assert!(app.files.contains_key("lonely.gz"));
    }

    #[test]
    fn encodings_honour_q_zero() {
        let mut h = HeaderMap::new();
        h.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, br;q=0"),
        );
        let a = accepted_encodings(&h);
        assert!(a.gzip && !a.br);
        h.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("BR;q=0.5"),
        );
        assert!(accepted_encodings(&h).br);
    }

    #[test]
    fn reserved_prefixes() {
        for p in [
            "/v1",
            "/v1/x",
            "/admin",
            "/admin/assets/a.js",
            "/healthz",
            "/healthz/",
        ] {
            assert!(reserved(p), "{p}");
        }
        for p in ["/", "/v10", "/administrator", "/spaces/x", "/healthzz"] {
            assert!(!reserved(p), "{p}");
        }
    }

    #[test]
    fn segments_are_plain_names() {
        assert!(valid_segment("nsh.43edd139c3.js"));
        assert!(valid_segment("browser.b998e17dc5"));
        for bad in ["", ".hidden", "a b", "a%2f", "..", "ä"] {
            assert!(!valid_segment(bad), "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn load_refuses_links() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<html>").unwrap();
        std::os::unix::fs::symlink("/etc/hostname", dir.path().join("x.txt")).unwrap();
        let err = WebApp::load(dir.path()).unwrap_err();
        assert!(err.to_string().contains("link"), "{err:#}");
    }

    #[test]
    fn load_reads_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "<html>").unwrap();
        std::fs::create_dir(dir.path().join("browser.b998e17dc5")).unwrap();
        std::fs::write(dir.path().join("browser.b998e17dc5").join("dom.js"), "x").unwrap();
        std::fs::write(dir.path().join("app.a8bf617bcc.js"), "x").unwrap();
        std::fs::create_dir(dir.path().join("icons")).unwrap();
        std::fs::write(dir.path().join("icons").join("icon-192.png"), "x").unwrap();
        let app = WebApp::load(dir.path()).unwrap();
        assert!(app.files.contains_key("browser.b998e17dc5/dom.js"));
        assert_eq!(app.files["browser.b998e17dc5/dom.js"].cache, IMMUTABLE);
        assert_eq!(app.files["app.a8bf617bcc.js"].cache, IMMUTABLE);
        assert_eq!(app.files["icons/icon-192.png"].cache, "no-cache");
        assert_eq!(app.files["index.html"].cache, "no-store");
    }
}
