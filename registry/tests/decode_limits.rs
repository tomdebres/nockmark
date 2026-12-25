//! Uploads made to be expensive to decode are refused before anything decodes
//! them, and the server carries on.
//!
//! What each would do without its check is crash the process or take all its
//! memory. So every such upload is sent from a child process ([`in_child`]) with
//! a time limit and a memory limit: if a check goes missing, the child dies and
//! the test fails, and nothing else on the machine notices.

use std::alloc::{GlobalAlloc, Layout, System};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use base64::Engine;
use nockapp::noun::slab::NounSlab;
use nockapp::{AtomExt, NounAllocator};
use nockmark_registry::aipow_peak::{decode_artifact, AI_PEAK_JAM_LIMITS};
use nockmark_registry::http::BODY_PUNCTUATION_MAX;
use nockmark_registry::jam_limits::{measure, JamLimits, JamSize};
use nockmark_registry::zkv5::{check_win, decode_proof, ZkV5Store, ZK_PROOF_JAM_LIMITS};
use nockvm::noun::{Atom, Noun, D, T};
use noun_serde::{NounDecode, NounEncode};
use tock::zkv5::{self, Belts5};
use zkvm_jetpack::form::belt::Belt;
use zkvm_jetpack::form::poly::PolyVec;
use zkvm_jetpack::form::proof::{Proof, ProofData};

const NONCE_A: u64 = 4242;
const TIER: u64 = 1 << 12;
const WIN0: &[u8] = include_bytes!("fixtures/zkv5/win-0.jam");
const WIN1: &[u8] = include_bytes!("fixtures/zkv5/win-1.jam");
const PEAK_WIN0: &[u8] = include_bytes!("fixtures/aipeak/win-0.jam");

// ---------------------------------------------------------------------------
// The child process
// ---------------------------------------------------------------------------

/// The system allocator, refusing to go past `CAP` live bytes, which ends the
/// process. Only a child sets `CAP`. (macOS ignores the usual memory rlimits.)
struct Capped;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static CAP: AtomicUsize = AtomicUsize::new(usize::MAX);

unsafe impl GlobalAlloc for Capped {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if LIVE.fetch_add(layout.size(), Relaxed) + layout.size() > CAP.load(Relaxed) {
            return std::ptr::null_mut();
        }
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: Capped = Capped;

/// From here on, allow `mib` more than is in use now.
fn cap_memory(mib: usize) {
    CAP.store(LIVE.load(Relaxed) + (mib << 20), Relaxed);
}

const CASE: &str = "NOCKMARK_DECODE_LIMITS_CASE";

/// Run `case` of [`child`] in a process of its own, for at most `secs`.
fn in_child(case: &str, secs: u64) {
    let log = tempfile::NamedTempFile::new().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact", "--ignored", "--nocapture"])
        .env(CASE, case)
        .stdout(Stdio::null())
        .stderr(log.reopen().unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(secs);
    let ended = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.to_string();
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            break format!("killed after {secs} s");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let log = std::fs::read_to_string(log.path()).unwrap_or_default();
    assert_eq!(ended, "exit status: 0", "{case}: {log}");
}

/// Not a test: the other half of [`in_child`].
#[test]
#[ignore]
fn child() {
    let Ok(case) = std::env::var(CASE) else { return };
    // A thread like the ones the server decodes on: tokio gives them 2 MiB.
    let refused = |mib, decode: fn(&[u8]) -> Result<(), String>, jam: Vec<u8>, reason: &str| {
        cap_memory(mib);
        let result = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || decode(&jam))
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(result, Err(reason.to_string()));
    };
    let proof = |jam: &[u8]| decode_proof(jam).map(drop);
    let artifact = |jam: &[u8]| decode_artifact(jam).map(drop);
    match case.as_str() {
        "deep proof" => refused(256, proof, deep_proof(), "proof jam nests more than 512 deep"),
        "wide proof" => refused(16, proof, wide_proof(), "proof jam expands to more than 32768 nodes"),
        "heavy proof" => refused(16, proof, heavy_proof(), "proof jam expands to more than 524288 bytes"),
        "wide artifact" => refused(16, artifact, artifact_of(1, 1, 15, 5), "artifact jam expands to more than 512 nodes"),
        "heavy artifact" => refused(16, artifact, artifact_of(12_000, 12_000, 20, 2), "artifact jam expands to more than 524288 bytes"),
        "padded artifact" => refused(16, artifact, artifact_of(131_072, 0, 64, 1), PADDED),
        "server" => tokio::runtime::Runtime::new().unwrap().block_on(server()),
        other => panic!("no case {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Uploads
// ---------------------------------------------------------------------------

fn jam(build: impl FnOnce(&mut NounSlab) -> Noun) -> Vec<u8> {
    let mut slab: NounSlab = NounSlab::new();
    let root = build(&mut slab);
    slab.set_root(root);
    slab.jam().to_vec()
}

fn tag(name: &[u8]) -> Noun {
    D(name.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b)))
}

/// A proof of one object, a puzzle, with this product. The decoder recurses into
/// the product and copies out every number in it.
fn proof_with_product(product: impl FnOnce(&mut NounSlab) -> Noun) -> Vec<u8> {
    jam(|s| {
        let product = product(s);
        let five = T(s, &[D(1), D(1), D(1), D(1), D(1)]);
        let puzzle = T(s, &[tag(b"puzzle"), five, five, D(64), product]);
        let objects = T(s, &[puzzle, D(0)]);
        T(s, &[D(5), objects, D(0), D(0)])
    })
}

/// A puzzle product nested 50,000 deep, in about 25 KB.
fn deep_proof() -> Vec<u8> {
    proof_with_product(|s| (0..50_000).fold(D(0), |p, _| T(s, &[D(0), p])))
}

/// A puzzle product that is a pair of one thing, itself a pair of one thing, 40
/// times over: 2^40 numbers, only 40 deep, in about 100 bytes.
fn wide_proof() -> Vec<u8> {
    proof_with_product(|s| (0..40).fold(D(0), |p, _| T(s, &[p, p])))
}

/// One 100 KB polynomial, 400 times.
fn heavy_proof() -> Vec<u8> {
    let mut p = decode_proof(WIN0).unwrap();
    p.objects = vec![ProofData::Terms(PolyVec(vec![Belt(1); 12_800])); 400];
    encode(&p)
}

/// The real artifact with its certificate's proof replaced by `width`^`levels`
/// uses, in lists of lists, of one array that says it holds `declared` u64s and
/// has data for `present`. Within upstream's own limits, so upstream decodes it.
fn artifact_of(declared: u64, present: usize, width: usize, levels: usize) -> Vec<u8> {
    let mut slab: NounSlab = NounSlab::new();
    let root = slab.cue_into(PEAK_WIN0.to_vec().into()).unwrap();
    let space = slab.noun_space();
    let split = |noun: Noun| {
        let cell = noun.in_space(&space).as_cell().unwrap();
        (cell.head().noun(), cell.tail().noun())
    };
    let (ai_pow, rest) = split(root);
    let (nonce, mut cert) = split(rest);
    let mut fields = Vec::new();
    for _ in 0..6 {
        let (field, rest) = split(cert);
        fields.push(field);
        cert = rest;
    }
    let s = &mut slab;
    let data = <Atom as AtomExt>::from_bytes(s, &vec![0x11; present * 8].into()).as_noun();
    let mut proof = T(s, &[tag(b"u64s"), D(declared), data]);
    for _ in 0..levels {
        let list = (0..width).fold(D(0), |tail, _| T(s, &[proof, tail]));
        proof = T(s, &[tag(b"seq"), list]);
    }
    fields.push(proof);
    let cert = T(s, &fields);
    let root = T(s, &[ai_pow, nonce, cert]);
    slab.set_root(root);
    slab.jam().to_vec()
}

fn encode(proof: &Proof) -> Vec<u8> {
    jam(|s| proof.to_noun(s))
}

fn size(jam: &[u8]) -> JamSize {
    let any = JamLimits { depth: 1 << 20, nodes: 1 << 40, bytes: 1 << 40 };
    measure(jam, &any).unwrap()
}

fn commitment() -> Belts5 {
    zkv5::commitment_for_nonce(NONCE_A)
}

fn target() -> Belts5 {
    zkv5::target_for_attempts(TIER).unwrap()
}

// ---------------------------------------------------------------------------
// Honest uploads
// ---------------------------------------------------------------------------

/// Every proof fixture decodes to what nockchain's decoder alone makes of it,
/// and measures what the table beside [`ZK_PROOF_JAM_LIMITS`] says.
#[test]
fn honest_proofs_decode_as_before_and_measure_as_documented() {
    let len64 = JamSize { depth: 95, nodes: 8259, bytes: 116_120 };
    let len32 = JamSize { depth: 85, nodes: 7079, bytes: 102_696 };
    for (name, jam, want) in [
        ("win-0", WIN0, len64),
        ("win-1", WIN1, len64),
        ("win-2", include_bytes!("fixtures/zkv5/win-2.jam"), len64),
        ("other-challenge", include_bytes!("fixtures/zkv5/other-challenge.jam"), len64),
        ("loser", include_bytes!("fixtures/zkv5/loser.jam"), len64),
        ("v3-win-0", include_bytes!("fixtures/zkv5/v3-win-0.jam"), len64),
        ("proof-good", include_bytes!("fixtures/proof-good.jam"), len64),
        ("len32", include_bytes!("fixtures/zkv5/len32.jam"), len32),
    ] {
        let mut slab: NounSlab = NounSlab::new();
        let noun = slab.cue_into(jam.to_vec().into()).unwrap();
        let before = Proof::from_noun(&noun, &slab.noun_space()).unwrap();
        assert!(decode_proof(jam) == Ok(before), "{name}");
        assert_eq!(size(jam), want, "{name}");
    }
}

/// The artifact fixtures decode, and measure what the table beside
/// [`AI_PEAK_JAM_LIMITS`] says. (`legacy-win-0` and `moe` are refused later on.)
#[test]
fn honest_artifacts_decode_and_measure_as_documented() {
    for (name, jam) in [
        ("win-0", PEAK_WIN0),
        ("win-1", include_bytes!("fixtures/aipeak/win-1.jam")),
        ("win-2", include_bytes!("fixtures/aipeak/win-2.jam")),
        ("legacy-win-0", include_bytes!("fixtures/aipeak/legacy-win-0.jam")),
        ("moe", include_bytes!("fixtures/aipeak/moe.jam")),
    ] {
        if let Err(e) = decode_artifact(jam) {
            panic!("{name}: {e}");
        }
        let size = size(jam);
        assert_eq!((size.depth, size.nodes), (25, 83), "{name}");
        assert!((147_208..=147_584).contains(&size.bytes), "{name}: {size:?}");
    }
}

// ---------------------------------------------------------------------------
// Either side of each limit
// ---------------------------------------------------------------------------

/// A real win padded to exactly each limit still passes every cheap check; a
/// little more padding and it is refused.
#[test]
fn proofs_are_refused_just_over_each_limit() {
    let padded = |pad: &dyn Fn(&mut Proof)| {
        let mut p = decode_proof(WIN0).unwrap();
        pad(&mut p);
        encode(&p)
    };
    let check = |jam: &[u8]| check_win(&commitment(), &target(), jam).map(drop);
    let limits = ZK_PROOF_JAM_LIMITS;

    let depth = |n| padded(&|p| p.hashes = vec![[1, 2, 3, 4, 5]; n]);
    assert_eq!(size(&depth(505)).depth, limits.depth);
    assert_eq!(check(&depth(505)), Ok(()));
    assert_eq!(size(&depth(506)).depth, limits.depth + 1);
    assert_eq!(check(&depth(506)), Err("proof jam nests more than 512 deep".into()));

    // Every noun has an odd number of nodes, so none is exactly at the limit.
    let nodes = |n| {
        padded(&|p| {
            p.objects.extend(vec![ProofData::Heights(vec![1; 100]); 120]);
            p.objects.push(ProofData::Heights(vec![1; n]));
        })
    };
    assert_eq!(size(&nodes(12)).nodes, limits.nodes - 1);
    assert_eq!(check(&nodes(12)), Ok(()));
    assert_eq!(size(&nodes(13)).nodes, limits.nodes + 1);
    assert_eq!(check(&nodes(13)), Err("proof jam expands to more than 32768 nodes".into()));

    let bytes = |words| {
        padded(&|p| {
            p.objects.extend(vec![ProofData::Terms(PolyVec(vec![Belt(1); 17_004])); 2]);
            p.objects.push(ProofData::Terms(PolyVec(vec![Belt(1); words])));
        })
    };
    assert_eq!(size(&bytes(17_004)).bytes, limits.bytes);
    assert_eq!(check(&bytes(17_004)), Ok(()));
    assert_eq!(size(&bytes(17_005)).bytes, limits.bytes + 8);
    assert_eq!(check(&bytes(17_005)), Err("proof jam expands to more than 524288 bytes".into()));
}

/// What upstream says of arrays that declare more than [`AI_PEAK_JAM_LIMITS`].
const PADDED: &str = "artifact decode: LimitExceeded(\"cumulative atom bytes\")";

/// The same for artifacts, with lists and atoms that are not artifacts: at a
/// limit they reach upstream's decoder, which says so; over it they do not. An
/// array's declared length is the exception: only that decoder can refuse it.
#[test]
fn artifacts_are_refused_just_over_each_limit() {
    let limits = AI_PEAK_JAM_LIMITS;
    let error = |jam: &[u8]| decode_artifact(jam).err().expect("not an artifact");
    let reached_upstream = |jam: &[u8]| error(jam).starts_with("artifact decode: ");

    let depth = |n| jam(|s| (0..n).fold(D(0), |tail, _| T(s, &[D(0), tail])));
    assert!(reached_upstream(&depth(limits.depth)));
    assert_eq!(error(&depth(limits.depth + 1)), "artifact jam nests more than 128 deep");

    // Lists of 63 (127 nodes), four of them, in a list of `n` more zeros.
    let nodes = |n| {
        jam(|s| {
            let list = (0..63).fold(D(0), |tail, _| T(s, &[D(0), tail]));
            let four = T(s, &[list, list, list, list]);
            (0..n).fold(four, |tail, _| T(s, &[D(0), tail]))
        })
    };
    assert_eq!(size(&nodes(0)).nodes, limits.nodes - 1);
    assert!(reached_upstream(&nodes(0)));
    assert_eq!(size(&nodes(1)).nodes, limits.nodes + 1);
    assert_eq!(error(&nodes(1)), "artifact jam expands to more than 512 nodes");

    let bytes = |n| {
        jam(|s| <Atom as AtomExt>::from_bytes(s, &vec![0x11; n as usize].into()).as_noun())
    };
    assert!(reached_upstream(&bytes(limits.bytes)));
    assert_eq!(error(&bytes(limits.bytes + 8)), "artifact jam expands to more than 524288 bytes");

    // An array that declares its length and has none of the data.
    let padded = |words| artifact_of(words, 0, 1, 0);
    assert!(decode_artifact(&padded(limits.bytes / 8)).is_ok());
    assert_eq!(error(&padded(limits.bytes / 8 + 1)), PADDED);
}

// ---------------------------------------------------------------------------
// Far over: in a child
// ---------------------------------------------------------------------------

#[test]
fn a_deeply_nested_proof_does_not_overflow_the_stack() {
    in_child("deep proof", 20);
}

#[test]
fn a_proof_of_many_repeated_parts_does_not_fill_memory() {
    in_child("wide proof", 20);
}

#[test]
fn a_proof_repeating_one_large_atom_does_not_fill_memory() {
    in_child("heavy proof", 20);
}

#[test]
fn an_artifact_of_many_repeated_parts_does_not_fill_memory() {
    in_child("wide artifact", 20);
}

#[test]
fn an_artifact_repeating_one_large_atom_does_not_fill_memory() {
    in_child("heavy artifact", 20);
}

#[test]
fn an_artifact_declaring_more_than_it_holds_does_not_fill_memory() {
    in_child("padded artifact", 20);
}

#[test]
fn one_running_server_refuses_them_all_and_still_takes_a_good_run() {
    in_child("server", 120);
}

/// One registry on a real socket: every kind of upload it must refuse, the board
/// still served after each, then an honest run on the same challenge.
async fn server() {
    let dir = tempfile::tempdir().unwrap();
    ZkV5Store::load(ZkV5Store::path_in(dir.path()))
        .unwrap()
        .record_challenge(NONCE_A, nockmark_registry::aipow::unix_ms(), target(), TIER)
        .unwrap();
    let kernel = concat!(env!("CARGO_MANIFEST_DIR"), "/../tock/assets/registry.jam");
    let state = nockmark_registry::http::AppState::boot_with_k(kernel.as_ref(), dir.path(), 2)
        .await
        .unwrap();
    std::mem::forget(dir); // the kernel's checkpoints live there
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, nockmark_registry::http::router(state)).await });

    let client = reqwest::Client::new();
    let post = |body: String| {
        let request = client
            .post(format!("{base}/run?track=zk"))
            .header("content-type", "application/json")
            .body(body);
        async move {
            let response = request.send().await.expect("the server answers");
            let status = response.status().as_u16();
            let body: serde_json::Value = response.json().await.unwrap();
            (status, body)
        }
    };
    let submission = |nonce: u64, first: &[u8]| {
        let b64 = |jam| base64::engine::general_purpose::STANDARD.encode(jam);
        serde_json::json!({
            "nonce": nonce.to_string(),
            "hardware": "decode-limits-test",
            "prover_version": "ed1edfcc",
            "grind_elapsed_ms": 50,
            "proofs": [b64(first), b64(WIN1)],
        })
    };
    // `body` with an unknown field that brings its `{`, `[` and `,` to `n`.
    let punctuated = |mut body: serde_json::Value, n: usize| {
        let count = |s: &str| s.bytes().filter(|b| b"{[,".contains(b)).count();
        body["pad"] = serde_json::json!([0]);
        body["pad"] = vec![0; 1 + n - count(&body.to_string())].into();
        let body = body.to_string();
        assert_eq!(count(&body), n);
        body
    };
    let tiny_objects = format!("[{}0]", "{\"\":0},".repeat(500_000));

    let too_many = "submission body has too many JSON values";
    for (body, reason) in [
        (submission(NONCE_A, &deep_proof()).to_string(), "proof 0: proof jam nests more than 512 deep"),
        (submission(NONCE_A, &wide_proof()).to_string(), "proof 0: proof jam expands to more than 32768 nodes"),
        (submission(NONCE_A, &heavy_proof()).to_string(), "proof 0: proof jam expands to more than 524288 bytes"),
        (tiny_objects, too_many),
        // At the limit it is read, and refused for its made-up challenge.
        (punctuated(submission(99, WIN0), BODY_PUNCTUATION_MAX), "unknown-nonce"),
        (punctuated(submission(99, WIN0), BODY_PUNCTUATION_MAX + 1), too_many),
    ] {
        cap_memory(64);
        assert_eq!(post(body).await, (400, serde_json::json!({ "error": reason })));
        let board = client.get(format!("{base}/leaderboard?track=zk")).send().await;
        assert_eq!(board.expect("the server answers").status().as_u16(), 200, "after {reason}");
    }
    CAP.store(usize::MAX, Relaxed); // the real verifiers need more
    let (status, body) = post(submission(NONCE_A, WIN0).to_string()).await;
    assert_eq!((status, &body["run_id"]), (200, &serde_json::json!(1)), "{body}");
}
