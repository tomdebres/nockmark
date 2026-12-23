use std::sync::OnceLock;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt; // add tower = "0.5" to [dependencies]

// Booting a kernel+verifier pair allocates a huge NockStack per instance;
// doing that concurrently across this file's #[tokio::test] functions (the
// default test runner runs them in parallel threads) reliably aborts the
// process. Serialize the whole test bodies on a single async lock so only
// one kernel/verifier pair is ever booted at a time.
fn test_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn state() -> nockmark_registry::http::AppState {
    state_in(tempfile::tempdir().unwrap()).await
}

/// Boot in `dir`, which a test may have seeded with store files first.
async fn state_in(dir: tempfile::TempDir) -> nockmark_registry::http::AppState {
    let jam = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../tock/assets/registry.jam"));
    let state = nockmark_registry::http::AppState::boot_with_k(jam, dir.path(), 2).await.unwrap();
    // leak: kernel checkpoints live here; dropping would delete the dir under
    // the running NockApp (SIGABRT)
    std::mem::forget(dir);
    state
}

#[tokio::test]
async fn challenge_returns_nonce() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let res = app
        .oneshot(Request::post("/challenge?track=zk").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(v["nonce"].as_str().unwrap().parse::<u64>().unwrap() > 0);
    assert_eq!(v["nonce_rule"], tock::zkv5::ZK_V5_NONCE_RULE);
    // No tier asked for: the default one.
    assert_eq!(v["attempts"], tock::zkv5::ZK_ATTEMPTS_DEFAULT);
}

/// A complete `%3` proof (bound to "fixture-challenge/0"), kept for the
/// shape checks below: the ZK v5 path must refuse it whatever else is wrong.
const GOOD: &[u8] = include_bytes!("fixtures/proof-good.jam");

async fn post_json(app: axum::Router, path: &str, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
    let res = app.oneshot(
        Request::post(path).header("content-type", "application/json")
            .body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 64 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::json!({})))
}

#[tokio::test]
async fn run_rejects_a_v3_proof_on_the_zk_track() {
    use base64::Engine;
    let _guard = test_lock().lock().await;
    let st = state().await;
    let app = nockmark_registry::http::router(st.clone());
    // mint a real v5 challenge
    let (_, ch) = post_json(app.clone(), "/challenge?track=zk", serde_json::json!({})).await;
    let nonce = ch["nonce"].as_str().unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(GOOD);
    let (status, body) = post_json(app, "/run?track=zk", serde_json::json!({
        "nonce": nonce, "hardware": "hw", "prover_version": "31b8a015",
        "grind_elapsed_ms": 60000, "proofs": [b64, b64]
    })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("version"), "{body}");
}

#[tokio::test]
async fn run_rejects_unknown_challenge() {
    use base64::Engine;
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let b64 = base64::engine::general_purpose::STANDARD.encode(GOOD);
    let (status, body) = post_json(app, "/run?track=zk", serde_json::json!({
        "nonce": "12345", "hardware": "hw", "prover_version": "x",
        "grind_elapsed_ms": 1, "proofs": [b64, b64]
    })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "unknown-nonce", "the store is consulted before any proof work");
}

#[tokio::test]
async fn run_rejects_zero_grind_elapsed_ms() {
    use base64::Engine;
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let b64 = base64::engine::general_purpose::STANDARD.encode(GOOD);
    // 0 must be rejected before any verify: it would make the grind rate
    // Infinity, which serde_json serializes as JSON null.
    let (status, body) = post_json(app, "/run?track=zk", serde_json::json!({
        "nonce": "12345", "hardware": "hw", "prover_version": "x",
        "grind_elapsed_ms": 0, "proofs": [b64, b64]
    })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("grind_elapsed_ms"));
}

#[tokio::test]
async fn leaderboard_empty_initially() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let res = app
        .oneshot(Request::get("/leaderboard").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 0);
}

/// GET through the whole router: status, headers and body.
async fn get_raw(app: &axum::Router, path: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let (parts, body) = res.into_parts();
    let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
    (parts.status, parts.headers, bytes.to_vec())
}

/// Every `/assets/…` address written in `text`, without a full stop after it.
fn asset_paths(text: &str) -> Vec<String> {
    let end = |c: char| !(c.is_ascii_alphanumeric() || "/.-_".contains(c));
    text.match_indices("/assets/")
        .map(|(at, _)| text[at..].split(end).next().unwrap().trim_end_matches('.').to_owned())
        .collect()
}

#[tokio::test]
async fn pages_load_only_hashed_files_of_ours() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);

    let mut queue = Vec::new();
    for page in ["/", "/api"] {
        let (status, headers, body) = get_raw(&app, page).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(headers["content-type"], "text/html; charset=utf-8", "{page}");
        assert_eq!(headers["cache-control"], "no-cache", "{page}");
        // Search engines may list it: nothing says otherwise, here or in the page.
        assert!(!headers.contains_key("x-robots-tag"), "{page}");
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.starts_with("default-src 'none'; script-src 'self'; "), "{page}: {policy}");
        assert!(!policy.contains("unsafe") && !policy.contains("http"), "{page}: {policy}");
        let html = String::from_utf8(body).unwrap();
        // The policy refuses all three, so any would be dead on arrival.
        for inline in ["<style", "<script>", " style="] {
            assert!(!html.contains(inline), "{page}: {inline}");
        }
        assert!(!html.contains("robots"), "{page}");
        queue.extend(asset_paths(&html));
    }

    // Follow every address from the pages through the files they name.
    let mut seen = std::collections::BTreeMap::new();
    while let Some(path) = queue.pop() {
        if seen.contains_key(&path) {
            continue;
        }
        let (status, headers, body) = get_raw(&app, &path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(headers["cache-control"], "public, max-age=31536000, immutable", "{path}");
        assert!(!headers.contains_key("content-security-policy"), "{path}");
        // The name carries the hash of exactly what was served.
        let hash = blake3::hash(&body).to_hex();
        assert!(path.contains(&format!(".{}.", &hash[..16])), "{path}: {hash}");
        queue.extend(asset_paths(&String::from_utf8_lossy(&body)));
        seen.insert(path, headers["content-type"].to_str().unwrap().to_owned());
    }
    let mut types: Vec<&str> = seen.values().map(String::as_str).collect();
    types.sort_unstable();
    assert_eq!(
        types,
        [
            "font/woff2",
            "font/woff2",
            "image/png",
            "image/svg+xml",
            "text/css; charset=utf-8",
            "text/javascript; charset=utf-8",
            "text/javascript; charset=utf-8",
            "text/javascript; charset=utf-8",
            "text/plain; charset=utf-8",
        ],
        "{seen:?}"
    );

    // Anything else is a 404 that no cache keeps: a plain name, an old hash, a
    // way out of the list.
    for path in [
        "/assets/site.css",
        "/assets/site.0000000000000000.css",
        "/assets/nope.js",
        "/assets/..%2Findex.html",
    ] {
        let (status, headers, _) = get_raw(&app, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(headers["cache-control"], "no-store", "{path}");
    }
}

/// The pages were at `/next` and `/next/api` before they took over `/` and `/api`.
/// A link or a tab from then still gets there, and no cache keeps the way.
#[tokio::test]
async fn preview_addresses_lead_to_the_pages() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    for (path, to, title) in [
        ("/next", "/", "nockmark: nockchain mining benchmarks"),
        ("/next/api", "/api", "nockmark api"),
    ] {
        let (status, headers, _) = get_raw(&app, path).await;
        assert_eq!((status, &headers["location"]), (StatusCode::TEMPORARY_REDIRECT, &to.parse().unwrap()));
        let (status, _, body) = get_raw(&app, to).await;
        assert_eq!(status, StatusCode::OK, "{to}");
        assert_eq!(head(&String::from_utf8(body).unwrap())["title"], title, "{to}");
    }
}

/// What a page's head says: its title, then every named `<meta>` and `<link>`.
fn head(html: &str) -> std::collections::BTreeMap<String, String> {
    let title = between(html, "<title>", "</title>");
    assert_eq!(title.len(), 1, "one title: {title:?}");
    let mut head = std::collections::BTreeMap::from([("title".into(), title[0].to_owned())]);
    for (open, value) in [("<meta name=\"", "\" content=\""), ("<meta property=\"", "\" content=\""), ("<link rel=\"", "\" href=\"")] {
        for tag in between(html, open, "\">") {
            let (name, value) = tag.split_once(value).unwrap_or((tag, ""));
            if name != "modulepreload" {
                assert!(head.insert(name.into(), value.into()).is_none(), "two of {name}");
            }
        }
    }
    head
}

/// Seed one verified, ranked run a track on hardware called `hardware`: ZK run 1,
/// and AI run 2 after an older, unranked AI run 1.
async fn seed_runs_on(st: &nockmark_registry::http::AppState, hardware: &str) {
    let (k2, new) = (1_u64 << 30, NEW_ERA_MS);
    let pipelined = nockmark_registry::proving::Proving::Pipelined;
    let t = tock::zkv5::target_for_attempts(k2).unwrap();
    let mut zk = st.zk.lock().await;
    zk.record_challenge(71, new, t, k2).unwrap();
    let wins = vec![[1, 0, 0, 0, 0], [2, 0, 0, 0, 0]];
    zk.commit_run(71, hardware, "v", 500, wins, new + 124_015, pipelined).unwrap().unwrap();
    drop(zk);
    seed_ai_run(st).await;
    let mut ai = st.ai.lock().await;
    let peak = tock::aipow_peak::peak_target_for_attempts(1 << 32).unwrap();
    ai.record_challenge(72, new, None).unwrap();
    let statement = nockmark_registry::aipow::Statement::DensePeak;
    ai.commit_run(72, statement, hardware, "v", &peak, 500, vec![0, 1], new + 77_128, pipelined)
        .unwrap()
        .unwrap();
}

/// `/zk/1` and `/ai/2` are the home page with that run's own title, description and
/// address, and nothing else changed.
#[tokio::test]
async fn a_runs_address_opens_the_home_page_on_it() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    let hardware = "NVIDIA GeForce RTX 5090 32GB · host AMD EPYC 7663 56-Core Processor / 112c";
    seed_runs_on(&st, hardware).await;
    let app = nockmark_registry::http::router(st);
    let (_, home_headers, home) = get_raw(&app, "/").await;
    let home = String::from_utf8(home).unwrap();
    let about = |html: &str| {
        let (start, end) = (html.find("<title>").unwrap(), html.find("<link rel=\"icon\"").unwrap());
        format!("{}{}", &html[..start], &html[end..])
    };

    for (path, title, described) in [
        ("/zk/1", "RTX 5090, 17.3M hashes/s: nockmark zk run 1", "The verified rate of zk run 1, computed from 2 proofs "),
        ("/ai/2", "RTX 5090, 234T MAC/s: nockmark ai run 2", "The verified rate of ai run 2, computed from 2 proofs "),
    ] {
        let (status, headers, body) = get_raw(&app, path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        let but_length = |headers: &axum::http::HeaderMap| {
            let mut headers = headers.clone();
            headers.remove("content-length");
            headers
        };
        assert_eq!(but_length(&headers), but_length(&home_headers), "{path}");
        let html = String::from_utf8(body).unwrap();
        assert!(about(&html) == about(&home), "{path}: more than its title and the like differs");
        let head = head(&html);
        let address = format!("https://nockmark.xyz{path}");
        assert_eq!((&*head["title"], &*head["og:title"]), (title, title));
        assert_eq!((&head["canonical"], &head["og:url"]), (&address, &address));
        assert!(head["description"].starts_with(described), "{}", head["description"]);
        assert!(head["description"].ends_with(hardware), "{}", head["description"]);
        assert_eq!(head["description"], head["og:description"]);
    }

    // The JSON of a run stays where it was.
    let (status, headers, _) = get_raw(&app, "/runs/1?track=zk").await;
    assert_eq!((status, &headers["content-type"]), (StatusCode::OK, &"application/json".parse().unwrap()));
}

/// A number with no ranked run behind it, on that board, is a 404 page: one nobody
/// has, the other board's, an unranked run's, or one written another way.
#[tokio::test]
async fn an_address_without_a_run_is_a_404_page() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    seed_runs_on(&st, "hw").await;
    let app = nockmark_registry::http::router(st);
    let old = get_json(app.clone(), "/runs/1?track=ai").await;
    assert!(old.0 == StatusCode::OK && old.1["rank"].is_null(), "ai run 1 is there, unranked: {old:?}");
    for path in [
        "/zk/3", "/ai/3", "/zk/2", "/ai/1", "/zk/01", "/zk/+1", "/zk/-1", "/zk/1.0", "/zk/x", "/zk/%3Cb%3E",
        "/zk/18446744073709551617",
    ] {
        let (status, headers, body) = get_raw(&app, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(headers["content-type"], "text/html; charset=utf-8", "{path}");
        assert_eq!(headers["cache-control"], "no-cache", "{path}");
        assert!(headers.contains_key("content-security-policy"), "{path}");
        let html = String::from_utf8(body).unwrap();
        assert_eq!(head(&html)["title"], "nockmark: no run here", "{path}");
        assert!(!html.contains("canonical") && !html.contains("{about}"), "{path}");
        // Nor has it an image.
        let (status, headers, body) = get_raw(&app, &format!("{path}/share.png")).await;
        assert_eq!((status, &*body), (StatusCode::NOT_FOUND, &b"no such run"[..]), "{path}");
        assert_eq!(headers["cache-control"], "no-store", "{path}");
    }
    // There is no third board.
    assert_eq!(get_raw(&app, "/gpu/1").await.0, StatusCode::NOT_FOUND);
}

/// Hardware is whatever its sender typed. In a title or a description it is text:
/// it closes no tag or attribute, opens none, and can't turn the line around.
#[tokio::test]
async fn hardware_holding_html_stays_text_in_a_runs_page() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    let hardware = "</title><script src=/x></script>\"><img src=x onerror='a()'>&lt;\u{202e}{about}";
    seed_runs_on(&st, hardware).await;
    let app = nockmark_registry::http::router(st);
    let (_, _, home) = get_raw(&app, "/").await;
    let tags = |html: &str| html.matches('<').count();
    for path in ["/zk/1", "/ai/2"] {
        let (status, _, body) = get_raw(&app, path).await;
        let html = String::from_utf8(body).unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(tags(&html), tags(std::str::from_utf8(&home).unwrap()), "{path} has another tag");
        let escaped = "&lt;/title&gt;&lt;script src=/x&gt;&lt;/script&gt;&quot;&gt;&lt;img src=x \
                       onerror=&#39;a()&#39;&gt;&amp;lt;{about}";
        let head = head(&html);
        assert!(head["title"].starts_with(escaped), "{}", head["title"]);
        assert!(head["description"].ends_with(escaped), "{}", head["description"]);
        assert_eq!((&head["title"], &head["description"]), (&head["og:title"], &head["og:description"]));
        let alt = &head["og:image:alt"];
        assert!(alt.contains(&format!(", on {escaped}, ")) && alt == &head["twitter:image:alt"], "{alt}");
        assert_eq!(get_raw(&app, &format!("{path}/share.png")).await.0, StatusCode::OK);
    }
}

/// A page's share image, as its head has it: a preview needs its address in full, its
/// size, and the same for either kind of tag.
async fn share_image(app: &axum::Router, page: &str) -> (String, String) {
    let head = head(&String::from_utf8(get_raw(app, page).await.2).unwrap());
    assert_eq!(head["canonical"], format!("https://nockmark.xyz{page}"));
    assert_eq!(head["twitter:card"], "summary_large_image", "{page}");
    assert_eq!((&*head["og:image:width"], &*head["og:image:height"]), ("1200", "630"), "{page}");
    assert_eq!(head["og:image"], head["twitter:image"], "{page}");
    assert_eq!(head["og:image:alt"], head["twitter:image:alt"], "{page}");
    let image = head["og:image"].strip_prefix("https://nockmark.xyz").unwrap();
    (image.to_owned(), head["og:image:alt"].clone())
}

/// A run's page names an image of that run; the others share the site's.
#[tokio::test]
async fn pages_have_a_share_image() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    let hardware = "NVIDIA GeForce RTX 5090 32GB · host AMD EPYC 7663 56-Core Processor / 112c";
    seed_runs_on(&st, hardware).await;
    let app = nockmark_registry::http::router(st);
    let site = share_image(&app, "/").await;
    assert!(site.0.starts_with("/assets/share."), "{site:?}");
    assert_eq!(share_image(&app, "/api").await, site);
    let zk = share_image(&app, "/zk/1").await;
    let ai = share_image(&app, "/ai/2").await;
    let alt = |run| format!("A field of dots with 2 of them lit: {run}.");
    assert_eq!(zk, ("/zk/1/share.png".into(), alt("zk run 1, on RTX 5090, 17.3M hashes/s")));
    assert_eq!(ai, ("/ai/2/share.png".into(), alt("ai run 2, on RTX 5090, 234T MAC/s")));

    let mut drawn = Vec::new();
    for (path, cache) in [
        (site.0, "public, max-age=31536000, immutable"),
        (zk.0.clone(), "public, max-age=86400"),
        (ai.0, "public, max-age=86400"),
        // Kept from the first time.
        (zk.0, "public, max-age=86400"),
    ] {
        let (status, headers, png) = get_raw(&app, &path).await;
        assert_eq!((status, &headers["content-type"]), (StatusCode::OK, &"image/png".parse().unwrap()));
        assert_eq!(headers["cache-control"], cache, "{path}");
        assert!(png.starts_with(b"\x89PNG") && png.len() < 300_000, "{path}: {} bytes", png.len());
        let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        assert_eq!((side(16), side(20)), (1200, 630), "{path}");
        drawn.push(png);
    }
    assert!(drawn[1] != drawn[2] && drawn[1] == drawn[3]);
}

/// Winning numbers that can't be a count from 0 leave nothing to draw: the page says
/// so, and the site's image stands in.
#[tokio::test]
async fn a_run_without_a_field_has_the_sites_image() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    let k2 = 1_u64 << 30;
    let t = tock::zkv5::target_for_attempts(k2).unwrap();
    let mut zk = st.zk.lock().await;
    // Past four times the expected attempts, and past what one digit can hold.
    for (nonce, last) in [(71, [9 * k2, 0, 0, 0, 0]), (72, [2, 1, 0, 0, 0])] {
        zk.record_challenge(nonce, NEW_ERA_MS, t, k2).unwrap();
        let wins = vec![[1, 0, 0, 0, 0], last];
        let pipelined = nockmark_registry::proving::Proving::Pipelined;
        zk.commit_run(nonce, "hw", "v", 500, wins, NEW_ERA_MS + 124_015, pipelined).unwrap().unwrap();
    }
    drop(zk);
    let app = nockmark_registry::http::router(st);
    let site = share_image(&app, "/").await;
    for page in ["/zk/1", "/zk/2"] {
        assert_eq!(share_image(&app, page).await, site, "{page}");
        let (status, headers, _) = get_raw(&app, &format!("{page}/share.png")).await;
        assert_eq!((status, &headers["location"]), (StatusCode::TEMPORARY_REDIRECT, &site.0.parse().unwrap()));
        assert_eq!(headers["cache-control"], "no-store");
    }
}

/// The API page as written, cut at each `<section id="…">`.
fn api_sections() -> std::collections::BTreeMap<&'static str, &'static str> {
    include_str!("../static/api.html")
        .split("<section id=\"")
        .skip(1)
        .map(|s| s.split_once('"').unwrap())
        .collect()
}

/// The text between each `open` and the `close` after it.
fn between<'a>(text: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    text.split(open).skip(1).map(|s| s.split(close).next().unwrap()).collect()
}

/// The field names a piece of the page lists: the `<code>`s of its `<dt>`s.
fn listed(text: &str) -> std::collections::BTreeSet<String> {
    between(text, "<dt>", "</dt>")
        .into_iter()
        .flat_map(|dt| between(dt, "<code>", "</code>"))
        .map(str::to_owned)
        .collect()
}

fn keys(v: &serde_json::Value) -> std::collections::BTreeSet<String> {
    v.as_object().unwrap_or_else(|| panic!("not an object: {v}")).keys().cloned().collect()
}

/// Every address on the API page answers, and every answer has exactly the
/// fields the page lists for it: none made up, none left out.
#[tokio::test]
async fn api_page_lists_the_fields_the_server_answers_with() {
    use nockmark_registry::proving::Proving;
    let _guard = test_lock().lock().await;
    let page = api_sections();
    let st = state().await;
    let mut p = econ_seed();
    p.difficulty_observed_at = Some(1);
    p.difficulty_source = Some("https://example.test".into());
    p.difficulty_tip_timestamp = Some(1);
    p.block_reward_observed_at = Some(1);
    p.ai = Some(nockmark_registry::economics::AiDifficulty {
        mac_equiv_per_block: AI_ANCHOR_MAC_EQUIV_PER_BLOCK,
        target: Some("0".into()),
        source: "https://example.test".into(),
        observed_at: 1,
        tip_timestamp: Some(1),
    });
    p.price = Some(nockmark_registry::economics::NockPrice {
        usd: 0.01,
        source: "https://example.test".into(),
        observed_at: 1,
    });
    *st.econ.write().await = Some(p);
    // Run 1 of each track, and run 0 from before the tracks.
    seed_zk_run(&st, 31, NEW_ERA_MS, 4_000, Proving::Pipelined).await;
    seed_ai_run(&st).await;
    let old = st.kernel.lock().await.mint_challenge().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    st.kernel.lock().await.submit_run(old, "hw", "v", 2, 1).await.unwrap().unwrap();
    let app = nockmark_registry::http::router(st);

    // The two boards. A ZK row from before block 147,500 has a list of its own.
    let (now, before) = page["zk-runs"].split_once("<dl class=\"keys old\">").unwrap();
    let (_, zk) = get_json(app.clone(), "/leaderboard?track=zk").await;
    assert_eq!((&zk[0]["rules"], &zk[1]["rules"]), (&"anthropos".into(), &"pre-anthropos".into()));
    assert_eq!(listed(now), keys(&zk[0]));
    assert_eq!(listed(before), keys(&zk[1]));
    let (_, ai) = get_json(app.clone(), "/leaderboard?track=ai").await;
    assert_eq!(listed(page["ai-runs"]), keys(&ai[0]));
    let (_, untracked) = get_json(app.clone(), "/leaderboard").await;
    assert_eq!(untracked, zk, "without `track` the answer is the same");
    // One run: the same row, by track.
    for (path, row) in [("/runs/1?track=zk", &zk[0]), ("/runs/1?track=ai", &ai[0]), ("/runs/0", &zk[1])] {
        let (status, one) = get_json(app.clone(), path).await;
        assert_eq!((status, &one), (StatusCode::OK, row), "{path}");
    }
    let (status, none) = get_json(app.clone(), "/runs/99?track=zk").await;
    assert_eq!((status, none), (StatusCode::NOT_FOUND, serde_json::Value::Null));

    let (_, econ) = get_json(app.clone(), "/economics?zk_hashes_per_sec=1&mac_per_sec=1").await;
    assert_eq!(listed(page["economics"]), keys(&econ));
    let (_, retired) = get_json(app.clone(), "/economics?pps=1").await;
    assert!(page["economics"].contains("<code>pps_note</code>") && retired["pps_note"].is_string());
    for track in ["", "?track=zk", "?track=ai"] {
        let (_, history) = get_json(app.clone(), &format!("/economics/history{track}")).await;
        assert_eq!(listed(page["history"]), keys(&history), "{track}");
    }

    // The challenges. `params` is spelled out where it is described.
    let (_, zk) = post_json(app.clone(), "/challenge?track=zk", serde_json::json!({})).await;
    assert_eq!(listed(page["zk-challenge"]), keys(&zk));
    let (mut answered, mut params) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    for statement in ["dense", "canonical-moe", "dense-peak"] {
        let path = format!("/challenge?track=ai&attempts=4096&statement={statement}");
        let (status, ch) = post_json(app.clone(), &path, serde_json::json!({})).await;
        assert_eq!(status, StatusCode::OK, "{statement}: {ch}");
        assert!(page["ai-challenge"].contains(ch["nonce_rule"].as_str().unwrap()), "{statement}");
        answered.extend(keys(&ch));
        params.extend(keys(&ch["params"]));
    }
    assert_eq!(listed(page["ai-challenge"]), answered);
    let shape = page["ai-challenge"].split_once("<dt><code>params</code></dt>").unwrap().1;
    let shape = shape.split("</dd>").next().unwrap();
    for name in params {
        assert!(shape.contains(&format!("<code>{name}</code>")), "params.{name}");
    }
}

/// The API page's examples and the addresses in its headings, sent to the
/// router: each is one the server has.
#[tokio::test]
async fn api_page_examples_and_links_work() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    *st.econ.write().await = Some(econ_seed());
    seed_zk_run(&st, 31, NEW_ERA_MS, 4_000, nockmark_registry::proving::Proving::Pipelined).await;
    let app = nockmark_registry::http::router(st);
    let html = include_str!("../static/api.html").replace("&amp;", "&");

    let mut tried = std::collections::BTreeSet::new();
    for line in between(&html, "curl ", "</pre>") {
        let path = line.split("https://nockmark.xyz").nth(1).unwrap().trim_end_matches('\'');
        let status = if line.starts_with("-X POST") {
            post_json(app.clone(), path, serde_json::json!({})).await.0
        } else {
            get_raw(&app, path).await.0
        };
        assert_eq!(status, StatusCode::OK, "{line}");
        tried.insert(path.split(['?', '&']).next().unwrap().to_owned());
    }
    assert_eq!(tried.len(), 5, "{tried:?}");

    // Each address in the list at the top heads a section, and exists: a GET
    // answers 200, and a run with no body is refused by its handler.
    let listed = between(&html, "<li><a href=\"#", "</a>");
    assert_eq!(listed.len(), 9);
    for item in listed {
        let (id, address) = item.split_once("\"><i>").unwrap();
        let address = address.replace("</i>", "");
        assert!(html.contains(&format!("<section id=\"{id}\">\n    <h2>{address} <span>")), "{address}");
        let (method, path) = address.split_once(' ').unwrap();
        let path = path.replace(":id", "1?track=zk");
        if method == "GET" {
            assert_eq!(get_raw(&app, &path).await.0, StatusCode::OK, "{address}");
        } else {
            let (status, body) = post_json(app.clone(), &path, serde_json::json!({})).await;
            let refused = body["error"].as_str().is_some_and(|e| e.starts_with("bad submission body"));
            assert!(status == StatusCode::OK || refused, "{address}: {status} {body}");
        }
    }

    // Every link within the site, on each page, leads somewhere: not to an address
    // that only sends the reader on.
    for page in [
        include_str!("../static/index.html"),
        include_str!("../static/api.html"),
        include_str!("../static/404.html"),
    ] {
        for href in between(page, "href=\"", "\"") {
            let (path, id) = href.split_once('#').unwrap_or((href, ""));
            let target = if path.is_empty() {
                page.to_owned()
            } else if path.starts_with('/') && !path.starts_with("/assets/") {
                let (status, _, body) = get_raw(&app, path).await;
                assert_eq!(status, StatusCode::OK, "{href}");
                String::from_utf8(body).unwrap()
            } else {
                continue;
            };
            assert!(id.is_empty() || target.contains(&format!("id=\"{id}\"")), "{href}");
        }
    }
}

/// A run is refused without any field the API page asks for, unless the page
/// calls it optional, and taken as far as its challenge with just those.
#[tokio::test]
async fn api_page_lists_the_fields_a_run_needs() {
    let _guard = test_lock().lock().await;
    let page = api_sections();
    let mut st = state().await;
    // More POSTs than one address may send in a minute.
    st.limiter = std::sync::Arc::new(nockmark_registry::ratelimit::RateLimiter::new(
        100,
        std::time::Duration::from_secs(60),
    ));
    let app = nockmark_registry::http::router(st);
    let win = |n: u64| serde_json::json!({ "extranonce": n, "cert_b64": "" });
    let wins: Vec<_> = (0..nockmark_registry::aipow::k_from_env()).map(win).collect();
    for (id, path, body) in [
        ("zk-run", "/run?track=zk", serde_json::json!({
            "nonce": "1", "hardware": "hw", "prover_version": "v", "grind_elapsed_ms": 1,
            "proving": "serial", "proofs": ["", ""],
        })),
        ("ai-run", "/run?track=ai", serde_json::json!({
            "nonce": "1", "hardware": "hw", "prover_version": "v", "grind_elapsed_ms": 1,
            "proving": "serial", "statement": "dense", "wins": wins,
        })),
    ] {
        assert_eq!(listed(page[id]), keys(&body), "{path}");
        for name in keys(&body) {
            let mut less = body.clone();
            less.as_object_mut().unwrap().remove(&name);
            let (status, answer) = post_json(app.clone(), path, less).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            let optional = page[id].contains(&format!("<code>{name}</code></dt><dd>optional: "));
            let expected = if optional { "unknown-nonce".into() } else { format!("missing field `{name}`") };
            assert!(answer["error"].as_str().unwrap().contains(&expected), "{path} {name}: {answer}");
        }
    }
}

/// The limits and names the API page quotes are the ones in the code.
#[test]
fn api_page_quotes_the_limits_in_the_code() {
    use nockmark_registry::{aipow, aipow_moe, economics, http, proving, zkv5};
    use tock::{aipow as ai, aipow_moe as moe, aipow_peak as peak, zkv5 as zk};
    let page = api_sections();
    let pow2 = |n: u64| {
        assert!(n.is_power_of_two(), "{n}");
        let digits = n.ilog2().to_string();
        let sup = |c: char| "⁰¹²³⁴⁵⁶⁷⁸⁹".chars().nth(c.to_digit(10).unwrap() as usize).unwrap();
        format!("2{}", digits.chars().map(sup).collect::<String>())
    };
    let commas = |n: u64| {
        let s = n.to_string();
        let cut = |(i, c): (usize, char)| if i > 0 && (s.len() - i) % 3 == 0 { vec![',', c] } else { vec![c] };
        s.chars().enumerate().flat_map(cut).collect::<String>()
    };
    let kib = |bytes: usize| format!("{} KiB", bytes / 1024);
    // One cell of the table of statements.
    let cell = |statement: &str, text: String| format!("data-label=\"{statement}\">{text}");
    let shape = |p: &ai_pow::params::MatmulParams| {
        format!("{} × {} × {}", commas(p.m.into()), commas(p.k.into()), commas(p.n.into()))
    };
    let tiers = |lo, hi| format!("{} to {}", pow2(lo), pow2(hi));
    let hour = 3_600_000;
    assert_eq!((zkv5::ZK_V5_WINDOW_MS, aipow::AI_WINDOW_MS), (hour, hour));
    assert_eq!(http::BODY_LIMIT, 4 << 20);
    assert_eq!(proving::PIPELINED_CLIENT_SINCE_MS, 1_794_528_000_000); // 2026-11-13 00:00 UTC
    assert_eq!(aipow::AI_SUBMISSION_BLOB_MAX, aipow_moe::AI_MOE_SUBMISSION_BLOB_MAX);
    assert_eq!(economics::MINER_SHARE, 0.8);

    for (id, quoted) in [
        ("zk-runs", vec!["13 November 2026, 00:00 UTC".into()]),
        ("ai-runs", vec![format!("÷ {}", commas(economics::MAC_EQUIV_PER_ZK_ATTEMPT as u64))]),
        ("economics", vec![
            format!("<dd>{}, the ideal", economics::block_time_secs()),
            format!("<dd>{}, the ideal", economics::ai_block_time_secs()),
            commas(economics::MAC_EQUIV_PER_ZK_ATTEMPT as u64),
            "80%".into(),
        ]),
        ("zk-challenge", vec![
            "lasts 1 hour".into(),
            format!("from {}", tiers(zk::ZK_ATTEMPTS_MIN, zk::ZK_ATTEMPTS_MAX)),
            format!("is {} if left out", pow2(zk::ZK_ATTEMPTS_DEFAULT)),
            zk::ZK_V5_COMMITMENT_RULE.into(),
            zk::ZK_V5_NONCE_RULE.into(),
            String::from_utf8(zk::ZK_V5_CHALLENGE_DOMAIN.into()).unwrap(),
            format!("<dd>{} and {}</dd>", zk::ZK_V5_POW_LEN, zk::ZK_V5_PROOF_VERSION),
        ]),
        ("zk-run", vec![kib(zkv5::ZK_PROOF_JAM_MAX), format!("length {}", zk::ZK_V5_POW_LEN)]),
        ("ai-challenge", vec![
            String::from_utf8(aipow::AI_CHALLENGE_DOMAIN.into()).unwrap(),
            cell("dense", shape(&ai::AI_PARAMS)),
            cell("canonical-moe", shape(&moe::AI_MOE_PARAMS)),
            cell("dense-peak", shape(&peak::AI_PEAK_PARAMS)),
            cell("dense", format!("{}, {1} × {1}<", ai::AI_PARAMS.noise_rank, ai::AI_PARAMS.tile)),
            cell("canonical-moe", format!("{}, {1} × {1}<", moe::AI_MOE_PARAMS.noise_rank, moe::AI_MOE_PARAMS.tile)),
            cell("dense-peak", format!("{}, {1} × {1}<", peak::AI_PEAK_PARAMS.noise_rank, peak::AI_PEAK_PARAMS.tile)),
            cell("canonical-moe", format!("hw {}, e {}, top_k {}", moe::AI_MOE_HW, moe::AI_MOE_E, moe::AI_MOE_TOP_K)),
            cell("dense", ai::AI_NONCE_RULE.into()),
            cell("canonical-moe", moe::AI_MOE_NONCE_RULE.into()),
            cell("dense-peak", peak::AI_PEAK_NONCE_RULE.into()),
            cell("dense-peak", format!("extranonce × {} + tile, where tile = row × {} + column",
                pow2(peak::PEAK_TICKETS_PER_EXTRANONCE), commas(peak::PEAK_TILE_COLS))),
            cell("canonical-moe", format!("jackpot ≤ target × {}<", pow2(moe::MAC_EQUIV_PER_MOE_ATTEMPT as u64))),
            cell("dense-peak", format!("jackpot ≤ target × {}<", pow2(peak::MAC_EQUIV_PER_PEAK_ATTEMPT as u64))),
            cell("dense", format!("{} MAC", pow2(ai::MAC_EQUIV_PER_ATTEMPT as u64))),
            cell("canonical-moe", format!("{} MAC", pow2(moe::MAC_EQUIV_PER_MOE_ATTEMPT as u64))),
            cell("dense-peak", format!("{} MAC", pow2(peak::MAC_EQUIV_PER_PEAK_ATTEMPT as u64))),
            cell("dense", tiers(ai::AI_ATTEMPTS_MIN, ai::AI_ATTEMPTS_MAX)),
            cell("canonical-moe", tiers(ai::AI_ATTEMPTS_MIN, ai::AI_ATTEMPTS_MAX)),
            cell("dense-peak", tiers(peak::AI_PEAK_ATTEMPTS_MIN, peak::AI_PEAK_ATTEMPTS_MAX)),
            cell("dense", "1 hour".into()),
            cell("canonical-moe", "1 hour".into()),
            cell("dense-peak", format!("{} hours", peak::AI_PEAK_WINDOW_MS / hour)),
        ]),
        ("ai-run", vec![
            format!("{} at most", kib(aipow::AI_SUBMISSION_BLOB_MAX)),
            format!("{} for <code>dense-peak</code>", kib(peak::AI_PEAK_SUBMISSION_BLOB_MAX)),
        ]),
        ("errors", vec!["over 4 MiB".into()]),
    ] {
        // As a reader sees it: the source breaks its lines anywhere.
        let text = page[id].split_whitespace().collect::<Vec<_>>().join(" ");
        for q in quoted {
            assert!(text.contains(&q), "{id}: {q}");
        }
    }
}

#[tokio::test]
async fn pre_anthropos_rows_sort_by_proofs_per_sec_desc_unranked() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    let app = nockmark_registry::http::router(st.clone());

    // Mint two real nonces via the kernel (submit_run requires a known
    // nonce), then poke submit_run directly on the same kernel handle.
    // This bypasses proof verification (legitimately, for this READ-path
    // test) and lets us control elapsed_ms precisely to assert ordering.
    // Windows are real (enforced by the kernel now): each run's claimed
    // elapsed_ms must fit inside its own mint→submit window, with a >=3x
    // margin so scheduling jitter can't flip a claim into rejection.
    // slow-hw: ~2400 ms window / 800 ms claim; fast-hw: ~600 ms window /
    // 200 ms claim. fast-hw ranks first under both client-pps and
    // server-window ranking (Task 2 flips the ranked source; this
    // scenario survives it), and the 1800 ms gap between the two windows
    // keeps the ordering robust under load.
    let nonce_slow = st.kernel.lock().await.mint_challenge().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(2_400)).await;
    st.kernel
        .lock()
        .await
        .submit_run(nonce_slow, "slow-hw", "v", 2, 800)
        .await
        .unwrap()
        .unwrap();

    let nonce_fast = st.kernel.lock().await.mint_challenge().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    st.kernel
        .lock()
        .await
        .submit_run(nonce_fast, "fast-hw", "v", 2, 200)
        .await
        .unwrap()
        .unwrap();

    let res = app
        .oneshot(Request::get("/leaderboard").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let rows = v.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    // Ranked by the SERVER-WINDOW rate (the trustless number), not the
    // client-reported elapsed_ms.
    assert_eq!(rows[0]["hardware"].as_str().unwrap(), "fast-hw");
    assert_eq!(rows[1]["hardware"].as_str().unwrap(), "slow-hw");
    for row in rows {
        let window = row["server_window_ms"].as_u64().unwrap();
        assert!(window >= 300, "window {window} ms implausibly small");
        let pps = row["proofs_per_sec"].as_f64().unwrap();
        let expect = 2.0 / (window as f64 / 1000.0);
        assert!(
            (pps - expect).abs() <= 0.05 * expect,
            "proofs_per_sec {pps} not derived from server window {window} ms"
        );
        // Client claims are faster than the window here, so the
        // self-reported rate must exceed the ranked rate.
        assert!(row["self_reported_pps"].as_f64().unwrap() > pps);
        // Pre-Anthropos rows are listed, never ranked.
        assert!(row["rank"].is_null(), "{row}");
    }
}

#[tokio::test]
async fn run_by_id_not_found() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let res = app
        .oneshot(Request::get("/runs/999").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn challenge_is_rate_limited_per_ip() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    // Limit is 10/min/IP on POST /challenge and POST /run. The rate-limit
    // key is the LAST XFF entry (the proxy-appended true client IP); a
    // different spoofed FIRST entry each request must not mint a fresh
    // bucket as long as the trusted last entry stays the same.
    for i in 0..10 {
        let res = app.clone()
            .oneshot(Request::post("/challenge?track=zk")
                .header("x-forwarded-for", format!("10.0.0.{i}, 203.0.113.7"))
                .body(Body::empty()).unwrap())
            .await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "request {i} should pass");
    }
    let res = app.clone()
        .oneshot(Request::post("/challenge?track=zk")
            .header("x-forwarded-for", "10.0.0.99, 203.0.113.7")
            .body(Body::empty()).unwrap())
        .await.unwrap();
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    // A different IP (different LAST entry) is unaffected.
    let res = app
        .oneshot(Request::post("/challenge?track=zk")
            .header("x-forwarded-for", "10.0.0.1, 203.0.113.8")
            .body(Body::empty()).unwrap())
        .await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn run_rejects_oversized_body() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let res = app.oneshot(Request::post("/run")
        .header("content-type", "application/json")
        .body(Body::from(vec![b'x'; 5 * 1024 * 1024])).unwrap())
        .await.unwrap();
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn run_rejects_overlong_strings() {
    use base64::Engine;
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let b64 = base64::engine::general_purpose::STANDARD.encode(GOOD);
    let (status, body) = post_json(app.clone(), "/run?track=zk", serde_json::json!({
        "nonce": "12345", "hardware": "h".repeat(129), "prover_version": "x",
        "grind_elapsed_ms": 1, "proofs": [b64.clone(), b64.clone()]
    })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("hardware"));
    let (status, body) = post_json(app, "/run?track=zk", serde_json::json!({
        "nonce": "12345", "hardware": "hw", "prover_version": "p".repeat(65),
        "grind_elapsed_ms": 1, "proofs": [b64.clone(), b64]
    })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap().contains("prover_version"));
}

#[tokio::test]
async fn default_k_is_sixteen_and_test_states_override_it() {
    let _guard = test_lock().lock().await;
    assert_eq!(nockmark_registry::http::K_DEFAULT, 16);
    // state() boots with k=2 so the 116 KB fixture pairs keep working.
    let app = nockmark_registry::http::router(state().await);
    let res = app
        .oneshot(Request::post("/challenge?track=zk").body(Body::empty()).unwrap())
        .await.unwrap();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["k"], 2);
}

/// `?attempts=` on the AI challenge: the granted tier is echoed, the target it
/// derives is the statement's own, clamping is visible, and — the property that
/// matters most for an already-deployed API — omitting the parameter reproduces
/// the previous response exactly.
#[tokio::test]
async fn ai_challenge_difficulty_tiers() {
    use nockmark_registry::aipow::Statement;
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);

    let mint = |path: String| {
        let app = app.clone();
        async move {
            let res = app
                .oneshot(Request::post(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            (status, v)
        }
    };

    // --- Backward compatibility: no `attempts` means no change, at all. ---
    let (status, plain) = mint("/challenge?track=ai".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        plain["target"].as_str().unwrap(),
        tock::aipow::hex32(&nockmark_registry::aipow::default_target()),
        "an untiered challenge still carries the instance's configured target"
    );
    let mut keys: Vec<&String> = plain.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "challenge",
            "k",
            "nonce",
            "nonce_rule",
            "params",
            "statement",
            "target"
        ],
        "an untiered response must carry no new keys — not even an echoed tier"
    );

    // --- A requested tier: echoed, and the target realizes it exactly. ---
    let (status, tiered) = mint("/challenge?track=ai&attempts=1048576".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tiered["attempts"], 1_048_576u64);
    let target = tock::aipow::parse_hex32(tiered["target"].as_str().unwrap()).unwrap();
    assert_eq!(
        Statement::Dense.expected_attempts_per_win(&target),
        1_048_576.0
    );
    assert_eq!(target, Statement::Dense.target_for_attempts(1 << 20).unwrap());
    assert_ne!(
        tiered["target"], plain["target"],
        "a tier must actually move the target"
    );

    // --- Clamping at both ends is granted, not refused, and is visible. ---
    let (status, floor) = mint("/challenge?track=ai&attempts=1".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(floor["attempts"], tock::aipow::AI_ATTEMPTS_MIN);
    let (status, ceiling) = mint("/challenge?track=ai&attempts=99999999999999".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ceiling["attempts"], tock::aipow::AI_ATTEMPTS_MAX);
    // …as is the rounding to the nearest power of two.
    let (_, rounded) = mint("/challenge?track=ai&attempts=5000".into()).await;
    assert_eq!(rounded["attempts"], 4096u64, "5000 rounds down to 2^12");

    // --- The same tier is a DIFFERENT target on the canonical-MoE statement,
    //     because that statement compares the jackpot against target · F. ---
    let (status, moe) = mint("/challenge?track=ai&statement=canonical-moe&attempts=1048576".into())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(moe["attempts"], 1_048_576u64);
    let moe_target = tock::aipow::parse_hex32(moe["target"].as_str().unwrap()).unwrap();
    assert_eq!(
        Statement::CanonicalMoe.expected_attempts_per_win(&moe_target),
        1_048_576.0
    );
    assert_ne!(
        moe_target, target,
        "one tier, two statements, two targets — off by exactly F"
    );

    // --- A malformed tier is rejected outright, before a nonce is minted. ---
    let (status, err) = mint("/challenge?track=ai&attempts=lots".into()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(err["error"].as_str().unwrap().contains("attempts"), "{err}");

    // --- The ZK v5 track has tiers of its own, in Tip5 hashes, with its
    //     own ceiling; an untracked mint is the retired %3 path.
    let (status, zk) = mint("/challenge?track=zk&attempts=99999999999999".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(zk["attempts"], tock::zkv5::ZK_ATTEMPTS_MAX);
    let (status, _) = mint("/challenge?attempts=1048576".into()).await;
    assert_eq!(status, StatusCode::GONE);
}

#[tokio::test]
async fn economics_unconfigured_returns_503() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let res = app
        .oneshot(Request::get("/economics").body(Body::empty()).unwrap())
        .await.unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
}

/// The Logos AI ASERT anchor, `T_ai = 2^192` — `2^64` MAC-equivalents per
/// block. Used as the stand-in AI difficulty here because mainnet has not
/// yet produced an AI-PoW tip to read one from.
const AI_ANCHOR_MAC_EQUIV_PER_BLOCK: f64 = 18_446_744_073_709_551_616.0; // 2^64

/// `/economics/history` gives each track's readings out of the one file, and
/// without a track the same answer, byte for byte, as before it took one.
#[tokio::test]
async fn economics_history_gives_each_track_its_own_readings() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    let file = st.econ_history_path();
    let app = nockmark_registry::http::router(st);
    let answer = |query: &'static str| {
        let app = app.clone();
        async move {
            let (status, _, body) = get_raw(&app, &format!("/economics/history{query}")).await;
            (status, String::from_utf8(body).unwrap())
        }
    };
    let ok = |body: String| (StatusCode::OK, body);

    // No file yet, then an empty one.
    for made in [false, true] {
        if made {
            std::fs::write(&file, "").unwrap();
        }
        for query in ["", "?track=zk", "?track=ai"] {
            let empty = ok(r#"{"hours":168,"points":[]}"#.into());
            assert_eq!(answer(query).await, empty, "{query}, file: {made}");
        }
    }

    // As the refresh loop writes them, with a torn line and a time that has only
    // one of the two. The first pair is older than a week.
    let now = nockmark_registry::economics::unix_now();
    let [old, a, b, c] = [200 * 3600, 7200, 1200, 600].map(|ago| now - ago);
    std::fs::write(&file, format!(
        "{{\"difficulty\":80000000000000.5,\"t\":{old}}}\n{{\"ai_difficulty\":7e+21,\"t\":{old}}}\n\
         {{\"difficulty\":83000000000000.5,\"t\":{a}}}\n{{\"ai_difficulty\":7.5e+21,\"t\":{a}}}\n\
         {{\"difficulty\":84000000000000.5,\"t\":{b}}}\n{{\"ai_diff\n\
         {{\"ai_difficulty\":7.25e+21,\"t\":{c}}}\n",
    )).unwrap();
    let zk = format!(r#"[{a},83000000000000.5],[{b},84000000000000.5]"#);
    let ai = format!(r#"[{a},7.5e+21],[{c},7.25e+21]"#);
    let week = |points: &str| ok(format!(r#"{{"hours":168,"points":[{points}]}}"#));
    assert_eq!(answer("").await, week(&zk));
    assert_eq!(answer("?track=zk").await, week(&zk));
    assert_eq!(answer("?track=ai").await, week(&ai));
    // `hours` goes with either.
    let longer = |first: &str, rest: &str| ok(format!(r#"{{"hours":240,"points":[[{old},{first}],{rest}]}}"#));
    assert_eq!(answer("?hours=240").await, longer("80000000000000.5", &zk));
    assert_eq!(answer("?track=ai&hours=240").await, longer("7e+21", &ai));

    let (status, body) = answer("?track=gpu").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, r#"{"error":"unknown track \"gpu\" (expected \"zk\" or \"ai\")"}"#);
}

fn econ_seed() -> nockmark_registry::economics::EconParams {
    nockmark_registry::economics::EconParams::seed(6_000.0, 1_228.8)
}

async fn get_json(app: axum::Router, path: &str) -> (StatusCode, serde_json::Value) {
    let res = app
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 8 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// Put one verified AI run on the board without proving anything: the store
/// is the board's only source, and its write path is what a real submission
/// reaches after verification anyway.
async fn seed_ai_run(st: &nockmark_registry::http::AppState) {
    let mut ai = st.ai.lock().await;
    ai.record_challenge(4242, 1_000_000, None).unwrap();
    ai.commit_run(
        4242,
        nockmark_registry::aipow::Statement::Dense,
        "test-gpu",
        "v",
        &nockmark_registry::aipow::default_target(),
        2_000,
        vec![0, 1],
        1_004_000, // a 4 s server window
        nockmark_registry::proving::Proving::Serial,
    )
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn economics_estimates_and_annotates_the_board() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    *st.econ.write().await = Some(econ_seed());
    let app = nockmark_registry::http::router(st.clone());

    // /economics?zk_hashes_per_sec= computes the ZK estimate: since
    // Anthropos a ZK attempt is a Tip5 hash, and difficulty counts hashes.
    let (status, v) = get_json(app.clone(), "/economics?zk_hashes_per_sec=10").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["difficulty"], 6_000.0);
    let est = v["est_nock_per_day"].as_f64().unwrap();
    assert!((est - 10.0 * 86_400.0 / 6_000.0 * 1_228.8).abs() < 1e-6);
    // The retired ?pps= is answered with why, never with a number.
    let (_, v) = get_json(app.clone(), "/economics?pps=0.2191").await;
    assert!(v["pps_note"].as_str().unwrap().contains("Tip5 hash"));
    assert!(v.get("est_nock_per_day").is_none(), "{v}");

    // ZK board rows carry NO estimate, even with economics configured: they
    // are complete proofs/sec, and difficulty counts hashes.
    let nonce = st.kernel.lock().await.mint_challenge().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    st.kernel.lock().await
        .submit_run(nonce, "hw", "v", 2, 400).await.unwrap().unwrap();
    let (_, v) = get_json(app.clone(), "/leaderboard").await;

    // Pinned as an exact key set, so an earnings field cannot drift back onto
    // the proofs/sec path by accident.
    let mut keys: Vec<&str> = v[0].as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "elapsed_ms",
            "hardware",
            "id",
            "issued_at",
            "k",
            "nonce",
            "proofs_per_sec",
            "prover_version",
            "rank",
            "rules",
            "self_reported_pps",
            "server_window_ms",
            "submitted_at",
        ]
    );
    // Every %3 row measures complete proofs/sec: the pre-Anthropos unit.
    assert_eq!(v[0]["rules"], "pre-anthropos");
    // …and /economics says why, in words.
    let (_, e) = get_json(app.clone(), "/economics").await;
    assert!(e["notes"]["zk_board"].as_str().unwrap().contains("147,500"));

    // A v5 row IS priced: Tip5 hashes/s over a difficulty in Tip5 hashes, from
    // the ranked rate it prints.
    {
        let mut zk = st.zk.lock().await;
        let t = tock::zkv5::target_for_attempts(1 << 20).unwrap();
        zk.record_challenge(7, 1_000_000, t, 1 << 20).unwrap();
        zk.commit_run(
            7,
            "test-gpu",
            "v",
            2_000,
            vec![[1, 0, 0, 0, 0], [2, 0, 0, 0, 0]],
            1_004_000,
            nockmark_registry::proving::Proving::Serial,
        )
            .unwrap()
            .unwrap();
    }
    let (_, v) = get_json(app, "/leaderboard?track=zk").await;
    assert_eq!(v[0]["rules"], "anthropos");
    let hps = v[0]["verified_zk_hashes_per_sec_lb"].as_f64().unwrap();
    assert_eq!(
        hps,
        nockmark_registry::economics::signif4(2.0 * 1_048_576.0 / 4.0),
        "2 wins at 2^20 in a 4 s window, published to 4 significant figures"
    );
    assert_eq!(
        v[0]["est_nock_per_day"].as_f64().unwrap(),
        nockmark_registry::economics::signif4(hps * 86_400.0 / 6_000.0 * 1_228.8)
    );
    assert!(v[1].get("est_nock_per_day").is_none(), "the %3 row stays unpriced");
}

/// The AI board ranks only rows verified under the current rules; earlier
/// rows stay listed after them, unranked, however fast.
#[tokio::test]
async fn ai_board_ranks_only_current_rules_rows() {
    let _guard = test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    // A pre-ed1edfcc row (no `rules` field, so `legacy` on replay) with a
    // 1 s window: faster than the Hardened row seeded below.
    let legacy = serde_json::json!({
        "ev": "run", "id": 1, "nonce": 11, "hardware": "legacy-gpu", "prover_version": "c8d6b13e",
        "k": 2, "target": tock::aipow::hex32(&nockmark_registry::aipow::default_target()),
        "grind_elapsed_ms": 500, "win_extranonces": [0, 1],
        "issued_at_ms": 1_000_000, "submitted_at_ms": 1_001_000,
    });
    std::fs::write(
        nockmark_registry::aipow::AiStore::path_in(dir.path()),
        format!("{legacy}\n"),
    )
    .unwrap();
    let st = state_in(dir).await;
    seed_ai_run(&st).await; // Hardened, 4 s window
    let app = nockmark_registry::http::router(st);
    let (_, ai) = get_json(app.clone(), "/leaderboard?track=ai").await;
    let rows = ai.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0]["rules"].as_str(), rows[0]["rank"].as_u64()), (Some("hardened"), Some(1)));
    assert_eq!((rows[1]["rules"].as_str(), rows[1]["rank"].is_null()), (Some("legacy"), true));
    assert_eq!(rows[1]["proving"], "serial", "a line from before the field replays as serial");
    assert!(
        rows[1]["verified_mac_per_sec_lb"].as_f64() > rows[0]["verified_mac_per_sec_lb"].as_f64(),
        "the legacy row is faster and still sits below, unranked"
    );
    let (_, one) = get_json(app, "/runs/2?track=ai").await;
    assert_eq!(one["rank"].as_u64(), Some(1), "/runs carries the board rank");
}

/// USD appears on the AI board exactly when a price has been observed, and is
/// always the published NOCK/day times the published price — one
/// multiplication a reader can check against the two numbers beside it.
#[tokio::test]
async fn usd_is_omitted_without_a_price_and_derived_from_nock_with_one() {
    use nockmark_registry::economics::{signif4, AiDifficulty, NockPrice};

    let _guard = test_lock().lock().await;
    let st = state().await;
    // A fully-observed instance: ZK difficulty, AI difficulty, and a price.
    {
        let mut econ = st.econ.write().await;
        let p = econ.insert(econ_seed());
        p.ai = Some(AiDifficulty {
            mac_equiv_per_block: AI_ANCHOR_MAC_EQUIV_PER_BLOCK,
            target: Some("6277101735386680763835789423207666416102355444464034512896".into()),
            source: "test".into(),
            observed_at: 1_700_000_000,
            tip_timestamp: None,
        });
        p.price = Some(NockPrice {
            usd: 0.02,
            source: "https://example.test/price".into(),
            observed_at: 1_700_000_100,
        });
    }
    seed_ai_run(&st).await;
    let nonce = st.kernel.lock().await.mint_challenge().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    st.kernel.lock().await
        .submit_run(nonce, "hw", "v", 2, 400).await.unwrap().unwrap();
    let app = nockmark_registry::http::router(st.clone());

    // The ZK board stays unpriced whatever the price feed says.
    let (_, zk) = get_json(app.clone(), "/leaderboard").await;
    assert!(zk[0].get("est_nock_per_day").is_none(), "{}", zk[0]);
    assert!(zk[0].get("est_usd_per_day").is_none(), "{}", zk[0]);

    let (_, ai) = get_json(app.clone(), "/leaderboard?track=ai").await;
    let mac = ai[0]["verified_mac_per_sec_lb"].as_f64().unwrap();
    let ai_nock = ai[0]["est_nock_per_day"].as_f64().unwrap();
    let expect = signif4(mac * 86_400.0 / AI_ANCHOR_MAC_EQUIV_PER_BLOCK * 1_228.8);
    assert_eq!(ai_nock, expect, "AI row: {mac} MAC/s");
    assert_eq!(ai[0]["est_usd_per_day"].as_f64().unwrap(), signif4(ai_nock * 0.02));

    // Drop the price: every USD figure vanishes from the board and from
    // /economics, while every NOCK figure stays exactly where it was.
    st.econ.write().await.as_mut().unwrap().price = None;
    let (_, ai) = get_json(app.clone(), "/leaderboard?track=ai").await;
    assert_eq!(ai[0]["est_nock_per_day"].as_f64().unwrap(), ai_nock);
    assert!(ai[0].get("est_usd_per_day").is_none(), "{}", ai[0]);
    let (_, e) = get_json(app, "/economics?zk_hashes_per_sec=1e9&mac_per_sec=1e11").await;
    assert!(e.get("nock_usd").is_none());
    assert!(e.get("est_usd_per_day").is_none());
    assert!(e.get("est_ai_usd_per_day").is_none());
}

/// Before an `ai-pow` tip has ever been seen there is no AI earnings figure
/// at all — not a zero, and not one quietly derived from ZK difficulty.
#[tokio::test]
async fn ai_earnings_are_omitted_until_an_ai_tip_is_observed() {
    let _guard = test_lock().lock().await;
    let st = state().await;
    *st.econ.write().await = Some(econ_seed()); // ZK only, as every instance boots
    seed_ai_run(&st).await;
    let app = nockmark_registry::http::router(st.clone());

    let (_, ai) = get_json(app.clone(), "/leaderboard?track=ai").await;
    // The measured rate is still published — the measurement never depended
    // on the chain. Only the money does.
    assert!(ai[0]["verified_mac_per_sec_lb"].as_f64().unwrap() > 0.0);
    assert!(ai[0].get("est_nock_per_day").is_none(), "{}", ai[0]);
    assert!(ai[0].get("est_usd_per_day").is_none(), "{}", ai[0]);

    let (_, e) = get_json(app.clone(), "/economics?mac_per_sec=1e11").await;
    assert_eq!(e["mac_per_sec"], 1e11, "the question is echoed…");
    assert!(e.get("est_ai_nock_per_day").is_none(), "…but not answered");
    assert!(e.get("ai_difficulty_mac_equiv_per_block").is_none());
    assert!(e.get("ai_target").is_none());
    // The ZK side is entirely unaffected by the AI side being unknown.
    let (_, e) = get_json(app, "/economics?zk_hashes_per_sec=1.8e7").await;
    assert!(e["est_nock_per_day"].as_f64().unwrap() > 0.0);
}

/// `/economics` publishes every input behind every figure, each with the time
/// it was observed, so a reader can recompute the lot without trusting us.
#[tokio::test]
async fn economics_publishes_every_input_needed_to_recompute() {
    use nockmark_registry::economics::{signif4, AiDifficulty, NockPrice};

    let _guard = test_lock().lock().await;
    let st = state().await;
    let now = nockmark_registry::economics::unix_now();
    {
        let mut econ = st.econ.write().await;
        let p = econ.insert(econ_seed());
        p.difficulty_observed_at = Some(now - 60);
        p.ai = Some(AiDifficulty {
            mac_equiv_per_block: AI_ANCHOR_MAC_EQUIV_PER_BLOCK,
            target: Some("6277101735386680763835789423207666416102355444464034512896".into()),
            source: "https://nockblocks.example/rpc/v1".into(),
            observed_at: now - 86_400, // an AI tip a day old, as an RPC-only source can leave it
            tip_timestamp: Some(now - 86_500),
        });
        p.price = Some(NockPrice {
            usd: 0.02189269,
            source: nockmark_registry::economics::DEFAULT_PRICE_URL.into(),
            observed_at: now - 30,
        });
    }
    let app = nockmark_registry::http::router(st.clone());
    let (status, v) = get_json(app, "/economics?zk_hashes_per_sec=1.8e7&mac_per_sec=1.439e11").await;
    assert_eq!(status, StatusCode::OK);

    // Both difficulties, each with its own observation time and age — the
    // AI one visibly a day behind the ZK one.
    assert_eq!(v["difficulty"], 6_000.0);
    assert_eq!(v["difficulty_observed_at"], now - 60);
    assert!((59..=120).contains(&v["difficulty_age_secs"].as_u64().unwrap()));
    assert_eq!(v["ai_difficulty_mac_equiv_per_block"], AI_ANCHOR_MAC_EQUIV_PER_BLOCK);
    assert_eq!(
        v["ai_target"],
        "6277101735386680763835789423207666416102355444464034512896"
    );
    assert!(v["ai_difficulty_age_secs"].as_u64().unwrap() >= 86_400);
    assert_eq!(v["ai_difficulty_source"], "https://nockblocks.example/rpc/v1");
    // Still the env seed: no source and no reward observation to claim.
    assert!(v.get("difficulty_source").is_none());
    assert!(v.get("block_reward_observed_at").is_none());

    // The raw AI target recomputes the AI difficulty: 2^256/(2^192+1) = 2^64.
    let t: f64 = v["ai_target"].as_str().unwrap().parse().unwrap();
    let recomputed = 2f64.powi(256) / (t + 1.0);
    assert_eq!(recomputed, AI_ANCHOR_MAC_EQUIV_PER_BLOCK);

    // Price with its source and freshness.
    assert_eq!(v["nock_usd"], 0.02189269);
    assert_eq!(v["nock_usd_source"], nockmark_registry::economics::DEFAULT_PRICE_URL);
    assert_eq!(v["nock_usd_observed_at"], now - 30);
    assert!(v["nock_usd_age_secs"].as_u64().unwrap() >= 30);

    // The rest of the recompute kit.
    assert_eq!(v["block_reward_nock"], 1_228.8);
    assert_eq!(v["block_time_secs"], 500.0);
    assert_eq!(v["ai_block_time_secs"], 214.0);
    assert_eq!(v["mac_equiv_per_zk_attempt"], 14_285_714.0);
    assert_eq!(v["mac_equiv_per_zk_attempt_since_height"], 154_500);

    // …and both models actually reproduce from those inputs alone.
    let zk = v["est_nock_per_day"].as_f64().unwrap();
    assert!((zk - 1.8e7 * 86_400.0 / 6_000.0 * 1_228.8).abs() < 1e-3);
    assert_eq!(v["est_usd_per_day"].as_f64().unwrap(), signif4(zk * 0.02189269));
    let ai = v["est_ai_nock_per_day"].as_f64().unwrap();
    assert!(
        (ai - 1.439e11 * 86_400.0 / AI_ANCHOR_MAC_EQUIV_PER_BLOCK * 1_228.8).abs() < 1e-9,
        "{ai}"
    );
    assert_eq!(v["est_ai_usd_per_day"].as_f64().unwrap(), signif4(ai * 0.02189269));

    // And it says out loud what it does not account for.
    let excludes = v["notes"]["excludes"].as_array().unwrap();
    assert_eq!(excludes.len(), 5);
    let joined = excludes.iter().map(|s| s.as_str().unwrap()).collect::<Vec<_>>().join(" ");
    for word in ["electricity", "capital", "pool fees", "difficulty drift", "price drift"] {
        assert!(joined.contains(word), "notes must mention {word}: {joined}");
    }
}

/// Seed one verified ZK v5 run: `k` = 2 wins at tier 2^20, minted at
/// `issued_ms` and committed `window_ms` later, labelled `proving`.
async fn seed_zk_run(
    st: &nockmark_registry::http::AppState,
    nonce: u64,
    issued_ms: u64,
    window_ms: u64,
    proving: nockmark_registry::proving::Proving,
) {
    let mut zk = st.zk.lock().await;
    let t = tock::zkv5::target_for_attempts(1 << 20).unwrap();
    zk.record_challenge(nonce, issued_ms, t, 1 << 20).unwrap();
    zk.commit_run(
        nonce,
        &format!("zk-{nonce}"),
        "v",
        500,
        vec![[1, 0, 0, 0, 0], [2, 0, 0, 0, 0]],
        issued_ms + window_ms,
        proving,
    )
    .unwrap()
    .unwrap();
}

/// After the pipelined client's release, as the server's clock says.
const NEW_ERA_MS: u64 = nockmark_registry::proving::PIPELINED_CLIENT_SINCE_MS + 60_000;

/// Rows committed before the pipelined client existed stay ranked until the
/// board has a newer row; from then only newer rows are ranked, and the old
/// ones follow, unranked, however fast.
#[tokio::test]
async fn zk_board_unranks_pre_pipelining_rows_once_a_newer_row_exists() {
    use nockmark_registry::proving::Proving;
    let _guard = test_lock().lock().await;
    let st = state().await;
    let app = nockmark_registry::http::router(st.clone());

    seed_zk_run(&st, 31, 1_000_000, 1_000, Proving::Serial).await; // old and fast
    let (_, v) = get_json(app.clone(), "/leaderboard?track=zk").await;
    assert_eq!((v[0]["proving"].as_str(), v[0]["rank"].as_u64()), (Some("serial"), Some(1)),
        "no newer row yet: the old row keeps its rank");

    seed_zk_run(&st, 32, NEW_ERA_MS, 4_000, Proving::Pipelined).await; // newer, slower
    let (_, v) = get_json(app.clone(), "/leaderboard?track=zk").await;
    let rows = v.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0]["hardware"].as_str(), rows[0]["rank"].as_u64()), (Some("zk-32"), Some(1)));
    assert_eq!((rows[1]["hardware"].as_str(), rows[1]["rank"].is_null()), (Some("zk-31"), true));
    assert!(
        rows[1]["verified_zk_hashes_per_sec_lb"].as_f64() > rows[0]["verified_zk_hashes_per_sec_lb"].as_f64(),
        "the old row is faster and still sits below, unranked"
    );
    let (_, one) = get_json(app, "/runs/1?track=zk").await;
    assert!(one["rank"].is_null(), "/runs carries the board's verdict: {one}");
}

/// The client's `proving` label decides no rank: a slow row that calls itself
/// pipelined does not unrank a faster newer row that says serial, and ranks
/// below it (adversarial review, 2026-11-13).
#[tokio::test]
async fn a_pipelined_label_does_not_move_any_rank() {
    use nockmark_registry::proving::Proving;
    let _guard = test_lock().lock().await;
    let st = state().await;
    let app = nockmark_registry::http::router(st.clone());
    seed_zk_run(&st, 51, NEW_ERA_MS, 1_000, Proving::Serial).await; // fast, says serial
    seed_zk_run(&st, 52, NEW_ERA_MS, 8_000, Proving::Pipelined).await; // slow, says pipelined
    let (_, v) = get_json(app, "/leaderboard?track=zk").await;
    let rows = v.as_array().unwrap();
    assert_eq!(
        (rows[0]["hardware"].as_str(), rows[0]["proving"].as_str(), rows[0]["rank"].as_u64()),
        (Some("zk-51"), Some("serial"), Some(1))
    );
    assert_eq!(
        (rows[1]["hardware"].as_str(), rows[1]["proving"].as_str(), rows[1]["rank"].as_u64()),
        (Some("zk-52"), Some("pipelined"), Some(2))
    );
}

/// The AI board applies the same rule within the current-rules rows; legacy
/// rows stay unranked below both.
#[tokio::test]
async fn ai_board_unranks_pre_pipelining_rows_once_a_newer_row_exists() {
    use nockmark_registry::aipow::{default_target, Statement};
    use nockmark_registry::proving::Proving;
    let _guard = test_lock().lock().await;
    let st = state().await;
    let app = nockmark_registry::http::router(st.clone());
    let seed = |nonce: u64, issued_ms: u64, window_ms: u64, proving: Proving| {
        let st = st.clone();
        async move {
            let mut ai = st.ai.lock().await;
            ai.record_challenge(nonce, issued_ms, None).unwrap();
            ai.commit_run(
                nonce,
                Statement::CanonicalMoe,
                &format!("ai-{nonce}"),
                "v",
                &default_target(),
                500,
                vec![0, 1],
                issued_ms + window_ms,
                proving,
            )
            .unwrap()
            .unwrap();
        }
    };
    seed(41, 1_000_000, 1_000, Proving::Serial).await;
    let (_, v) = get_json(app.clone(), "/leaderboard?track=ai").await;
    assert_eq!(v[0]["rank"].as_u64(), Some(1), "no newer row yet");

    seed(42, NEW_ERA_MS, 4_000, Proving::Pipelined).await;
    let (_, v) = get_json(app, "/leaderboard?track=ai").await;
    let rows = v.as_array().unwrap();
    assert_eq!((rows[0]["hardware"].as_str(), rows[0]["rank"].as_u64()), (Some("ai-42"), Some(1)));
    assert_eq!((rows[1]["hardware"].as_str(), rows[1]["rank"].is_null()), (Some("ai-41"), true));
}

/// An unknown proving mode is refused on both tracks before any proof is
/// looked at; an absent one is read as serial.
#[tokio::test]
async fn an_unknown_proving_mode_is_refused() {
    let _guard = test_lock().lock().await;
    let app = nockmark_registry::http::router(state().await);
    let zk = serde_json::json!({
        "nonce": "1", "hardware": "hw", "prover_version": "v",
        "grind_elapsed_ms": 1, "proofs": [], "proving": "turbo",
    });
    let (status, v) = post_json(app.clone(), "/run?track=zk", zk).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(v["error"].as_str().unwrap().contains("unknown proving mode"), "{v}");
    let ai = serde_json::json!({
        "nonce": "1", "hardware": "hw", "prover_version": "v",
        "grind_elapsed_ms": 1, "wins": [], "statement": "canonical-moe", "proving": "turbo",
    });
    let (status, v) = post_json(app, "/run?track=ai", ai).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(v["error"].as_str().unwrap().contains("unknown proving mode"), "{v}");
}
