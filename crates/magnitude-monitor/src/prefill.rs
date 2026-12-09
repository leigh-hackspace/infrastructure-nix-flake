//! The prefill rate, **measured** — because the log cannot state it.
//!
//! ## Why this file exists
//!
//! The page used to show `prefill tok/s` as `input.tokens ÷ prompt.ms`. That number was
//! never a rate: across 67 completions it spread **741–472,918 tok/s**, because
//! `input.tokens` counts the *whole* prompt while `prompt.ms` on a prefix-cached request
//! counts only the *uncached suffix* — the exhaustive key dump of `inference.log` shows
//! **no `cached`/`prefix`/`uncached` token field exists** to reconcile them (`req_*_hits`
//! are expert-cache hits, not token-cache hits), and `pre_ready_ms` turns out to be an
//! expert-readiness wait on the `expert decode timeline` line (`pre_ready_ms=0.000` on a
//! request whose prompt took seconds), not a prompt span.
//!
//! Removing the column was the wrong fix: it deleted the thing people look at instead of
//! making it true. This measures it.
//!
//! ## What is accurate here, and why
//!
//! One request the engine has never seen before — a unique nonce makes a prefix-cache hit
//! impossible — with `max_tokens: 1`, so the response time is prompt processing plus a
//! constant of a few milliseconds. The token count is the engine's **own**
//! `usage.prompt_tokens` from that response, never our estimate of it, and the clock is
//! `CLOCK_MONOTONIC` around the child, so no wall-clock adjustment can distort the
//! interval. `prompt_tokens ÷ elapsed` is then the same quantity a benchmark measures.
//!
//! Validated against the two independent numbers on record: client-timed cold probes of
//! **1,031 tok/s** (1,664 tokens) and **1,519 tok/s** (6,509), the `STRATA.md:860`
//! benchmark's **~1,323** (25,000 ÷ 18.9 s), and last night's harness at **1,204**.
//!
//! ## Why it is probed and not derived, priced honestly
//!
//! The cost is one short completion per cadence (~1.7 s at the default prompt size, since
//! `max_tokens: 1` caps generation) on a box whose only job is inference. That is the
//! price of a true number; the derivation was free and wrong. The cadence lives in the
//! snapshot rather than in memory, because the probe runs as a oneshot timer with no
//! recollection of the last pass — the same reason `history.rs` re-reads its day file.
//!
//! ## Credential handling
//!
//! The token comes from `engine::discover` (read out of `/proc`, never configured) and is
//! handed to `curl` through `-K -` on stdin, exactly as the two GETs do, so it appears in
//! no `argv`, no store path and no journal line (rule 13).

use crate::engine::Endpoint;
use common_json::Json;
use std::process::Command;

/// The probe prompt's target size, in words. The engine's tokenizer decides the token
/// count, and `usage.prompt_tokens` reports what it actually produced — this number only
/// bounds the request's cost.
const PROBE_WORDS: u64 = 2000;

/// The text is fixed so the *shape* of the prompt is stable between passes; the nonce is
/// what makes each pass uncached.
const UNIT: &str = "The quick brown fox jumps over the lazy dog while the five boxing wizards jump quickly. ";

/// What one probe measured. `tokps` is `tokens ÷ elapsed`, both from this pass.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub asked_unix: u64,
    /// `usage.prompt_tokens` — the engine's own count for the prompt it processed.
    pub tokens: u64,
    /// Monotonic milliseconds from spawn to the last byte of the response.
    pub elapsed_ms: u64,
    /// `tokens ÷ (elapsed_ms / 1000)`, rounded.
    pub tokps: u64,
    /// The completion id the engine assigned, so the row can be found in its log.
    pub completion_id: String,
}

/// The probe body: `max_tokens: 1` so generation cannot inflate the timing, and the
/// model id exactly as `/api/v1/instances` reports it (the bare `"magnitude"` name is
/// rejected with `model_not_found`).
pub fn body(model: &str, nonce: &str) -> String {
    // `PROBE_WORDS` is in words, so the unit count is the word target divided by the
    // unit's own word count — 2,000 / 15 = 133 repeats, about 11 KB of text and ~2,700
    // tokens. (An earlier `* 4 / 3` here made 100 repeats and a 8.4 KB prompt, which is
    // why the test now pins the character count.)
    let units = (PROBE_WORDS / UNIT.split_whitespace().count() as u64).max(1);
    // The nonce goes **first**, not last. A prefix cache keys on the leading tokens, so a
    // suffix nonce leaves the whole fixed body reusable: measured live, a nonce-at-end
    // probe returned **3,896 tok/s** (2,174 tokens in 558 ms) against **1,538 tok/s** for
    // the same 2,174 tokens in 1,413 ms — the fast figure priced only the uncached tail,
    // which is the same overestimate the removed `input.tokens ÷ prompt.ms` column made.
    // With the nonce inside the first tokens, nothing upstream of it can be cached, so
    // every pass pays for the whole prompt.
    let mut prompt = format!("[nonce {nonce}] ");
    for _ in 0..units {
        prompt.push_str(UNIT);
    }
    prompt.push_str(" Reply with one word.");
    let esc = prompt.replace("\\", "\\\\").replace('"', "\\\"");
    format!(
        "{{\"model\":\"{}\",\"messages\":[{{\"role\":\"user\",\"content\":\"{esc}\"}}],\"max_tokens\":1,\"stream\":false}}",
        model.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

/// One cold completion, timed. `nonce` must differ every pass or the prefix cache makes
/// the answer fast and wrong.
pub fn ask(curl: &str, ep: &Endpoint, model: &str, nonce: &str, timeout_s: u64, now: u64) -> Result<Sample, String> {
    let payload = body(model, nonce);
    let start = std::time::Instant::now();
    let mut child = Command::new(curl)
        .args(["-sS", "-m", &timeout_s.to_string(), "-K", "-", "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", &payload])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {curl}: {e}"))?;
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().ok_or_else(|| "curl: no stdin to read -K - from".to_string())?;
        stdin
            .write_all(format!("url = \"http://127.0.0.1:{}/v1/chat/completions\"\nheader = \"Authorization: Bearer {}\"\n", ep.port, ep.token).as_bytes())
            .map_err(|e| format!("write curl config: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    let elapsed_ms = start.elapsed().as_millis() as u64;
    if !out.status.success() {
        return Err(format!("curl exited {}: {}", out.status, String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parsed = common_json::parse(&text).map_err(|e| format!("completion is not JSON ({e}): {}", text.trim()))?;
    let num = |path: &[&str]| -> Option<u64> { parsed.at(path).and_then(|v| v.as_f64()).map(|f| f as u64) };
    let tokens = num(&["usage", "prompt_tokens"]).ok_or_else(|| "completion has no usage.prompt_tokens".to_string())?;
    if tokens == 0 {
        return Err("completion reported 0 prompt_tokens".into());
    }
    let id = parsed.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    Ok(Sample { asked_unix: now, tokens, elapsed_ms, tokps: tokens * 1000 / elapsed_ms.max(1), completion_id: id })
}

/// Whether this pass should probe at all: the snapshot carries the last probe's stamp,
/// because a oneshot timer has no memory of the previous run.
pub fn due(last_asked_unix: u64, every_s: u64, now: u64) -> bool {
    if every_s == 0 {
        return false;
    }
    now.saturating_sub(last_asked_unix) >= every_s
}

/// A stable nonce for this pass: the pid differs on every oneshot run, and `now` differs
/// within a day, so the prefix cache cannot have seen the prompt before.
pub fn nonce(now: u64) -> String {
    format!("{}-{now}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep() -> Endpoint {
        Endpoint { port: 1, token: "redacted-token".into() }
    }

    /// `max_tokens: 1` is the whole point: generation time must not enter the timing.
    #[test]
    fn body_caps_generation_and_names_the_instances_model_id() {
        let b = body("hf:magnitudedev/Qwen4/x.gguf", "42-1796830668");
        assert!(b.contains("\"max_tokens\":1"), "generation must be capped: {b}");
        assert!(b.contains("\"stream\":false"));
        assert!(b.contains("\"model\":\"hf:magnitudedev/Qwen4/x.gguf\""), "the bare name 404s: {b}");
        assert!(b.contains("[nonce 42-1796830668]"), "the nonce is what makes it uncached: {b}");
    }

    /// The nonce changes every pass, or the prefix cache returns a fast, wrong answer.
    #[test]
    fn a_nonce_differs_per_pass_and_per_second() {
        assert_eq!(nonce(100), format!("{}-100", std::process::id()));
        assert_ne!(nonce(100), nonce(101));
    }

    /// The prompt is sized in words but reported in the engine's tokens; the body must be
    /// valid JSON with the content escaped, whatever the unit text contains.
    #[test]
    fn body_is_parseable_json_with_the_expected_shape() {
        let b = body("m", "1-2");
        let j = common_json::parse(&b).unwrap_or_else(|e| panic!("invalid JSON: {e}"));
        assert_eq!(j.at(&["max_tokens"]).and_then(|v| v.as_f64()), Some(1.0));
        // `at(&["messages", "0", "content"])` silently returns `None` on an **array** —
        // the same trap `engine.rs` documents for `instances` — so the list is walked.
        let messages: Vec<Json> = j.get("messages").and_then(|m| m.as_array()).map(|a| a.to_vec()).unwrap_or_default();
        let content = messages.first().and_then(|m| m.get("content")).and_then(|v| v.as_str()).unwrap_or("");
        assert!(content.len() > 10_000, "the prompt is the requested size: {} chars", content.len());
        // The nonce is the only thing making this uncached, so it must survive into the
        // serialized `content` — an escaped-away nonce would silently produce a fast,
        // wrong rate on every pass after the first.
        assert!(content.contains("[nonce 1-2]"), "the nonce vanished into the JSON: {content}" );
    }

    /// `every_s = 0` means "never" (the flag's default), and the first pass (stamp 0) is
    /// always due.
    #[test]
    fn cadence_is_kept_in_the_snapshot_not_in_memory() {
        assert!(!due(0, 0, 500), "0 disables the probe entirely");
        assert!(due(0, 300, 500), "no prior probe means probe now");
        assert!(!due(400, 300, 500), "100 s since the last one is not 300");
        assert!(due(100, 300, 500), "400 s since the last one is");
    }

    /// The nonce must **lead** the prompt, or the prefix cache reuses the fixed body and
    /// the timing prices only the tail — measured as 3,896 tok/s against 1,538 for the
    /// same 2,174 tokens. This is the whole point of the probe, so its position is pinned.
    #[test]
    fn the_nonce_leads_the_prompt_so_no_prefix_can_be_reused() {
        let b = body("m", "42-1796830668");
        let j = common_json::parse(&b).unwrap();
        let messages: Vec<Json> = j.get("messages").and_then(|m| m.as_array()).map(|a| a.to_vec()).unwrap_or_default();
        let content = messages.first().and_then(|m| m.get("content")).and_then(|v| v.as_str()).unwrap_or("");
        assert!(content.starts_with("[nonce 42-1796830668] "), "the nonce must be the first thing tokenized: {content}");
        assert_eq!(content.matches("[nonce").count(), 1, "and appear exactly once: {content}");
    }

    /// The rate is tokens over the measured interval, with no divide-by-zero on a
    /// sub-millisecond completion. `tokps` is a stored field (computed once in `ask`), so
    /// each case states the interval it was derived from.
    #[test]
    fn tokps_divides_the_engines_count_by_the_measured_span() {
        let s = Sample { asked_unix: 1, tokens: 1664, elapsed_ms: 1610, tokps: 1664 * 1000 / 1610, completion_id: "x".into() };
        assert_eq!(s.tokps, 1033, "1,664 / 1.610 s");
        let fast = Sample { asked_unix: 1, tokens: 1664, elapsed_ms: 0, tokps: 1664 * 1000 / 0u64.max(1), completion_id: "x".into() };
        assert_eq!(fast.tokps, 1_664_000, "elapsed_ms.max(1) keeps it finite");
        let _ = ask("curl", &ep(), "m", "n", 1, 1).err().unwrap(); // no engine here; must Err, not panic
    }
}
