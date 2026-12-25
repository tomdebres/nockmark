//! Registry client: fetch a challenge, submit the result — `zk-bench --submit`
//! (ZK v5) and `ai-bench --submit` (AI-PoW).

use std::time::Duration;

use serde::{Deserialize, Serialize};

fn http(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .expect("reqwest client")
}

/// Waits between upload attempts: about three minutes together, so the last one
/// lands after a registry redeploy.
const RETRY_WAITS: [Duration; 6] = [
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(60),
];

/// Why one upload attempt gave no run id.
enum Failed {
    /// The registry's own refusal: the same bytes would be refused again.
    Refused(String),
    /// Anything the network, a proxy or a restart can cause. `after` is the
    /// registry's own Retry-After.
    Retry { why: String, after: Option<Duration> },
}

/// One `POST /run`: the run id, or why there is none.
async fn post_run(client: &reqwest::Client, url: &str, sub: &impl Serialize) -> Result<u64, Failed> {
    let retry = |why| Failed::Retry { why, after: None };
    let resp = client
        .post(url)
        .json(sub)
        .send()
        .await
        .map_err(|e| retry(format!("POST {url}: {e}")))?;
    let status = resp.status();
    let after = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .map(Duration::from_secs);
    let text = resp
        .text()
        .await
        .map_err(|e| retry(format!("POST {url}: reading response body: {e}")))?;
    let json: Option<serde_json::Value> = serde_json::from_str(&text).ok();
    if status.is_success() {
        return json.as_ref().and_then(|v| v["run_id"].as_u64()).ok_or_else(|| {
            Failed::Refused(format!("POST {url}: response missing run_id"))
        });
    }
    let why = match json.as_ref().and_then(|v| v["error"].as_str()) {
        Some(msg) => msg.to_string(),
        None => {
            let snippet: String = text.chars().take(200).collect();
            format!("POST {url}: HTTP {status}: {snippet}")
        }
    };
    if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        Err(Failed::Retry { why, after })
    } else {
        Err(Failed::Refused(why))
    }
}

/// The id of the run recorded for `nonce`, if the board has one.
async fn recorded_run(client: &reqwest::Client, base: &str, track: &str, nonce: &str) -> Result<Option<u64>, String> {
    let url = format!("{base}/leaderboard?track={track}");
    let get = async {
        let resp = client.get(&url).send().await?.error_for_status()?;
        resp.json::<Vec<serde_json::Value>>().await
    };
    let rows = get.await.map_err(|e| format!("GET {url}: {e}"))?;
    Ok(rows
        .iter()
        .find(|r| r["nonce"].as_u64().is_some_and(|n| n.to_string() == nonce))
        .and_then(|r| r["id"].as_u64()))
}

/// Upload a finished run and return its id, trying again after a failure that
/// isn't the registry's refusal: the run took minutes, the upload seconds.
///
/// Trying again can't record a run twice, because a challenge is good for one.
/// So when the registry took an earlier attempt and its answer was lost, the
/// next is refused as `nonce-used`, and the run is looked up on the board.
async fn submit(
    base: &str,
    track: &str,
    nonce: &str,
    sub: &impl Serialize,
    timeout: Duration,
    waits: &[Duration],
) -> Result<u64, String> {
    let base = base.trim_end_matches('/');
    let url = format!("{base}/run?track={track}");
    let client = http(timeout);
    let mut waits = waits.iter();
    let mut tried = false;
    loop {
        let (why, after) = match post_run(&client, &url, sub).await {
            Ok(id) => return Ok(id),
            Err(Failed::Refused(why)) if tried && why == "nonce-used" => {
                match recorded_run(&client, base, track, nonce).await {
                    Ok(Some(id)) => return Ok(id),
                    Ok(None) => return Err(why),
                    Err(e) => (e, None),
                }
            }
            Err(Failed::Refused(why)) => return Err(why),
            Err(Failed::Retry { why, after }) => (why, after),
        };
        let Some(&wait) = waits.next() else { return Err(why) };
        let wait = wait.max(after.unwrap_or_default());
        eprintln!("upload failed: {why}; trying again in {} s", wait.as_secs());
        tokio::time::sleep(wait).await;
        tried = true;
    }
}

// ---------------------------------------------------------------------------
// ZK v5 track (M7 step 3): fetch a challenge, submit the winners' proofs
// ---------------------------------------------------------------------------

/// A ZK v5 challenge as the registry issues it. Belts arrive as 5 decimal
/// strings, least significant first ([`crate::zkv5::belts_to_strings`]).
#[derive(Debug, Clone, Deserialize)]
pub struct ZkChallenge {
    pub nonce: String,
    /// hex32 of `blake3("nockmark-zk-v5" ‖ LE8(nonce))`.
    pub challenge: String,
    pub commitment: Vec<String>,
    pub commitment_rule: String,
    /// T_b as base-p limbs.
    pub target: Vec<String>,
    /// The tier granted: expected Tip5 hashes per win.
    pub attempts: u64,
    pub k: u64,
    pub pow_len: u64,
    pub proof_version: u64,
    pub nonce_rule: String,
}

/// A ZK challenge after the client's own consistency checks.
#[derive(Debug, Clone)]
pub struct CheckedZkChallenge {
    pub nonce: String,
    pub commitment: crate::zkv5::Belts5,
    pub target: crate::zkv5::Belts5,
    pub attempts: u64,
    pub k: u64,
}

#[derive(Debug, Serialize)]
pub struct ZkSubmission {
    pub nonce: String,
    pub hardware: String,
    pub prover_version: String,
    pub grind_elapsed_ms: u64,
    /// base64 proof jams, one per win, in strictly ascending nonce order.
    pub proofs: Vec<String>,
    /// How the proofs were scheduled ([`crate::pipeline::Proving`]):
    /// `"pipelined"` or `"serial"`. Absent reads as serial, which every run
    /// before the field existed was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proving: Option<&'static str>,
}

/// Mint a ZK v5 challenge at a tier (`attempts` expected hashes per win;
/// `None` takes the registry default), and check it before any grinding: the
/// rules match this tock's, the commitment is the one this tock derives from
/// the nonce, and the target is the one this tock derives from the granted
/// tier. A mismatch means the two sides disagree about the protocol, and
/// grinding against it would waste the window.
pub async fn fetch_zk_challenge(base: &str, attempts: Option<u64>) -> Result<CheckedZkChallenge, String> {
    use crate::zkv5;
    let mut url = format!("{}/challenge?track=zk", base.trim_end_matches('/'));
    if let Some(n) = attempts {
        url.push_str(&format!("&attempts={n}"));
    }
    let resp = http(Duration::from_secs(30))
        .post(&url)
        .send()
        .await
        .map_err(|e| format!("POST {url}: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("POST {url}: HTTP {status}: {}", text.chars().take(300).collect::<String>()));
    }
    let ch = resp
        .json::<ZkChallenge>()
        .await
        .map_err(|e| format!("bad ZK challenge JSON from {url}: {e}"))?;
    for (what, theirs, ours) in [
        ("nonce rule", ch.nonce_rule.as_str(), zkv5::ZK_V5_NONCE_RULE),
        ("commitment rule", ch.commitment_rule.as_str(), zkv5::ZK_V5_COMMITMENT_RULE),
    ] {
        if theirs != ours {
            return Err(format!("registry {what} {theirs:?} != this tock's {ours:?} — update tock"));
        }
    }
    if ch.pow_len != zkv5::ZK_V5_POW_LEN || ch.proof_version != zkv5::ZK_V5_PROOF_VERSION {
        return Err(format!(
            "registry wants proof version {} at pow_len {}; this tock proves {} at {}",
            ch.proof_version,
            ch.pow_len,
            zkv5::ZK_V5_PROOF_VERSION,
            zkv5::ZK_V5_POW_LEN
        ));
    }
    let nonce: u64 = ch.nonce.parse().map_err(|e| format!("challenge nonce {:?}: {e}", ch.nonce))?;
    let commitment = zkv5::belts_from_strings(&ch.commitment)?;
    if commitment != zkv5::commitment_for_nonce(nonce) {
        return Err("registry commitment differs from the one derived from its nonce".into());
    }
    let target = zkv5::belts_from_strings(&ch.target)?;
    if Some(target) != zkv5::target_for_attempts(ch.attempts) {
        return Err(format!(
            "registry target is not the target of its granted tier {}",
            ch.attempts
        ));
    }
    Ok(CheckedZkChallenge {
        nonce: ch.nonce,
        commitment,
        target,
        attempts: ch.attempts,
        k: ch.k,
    })
}

/// Returns the recorded run id. The registry verifies every proof twice
/// (native ~0.1 s, Hoon ~0.5 s each), hence the generous timeout.
pub async fn submit_zk_run(base: &str, sub: &ZkSubmission) -> Result<u64, String> {
    submit(base, "zk", &sub.nonce, sub, Duration::from_secs(300), &RETRY_WAITS).await
}

// ---------------------------------------------------------------------------
// AI track (M5; M6 Phase B1 adds the statement discriminator): fetch an AI
// challenge, submit verified wins
// ---------------------------------------------------------------------------

/// Which AI statement a challenge/submission is for. Both statements live in
/// the one AI track and rank together — MAC-equivalents per second is the unit
/// consensus itself uses to compare heterogeneous AI work — so this selects the
/// workload and its verify rules, not a separate board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiStatement {
    /// The M5 single-tile dense statement ([`crate::aipow`]).
    Dense,
    /// The canonical MoE block mainnet miners run ([`crate::aipow_moe`]).
    CanonicalMoe,
    /// Mainnet's production dense shape, ground by the #159 peak kernel
    /// ([`crate::aipow_peak`]).
    DensePeak,
}

impl AiStatement {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dense => crate::aipow_moe::STATEMENT_DENSE,
            Self::CanonicalMoe => crate::aipow_moe::STATEMENT_CANONICAL_MOE,
            Self::DensePeak => crate::aipow_peak::STATEMENT_DENSE_PEAK,
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            crate::aipow_moe::STATEMENT_DENSE => Ok(Self::Dense),
            crate::aipow_moe::STATEMENT_CANONICAL_MOE => Ok(Self::CanonicalMoe),
            crate::aipow_peak::STATEMENT_DENSE_PEAK => Ok(Self::DensePeak),
            other => Err(format!(
                "unknown AI statement {other:?} (expected \"dense\", \"canonical-moe\" or \"dense-peak\")"
            )),
        }
    }

    /// The grind rule this statement's client must speak — checked against the
    /// registry's advertised rule so a version skew fails at the challenge, not
    /// after minutes of grinding.
    pub fn nonce_rule(self) -> &'static str {
        match self {
            Self::Dense => crate::aipow::AI_NONCE_RULE,
            Self::CanonicalMoe => crate::aipow_moe::AI_MOE_NONCE_RULE,
            Self::DensePeak => crate::aipow_peak::AI_PEAK_NONCE_RULE,
        }
    }

    /// Expected grind attempts per win at `target` under THIS statement's
    /// threshold semantics: `2^256/(T+1)` raw for dense, `2^256/(T·F+1)` scaled
    /// for canonical MoE. The client-side peer of the registry's
    /// `Statement::expected_attempts_per_win`, and the same asymmetry: reading
    /// one target with the other's rule is a factor-`F` error.
    ///
    /// A target the canonical shape cannot scale degrades to "1 attempt", which
    /// can only UNDERSTATE the work — never overstate it.
    pub fn expected_attempts_per_win(self, target: &[u8; 32]) -> f64 {
        match self {
            Self::Dense => crate::aipow::expected_attempts_per_win(target),
            Self::CanonicalMoe => {
                crate::aipow_moe::expected_attempts_per_moe_win(target).unwrap_or(1.0)
            }
            Self::DensePeak => {
                crate::aipow_peak::expected_attempts_per_peak_win(target).unwrap_or(1.0)
            }
        }
    }

    /// The jackpot target realizing a difficulty TIER — `attempts` expected
    /// grind attempts per win — under this statement's own semantics.
    ///
    /// Used for fully-local runs (`tock ai-bench` without `--submit`), so a
    /// local benchmark grinds exactly the workload a registry would have issued
    /// for the same tier. With `--submit` the registry derives the target the
    /// same way, by inverting its own scoring function, and the client simply
    /// uses what it sent back. `None` unless `attempts` is a granted tier.
    pub fn target_for_attempts(self, attempts: u64) -> Option<[u8; 32]> {
        crate::aipow::target_for_granted_tier(
            attempts,
            |n| self.grant_attempts(n),
            |t| self.expected_attempts_per_win(t),
        )
    }

    /// This statement's tier rule: `[2^12, 2^30]` for dense and canonical-MoE,
    /// `[2^12, 2^36]` for dense-peak (see `aipow_peak::AI_PEAK_ATTEMPTS_MAX`).
    pub fn grant_attempts(self, requested: u64) -> u64 {
        match self {
            Self::Dense | Self::CanonicalMoe => crate::aipow::grant_attempts(requested),
            Self::DensePeak => crate::aipow_peak::grant_peak_attempts(requested),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AiRegistryChallenge {
    pub nonce: String,
    /// hex32; plays the block_commitment role AND seeds the matrices.
    pub challenge: String,
    /// hex32 jackpot target T_b.
    pub target: String,
    /// Wins required.
    pub k: u64,
    pub nonce_rule: String,
    /// Which statement this challenge is for. Absent on pre-M6 registries,
    /// which only ever issued dense challenges.
    #[serde(default)]
    pub statement: Option<String>,
    /// The difficulty tier the registry GRANTED, in expected grind attempts per
    /// win — present only when the request asked for one, and possibly clamped
    /// or rounded from what was asked. Absent means either "we did not ask" or
    /// "this registry predates tiers"; both are handled the same way, by
    /// grinding whatever `target` it sent.
    #[serde(default)]
    pub attempts: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct AiWinSubmission {
    /// Dense: the u64 extranonce. Canonical MoE: the u32 grind ordinal, widened
    /// (the wire field is shared; the registry range-checks it per statement).
    pub extranonce: u64,
    /// base64 postcard of [`crate::aipow::AiCertBlob`] (dense) or
    /// [`crate::aipow_moe::AiMoeCertBlob`] (canonical MoE).
    pub cert_b64: String,
}

#[derive(Debug, Serialize)]
pub struct AiSubmission {
    pub nonce: String,
    pub hardware: String,
    pub prover_version: String,
    pub grind_elapsed_ms: u64,
    pub wins: Vec<AiWinSubmission>,
    /// Omitted for the dense statement, so a dense submission is byte-identical
    /// to the M5 wire format (the registry defaults an absent field to dense,
    /// which is also what makes stored M5 rows replay correctly).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<&'static str>,
    /// How the certificates were scheduled ([`crate::pipeline::Proving`]).
    /// Omitted (read as serial) for the dense statement, which keeps the M5
    /// wire format and the M5 client loop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proving: Option<&'static str>,
}

/// The AI challenge URL for a statement and an optional difficulty tier.
///
/// Each parameter is appended only when it says something, so a dense request
/// with no tier is the M5 URL character for character — which is what keeps an
/// old registry answering it exactly as it always did.
fn ai_challenge_url(base: &str, statement: AiStatement, attempts: Option<u64>) -> String {
    let mut url = format!("{}/challenge?track=ai", base.trim_end_matches('/'));
    if statement != AiStatement::Dense {
        url.push_str(&format!("&statement={}", statement.as_str()));
    }
    if let Some(n) = attempts {
        url.push_str(&format!("&attempts={n}"));
    }
    url
}

/// Mint an AI challenge. `attempts` requests a difficulty TIER (expected grind
/// attempts per win); `None` takes the registry's configured target.
pub async fn fetch_ai_challenge(
    base: &str,
    statement: AiStatement,
    attempts: Option<u64>,
) -> Result<AiRegistryChallenge, String> {
    let url = ai_challenge_url(base, statement, attempts);
    let resp = http(Duration::from_secs(30))
        .post(&url)
        .send()
        .await
        .map_err(|e| format!("POST {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("POST {url}: HTTP {}", resp.status()));
    }
    let ch = resp
        .json::<AiRegistryChallenge>()
        .await
        .map_err(|e| format!("bad AI challenge JSON from {url}: {e}"))?;
    if ch.nonce_rule != statement.nonce_rule() {
        return Err(format!(
            "registry nonce rule {:?} != client {:?} for statement {:?} — update tock",
            ch.nonce_rule,
            statement.nonce_rule(),
            statement.as_str()
        ));
    }
    // A registry that answered with a different statement than we asked for is
    // serving a workload we did not calibrate against; fail before grinding.
    if let Some(got) = &ch.statement {
        if got != statement.as_str() {
            return Err(format!(
                "registry issued statement {got:?}, asked for {:?}",
                statement.as_str()
            ));
        }
    } else if statement != AiStatement::Dense {
        return Err(format!(
            "registry does not advertise a statement; it predates {:?}",
            statement.as_str()
        ));
    }
    Ok(ch)
}

/// Returns the recorded AI run id. First-submission latency can include the
/// registry's one-time verifier-context build (~25 s), hence the generous
/// timeout on top of k × ~80 ms verifies.
pub async fn submit_ai_run(base: &str, sub: &AiSubmission) -> Result<u64, String> {
    submit(base, "ai", &sub.nonce, sub, Duration::from_secs(180), &RETRY_WAITS).await
}

/// Hardware descriptor for a run whose work was done by an accelerator.
///
/// The board ranks CPU and GPU rows in one MAC-equivalent unit, so the
/// descriptor is the only thing telling a reader which machine produced a
/// number. A GPU row labelled with its host CPU is actively misleading —
/// the first live GPU submission came back as "Threadripper PRO 5975WX",
/// which reads as a CPU posting 44 GMAC/s. So the device leads, and the
/// host is what gets truncated when the two do not fit the registry's
/// 128-byte cap.
pub fn hardware_summary_with_device(
    device: Option<&str>,
    hw: &crate::hardware::Hardware,
) -> String {
    let host = hardware_summary(hw);
    let Some(device) = device else { return host };
    cap_128(&format!("{device} · host {host}"))
}

/// Truncate to the registry's 128-byte limit on a char boundary.
fn cap_128(s: &str) -> String {
    if s.len() <= 128 {
        return s.to_string();
    }
    let mut cut = 128;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s[..cut].to_string()
}

/// Compact self-reported hardware descriptor, capped to the registry's
/// 128-byte limit (truncated on a char boundary).
pub fn hardware_summary(hw: &crate::hardware::Hardware) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(hw.cpu_model.clone().unwrap_or_else(|| "unknown CPU".into()));
    if let Some(c) = hw.logical_cores {
        parts.push(format!("{c}c"));
    }
    if let Some(b) = hw.mem_bytes {
        parts.push(format!("{}GB", b >> 30));
    }
    parts.push(hw.os.clone());
    parts.push(hw.arch.clone());
    let mut s = parts.join(" / ");
    if s.len() > 128 {
        let mut cut = 128;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A registry that gives these answers in turn, one per connection, and then
    /// the request lines it saw. An empty answer drops the connection unanswered.
    fn registry(answers: &'static [&'static str]) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for answer in answers {
                let (mut conn, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(conn.try_clone().unwrap());
                let (mut first, mut len) = (String::new(), 0);
                lines.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    lines.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        len = n.trim().parse().unwrap();
                    }
                }
                lines.read_exact(&mut vec![0; len]).unwrap();
                seen.push(first.trim_end_matches(" HTTP/1.1\r\n").to_string());
                if let Some((head, body)) = answer.split_once('|') {
                    let n = body.len();
                    write!(conn, "HTTP/1.1 {head}\r\nconnection: close\r\ncontent-length: {n}\r\n\r\n{body}")
                        .unwrap();
                }
            }
            seen
        });
        (base, seen)
    }

    async fn upload(base: &str, waits: usize) -> Result<u64, String> {
        let sub = serde_json::json!({ "nonce": "42" });
        submit(base, "zk", "42", &sub, Duration::from_secs(10), &vec![Duration::ZERO; waits]).await
    }

    const RUN: &str = "POST /run?track=zk";

    #[tokio::test]
    async fn an_upload_outlives_a_dropped_connection_and_a_restart() {
        let (base, seen) = registry(&[
            "",
            "502 Bad Gateway|<html>",
            "429 Too Many Requests\r\nretry-after: 0|{\"error\":\"rate limit exceeded\"}",
            "200 OK|{\"run_id\":7}",
        ]);
        assert_eq!(upload(&base, 3).await, Ok(7));
        assert_eq!(seen.join().unwrap(), [RUN; 4]);
    }

    /// The registry took the first upload and its answer was lost.
    #[tokio::test]
    async fn a_run_already_recorded_is_reported_as_recorded() {
        let (base, seen) = registry(&[
            "",
            "400 Bad Request|{\"error\":\"nonce-used\"}",
            "200 OK|[{\"id\":8,\"nonce\":41},{\"id\":9,\"nonce\":42}]",
        ]);
        assert_eq!(upload(&base, 3).await, Ok(9));
        assert_eq!(seen.join().unwrap(), [RUN, RUN, "GET /leaderboard?track=zk"]);
    }

    #[tokio::test]
    async fn a_refusal_is_final() {
        let (base, seen) = registry(&["400 Bad Request|{\"error\":\"nonce-used\"}"]);
        assert_eq!(upload(&base, 3).await, Err("nonce-used".into()));
        assert_eq!(seen.join().unwrap(), [RUN]);
    }

    #[tokio::test]
    async fn it_gives_up_after_the_last_wait() {
        let (base, seen) = registry(&["503 Service Unavailable|busy"; 3]);
        let err = upload(&base, 2).await.unwrap_err();
        assert!(err.contains("503") && err.contains("busy"), "got: {err}");
        assert_eq!(seen.join().unwrap(), [RUN; 3]);
    }

    /// The statement crosses the wire as a string, and the DENSE submission
    /// must stay byte-identical to M5's: no `statement` key at all. (The
    /// registry defaults an absent field to dense, so adding one would be
    /// harmless — but "we did not touch the existing wire format" is a
    /// property worth pinning rather than asserting in a comment.)
    #[test]
    fn ai_statement_wire_values_and_dense_body_is_unchanged() {
        assert_eq!(AiStatement::Dense.as_str(), "dense");
        assert_eq!(AiStatement::CanonicalMoe.as_str(), "canonical-moe");
        assert_eq!(AiStatement::DensePeak.as_str(), "dense-peak");
        for st in [AiStatement::Dense, AiStatement::CanonicalMoe, AiStatement::DensePeak] {
            assert_eq!(AiStatement::parse(st.as_str()).unwrap(), st);
        }
        assert!(AiStatement::parse("sparse").is_err());
        assert_ne!(
            AiStatement::Dense.nonce_rule(),
            AiStatement::CanonicalMoe.nonce_rule()
        );
        assert_eq!(
            AiStatement::CanonicalMoe.nonce_rule(),
            "canonical-ordinal-v3"
        );

        let win = AiWinSubmission {
            extranonce: 7,
            cert_b64: "AA==".into(),
        };
        let dense = AiSubmission {
            nonce: "12345".into(),
            hardware: "hw".into(),
            prover_version: crate::miner::NOCKCHAIN_PIN.into(),
            grind_elapsed_ms: 42,
            wins: vec![win],
            statement: None,
            proving: None,
        };
        let v: serde_json::Value = serde_json::to_value(&dense).unwrap();
        assert!(
            v.get("statement").is_none(),
            "a dense submission must carry no statement field"
        );
        assert!(v.get("proving").is_none(), "nor a proving field");
        assert_eq!(v["wins"][0]["extranonce"], 7);

        let moe = AiSubmission {
            statement: Some(AiStatement::CanonicalMoe.as_str()),
            proving: Some(crate::pipeline::Proving::Pipelined.as_str()),
            ..dense
        };
        assert_eq!(
            serde_json::to_value(&moe).unwrap()["statement"],
            "canonical-moe"
        );
        assert_eq!(serde_json::to_value(&moe).unwrap()["proving"], "pipelined");
    }

    /// A registry challenge parses with or without the statement field: absent
    /// means a pre-M6 registry, which only ever issued dense challenges. The
    /// same is true of the granted tier, which a pre-B2a registry never echoes.
    #[test]
    fn ai_challenge_statement_is_optional() {
        let legacy: AiRegistryChallenge = serde_json::from_str(
            r#"{"nonce":"1","challenge":"00","target":"ff","k":4,
                "nonce_rule":"extranonce-le8-v1"}"#,
        )
        .unwrap();
        assert_eq!(legacy.statement, None);
        assert_eq!(legacy.attempts, None, "a pre-B2a registry echoes no tier");
        let moe: AiRegistryChallenge = serde_json::from_str(
            r#"{"nonce":"1","challenge":"00","target":"ff","k":4,
                "nonce_rule":"canonical-ordinal-v3","statement":"canonical-moe",
                "attempts":65536}"#,
        )
        .unwrap();
        assert_eq!(moe.statement.as_deref(), Some("canonical-moe"));
        assert_eq!(moe.attempts, Some(65_536));
    }

    /// **The tier parameter must not change the M5 request.** A dense mint with
    /// no tier is the URL M5 shipped; everything else appends.
    #[test]
    fn ai_challenge_url_is_backward_compatible() {
        assert_eq!(
            ai_challenge_url("https://nockmark.xyz/", AiStatement::Dense, None),
            "https://nockmark.xyz/challenge?track=ai"
        );
        assert_eq!(
            ai_challenge_url("https://nockmark.xyz", AiStatement::Dense, Some(1 << 20)),
            "https://nockmark.xyz/challenge?track=ai&attempts=1048576"
        );
        assert_eq!(
            ai_challenge_url("https://nockmark.xyz", AiStatement::CanonicalMoe, None),
            "https://nockmark.xyz/challenge?track=ai&statement=canonical-moe"
        );
        assert_eq!(
            ai_challenge_url("https://nockmark.xyz", AiStatement::CanonicalMoe, Some(4096)),
            "https://nockmark.xyz/challenge?track=ai&statement=canonical-moe&attempts=4096"
        );
    }

    /// The client's two statements derive DIFFERENT targets for the same tier,
    /// and each round-trips through its own expected-attempts rule — the
    /// client-side half of the property the registry pins server-side.
    #[test]
    fn client_statements_derive_their_own_tier_targets() {
        for tier in [1u64 << 12, 1 << 16, 1 << 24, 1 << 30] {
            let dense = AiStatement::Dense.target_for_attempts(tier).unwrap();
            let moe = AiStatement::CanonicalMoe.target_for_attempts(tier).unwrap();
            assert_ne!(dense, moe, "tier {tier}");
            assert_eq!(
                AiStatement::Dense.expected_attempts_per_win(&dense),
                tier as f64
            );
            assert_eq!(
                AiStatement::CanonicalMoe.expected_attempts_per_win(&moe),
                tier as f64
            );
        }
        // Ungranted tiers derive nothing rather than something close.
        assert_eq!(AiStatement::Dense.target_for_attempts(5_000), None);
    }

    #[test]
    fn hardware_summary_is_compact_and_capped() {
        let hw = crate::hardware::Hardware {
            cpu_model: Some("Apple M1 Max".into()),
            logical_cores: Some(10),
            physical_cores: Some(10),
            perf_cores: Some(8),
            eff_cores: Some(2),
            mem_bytes: Some(64 * (1u64 << 30)),
            os: "macOS 15.5".into(),
            arch: "aarch64".into(),
        };
        let s = hardware_summary(&hw);
        assert!(s.contains("Apple M1 Max"));
        assert!(s.contains("10c"));
        assert!(s.contains("64GB"));
        assert!(s.len() <= 128);

        let hw_long = crate::hardware::Hardware {
            cpu_model: Some("X".repeat(300)),
            logical_cores: None,
            physical_cores: None,
            perf_cores: None,
            eff_cores: None,
            mem_bytes: None,
            os: "os".into(),
            arch: "arch".into(),
        };
        // The registry rejects >128 bytes — the client must never send it.
        assert!(hardware_summary(&hw_long).len() <= 128);
    }
}
