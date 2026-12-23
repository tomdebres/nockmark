//! The new pages and the files they load. The home page is at `/next` and the
//! API reference at `/next/api`. Only they link to each other, and both are kept
//! out of search engines, while `http` still serves today's pages.
//!
//! The files are a fixed list compiled into the binary. Each is served at
//! `/assets/<name>.<hash of its contents>.<ext>`, so a browser may keep it for a
//! year: a changed file has a new address. In the sources a file is written by
//! its plain address (`/assets/site.css`), and `link` puts the served one in.

use std::sync::LazyLock;

use axum::extract::Path;
use axum::http::{header, HeaderName, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;

/// What a new page may load: files and JSON from this server. Inline script
/// and style are refused too, so today's pages can't carry it.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
                      font-src 'self'; img-src 'self'; connect-src 'self'; \
                      base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

macro_rules! file {
    ($name:literal, $content_type:literal) => {
        ($name, $content_type, include_bytes!(concat!("../static/assets/", $name)).as_slice())
    };
}

/// Every file under `/assets/`: name, content type, contents. A file can name
/// only files above it, whose hashes are known by then.
const FILES: [(&str, &str, &[u8]); 8] = [
    file!("commit-mono-license.txt", "text/plain; charset=utf-8"),
    file!("commit-mono-400.woff2", "font/woff2"),
    file!("commit-mono-600.woff2", "font/woff2"),
    file!("icon.svg", "image/svg+xml"),
    file!("site.css", "text/css; charset=utf-8"),
    file!("numbers.js", "text/javascript; charset=utf-8"),
    file!("field.js", "text/javascript; charset=utf-8"),
    file!("site.js", "text/javascript; charset=utf-8"),
];

struct Asset {
    /// The address the sources use, `/assets/site.css`.
    plain: String,
    /// The name it is served under, `site.0123456789abcdef.css`.
    served: String,
    content_type: &'static str,
    body: Vec<u8>,
}

static ASSETS: LazyLock<Vec<Asset>> = LazyLock::new(|| {
    let mut assets = Vec::with_capacity(FILES.len());
    for (name, content_type, bytes) in FILES {
        let body = match std::str::from_utf8(bytes) {
            Ok(text) => link(text, &assets).into_bytes(),
            // A font: it names no other file.
            Err(_) => bytes.to_vec(),
        };
        let hash = blake3::hash(&body).to_hex();
        let (stem, ext) = name.rsplit_once('.').expect("every name in FILES has an extension");
        assets.push(Asset {
            plain: format!("/assets/{name}"),
            served: format!("{stem}.{}.{ext}", &hash[..16]),
            content_type,
            body,
        });
    }
    assets
});

static HOME: LazyLock<String> =
    LazyLock::new(|| link(include_str!("../static/next.html"), &ASSETS));
static API: LazyLock<String> =
    LazyLock::new(|| link(include_str!("../static/next-api.html"), &ASSETS));

/// `text` with each asset's plain address replaced by the one it is served at.
fn link(text: &str, assets: &[Asset]) -> String {
    assets.iter().fold(text.to_owned(), |text, a| {
        text.replace(&a.plain, &format!("/assets/{}", a.served))
    })
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/next", get(|| async { page(&HOME) }))
        .route("/next/api", get(|| async { page(&API) }))
        .route("/assets/:name", get(asset))
}

fn page(html: &'static str) -> impl IntoResponse {
    (
        [
            (header::CONTENT_SECURITY_POLICY, POLICY),
            (header::CACHE_CONTROL, "no-cache"),
            (HeaderName::from_static("x-robots-tag"), "noindex"),
        ],
        Html(html),
    )
}

async fn asset(Path(name): Path<String>) -> Response {
    match ASSETS.iter().find(|a| a.served == name) {
        Some(a) => (
            [
                (header::CONTENT_TYPE, a.content_type),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            a.body.as_slice(),
        )
            .into_response(),
        // Never kept by a cache on the way: an address unknown to this build
        // can belong to the one a deploy is about to start.
        None => (
            StatusCode::NOT_FOUND,
            [(header::CACHE_CONTROL, "no-store")],
            "no such file",
        )
            .into_response(),
    }
}
