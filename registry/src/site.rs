//! The site's pages and the files they load. The home page is at `/` and the API
//! reference at `/api`. A ranked run has an address of its own, `/zk/7` or
//! `/ai/12`: the home page opened on it, which `http` looks up and `run_page`
//! writes. Its share image is at `/zk/7/share.png` (`run_image`).
//!
//! The files are a fixed list compiled into the binary. Each is served at
//! `/assets/<name>.<hash of its contents>.<ext>`, so a browser may keep it for a
//! year: a changed file has a new address. In the sources a file is written by
//! its plain address (`/assets/site.css`), and `link` puts the served one in.

use std::sync::{Arc, LazyLock};

use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;

use crate::share::{Images, Picture};

/// What a page may load: files and JSON from this server. Inline script and
/// style are refused too.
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
const FILES: [(&str, &str, &[u8]); 9] = [
    file!("commit-mono-license.txt", "text/plain; charset=utf-8"),
    file!("commit-mono-400.woff2", "font/woff2"),
    file!("commit-mono-600.woff2", "font/woff2"),
    file!("icon.svg", "image/svg+xml"),
    file!("share.png", "image/png"),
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
            // A font or an image: it names no other file.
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
    LazyLock::new(|| link(include_str!("../static/index.html"), &ASSETS));
static API: LazyLock<String> =
    LazyLock::new(|| link(include_str!("../static/api.html"), &ASSETS));
static NO_RUN: LazyLock<String> =
    LazyLock::new(|| link(include_str!("../static/404.html"), &ASSETS));

/// `text` with each asset's plain address replaced by the one it is served at.
fn link(text: &str, assets: &[Asset]) -> String {
    assets.iter().fold(text.to_owned(), |text, a| {
        text.replace(&a.plain, &format!("/assets/{}", a.served))
    })
}

/// Where the site is served. A canonical address and a share image are written
/// in full.
const SITE: &str = "https://nockmark.xyz";

/// `html` with what a tab, a search engine and a link preview read of it in place
/// of its `{about}`. The title, the description and the image's `alt` may hold what a
/// sender typed. `image` is an address and an `alt`.
fn about(html: &str, path: &str, title: &str, description: &str, image: (&str, &str)) -> String {
    let (title, description, alt) = (escape(title), escape(description), escape(image.1));
    let image = image.0;
    let tags = format!(
        r#"<title>{title}</title>
<meta name="description" content="{description}">
<link rel="canonical" href="{SITE}{path}">
<meta property="og:site_name" content="nockmark">
<meta property="og:type" content="website">
<meta property="og:url" content="{SITE}{path}">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{description}">
<meta property="og:image" content="{SITE}{image}">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="{alt}">
<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:image" content="{SITE}{image}">
<meta name="twitter:image:alt" content="{alt}">"#
    );
    // The only `{about}` is the one in the file: what goes in isn't read again.
    html.replacen("{about}", &tags, 1)
}

/// The image of every page without one of its own: its address and its `alt`.
static SITE_IMAGE: LazyLock<String> = LazyLock::new(|| link("/assets/share.png", &ASSETS));
const SITE_IMAGE_ALT: &str = "A field of dots with 16 of them lit: zk run 7, on an RTX 5090.";

/// `text` as HTML shows it, between tags or in a quoted attribute.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// A ranked run, as far as a link to it says.
pub struct Run<'a> {
    /// `zk` or `ai`.
    pub track: &'static str,
    pub id: u64,
    pub hardware: &'a str,
    pub k: u64,
    /// The verified rate, unrounded, and its unit.
    pub rate: f64,
    pub unit: &'static str,
    /// When it was accepted, in Unix milliseconds.
    pub accepted_ms: u64,
    /// The attempts that won, counted from 0. Empty when they can't be a count.
    pub wins: Vec<u64>,
    /// The attempts expected for one win.
    pub per_win: f64,
}

impl Run<'_> {
    /// The run's title. The page sets the same one when a run is picked: `title`
    /// in numbers.js, held to this by test/run-titles.json. Nothing in it changes
    /// later, as a rank or an estimate would, because previews are kept for long.
    fn title(&self) -> String {
        let Self { track, id, .. } = self;
        format!("{}, {}: nockmark {track} run {id}", self.name(), self.rate())
    }

    fn name(&self) -> String {
        plain(&name(self.hardware))
    }

    fn rate(&self) -> String {
        format!("{} {}", three_figures(self.rate), self.unit)
    }

    fn path(&self) -> String {
        format!("/{}/{}", self.track, self.id)
    }

    fn image_path(&self) -> String {
        format!("{}/share.png", self.path())
    }

    /// What the run's share image shows. None when there is no field to draw.
    fn picture(&self) -> Option<Picture> {
        let run = format!("{} run {}", self.track, self.id);
        Picture::new(self.name(), self.rate(), run, self.accepted_ms, &self.wins, self.per_win)
    }

    fn description(&self) -> String {
        let Self { track, id, k, .. } = self;
        format!(
            "The verified rate of {track} run {id}, computed from {k} proofs and the server’s \
             clock. Hardware, reported: {}",
            plain(self.hardware)
        )
    }
}

/// The number in a run's address, when it is written the one way the page reads:
/// digits alone, with no zero in front.
pub fn run_id(typed: &str) -> Option<u64> {
    typed.parse().ok().filter(|id: &u64| id.to_string() == typed)
}

/// The home page opened on `run`, or the 404 page when there is none.
pub fn run_page(run: Option<Run>) -> Response {
    match run {
        Some(run) => {
            let own = run.picture().map(|_| {
                let Run { track, id, k, .. } = run;
                let (name, rate) = (run.name(), run.rate());
                let alt = format!(
                    "A field of dots with {k} of them lit: {track} run {id}, on {name}, {rate}."
                );
                (run.image_path(), alt)
            });
            let image = own.as_ref().map_or((&**SITE_IMAGE, SITE_IMAGE_ALT), |(path, alt)| (&**path, &**alt));
            page(StatusCode::OK, about(&HOME, &run.path(), &run.title(), &run.description(), image))
        }
        None => page(StatusCode::NOT_FOUND, NO_RUN.clone()),
    }
}

/// `run`'s share image, or a 404 when there is no such run. The site's own image
/// stands in when this one can't be drawn, or not soon enough.
pub async fn run_image(run: Option<Run<'_>>, images: &Arc<Images>) -> Response {
    let Some(run) = run else {
        return (StatusCode::NOT_FOUND, NOT_KEPT, "no such run").into_response();
    };
    let png = match run.picture() {
        Some(picture) => images.get(&run.image_path(), move || picture.png()).await,
        None => None,
    };
    match png {
        // A day, not for good: a run's facts don't change, but the drawing of it can.
        Some(png) => (
            [(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=86400")],
            png,
        )
            .into_response(),
        None => (NOT_KEPT, Redirect::temporary(&SITE_IMAGE)).into_response(),
    }
}

/// For an answer that can be another one in a moment.
const NOT_KEPT: [(header::HeaderName, &str); 1] = [(header::CACHE_CONTROL, "no-store")];

/// A machine's name, out of the hardware its sender typed: `machine` in numbers.js.
fn name(hardware: &str) -> String {
    let mut parts = hardware.split(" · host ");
    let device = parts.next().unwrap_or_default();
    let name = if parts.next().is_some() {
        let card = match device.strip_prefix("NVIDIA ") {
            Some(card) => card.strip_prefix("GeForce ").unwrap_or(card),
            None => device,
        };
        without_memory(card).trim().to_owned()
    } else {
        let chip = device.split(" / ").next().unwrap_or_default();
        let chip = chip.replace("(R)", "").replace("(TM)", "");
        let chip = without_cores(&chip).trim();
        chip.strip_prefix("AMD Ryzen ").unwrap_or(chip).to_owned()
    };
    if name.is_empty() { "unnamed".to_owned() } else { name }
}

/// `card` without the memory tock puts at its end: ` 32GB`.
fn without_memory(card: &str) -> &str {
    let Some(end) = card.strip_suffix("GB") else { return card };
    let rest = digits(end);
    if rest.len() < end.len() { rest.strip_suffix(' ').unwrap_or(card) } else { card }
}

/// `text` without the digits it ends in.
fn digits(text: &str) -> &str {
    text.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// `chip` without the count some end in: ` 64-Cores`, ` 56-Core Processor`.
fn without_cores(chip: &str) -> &str {
    let lower = chip.to_ascii_lowercase();
    let end = lower.strip_suffix(" processor").unwrap_or(&lower);
    let Some(end) = end.strip_suffix("-cores").or_else(|| end.strip_suffix("-core")) else {
        return chip;
    };
    let rest = digits(end);
    let counted = rest.len() < end.len() && rest.ends_with(char::is_whitespace);
    if counted { &chip[..rest.len()] } else { chip }
}

/// What a sender typed, for a line of plain text: without the control characters
/// and the ones that can't be seen, some of which reverse the reading order.
fn plain(text: &str) -> String {
    let unseen = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    text.chars().filter(|&c| !unseen(c)).collect()
}

/// A rate to three figures, rounded to nearest: `rate` in numbers.js.
fn three_figures(v: f64) -> String {
    let r: f64 = format!("{v:.2e}").parse().unwrap_or(v);
    let sizes = [(1e18, "E"), (1e15, "P"), (1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "k")];
    let (size, letter) = sizes.into_iter().find(|(size, _)| r >= *size).unwrap_or((1.0, ""));
    let shown = r / size;
    let places = if shown >= 100.0 { 0 } else if shown >= 10.0 { 1 } else { 2 };
    format!("{shown:.places$}{letter}")
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/", get(home))
        .route("/api", get(api))
        // Where these two were before they replaced the old pages. Not permanent:
        // a browser would remember that past a rollback.
        .route("/next", get(|| async { Redirect::temporary("/") }))
        .route("/next/api", get(|| async { Redirect::temporary("/api") }))
        .route("/assets/:name", get(asset))
}

/// site.js sets it again when it leaves a run for the home page.
const HOME_TITLE: &str = "nockmark: nockchain mining benchmarks";

async fn home() -> Response {
    let description = "Nockchain mining rates computed from verified proofs.";
    page(StatusCode::OK, about(&HOME, "/", HOME_TITLE, description, (&SITE_IMAGE, SITE_IMAGE_ALT)))
}

async fn api() -> Response {
    let description = "The HTTP API of the Nockmark registry: runs, challenges, difficulty and prices.";
    page(StatusCode::OK, about(&API, "/api", "nockmark api", description, (&SITE_IMAGE, SITE_IMAGE_ALT)))
}

fn page(status: StatusCode, html: String) -> Response {
    let headers =
        [(header::CONTENT_SECURITY_POLICY, POLICY), (header::CACHE_CONTROL, "no-cache")];
    (status, headers, Html(html)).into_response()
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
        None => (StatusCode::NOT_FOUND, NOT_KEPT, "no such file").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page's script gives a run the same title, from the same file: `title`
    /// in test/numbers.test.mjs.
    #[test]
    fn titles_are_the_ones_the_page_gives() {
        #[derive(serde::Deserialize)]
        struct Listed {
            track: String,
            id: u64,
            hardware: String,
            rate: f64,
            title: String,
        }
        let listed: Vec<Listed> =
            serde_json::from_str(include_str!("../../test/run-titles.json")).unwrap();
        assert!(listed.len() > 20);
        for l in listed {
            let (track, unit) = if l.track == "zk" { ("zk", "hashes/s") } else { ("ai", "MAC/s") };
            let (hardware, rate) = (&*l.hardware, l.rate);
            let run = Run { track, id: l.id, hardware, k: 16, rate, unit, accepted_ms: 0, wins: vec![], per_win: 0.0 };
            assert_eq!(run.title(), l.title);
        }
        // The home page's own title is written in both places too.
        assert!(include_str!("../static/assets/site.js")
            .contains(&format!("const HOME = '{HOME_TITLE}';")));
    }
}
