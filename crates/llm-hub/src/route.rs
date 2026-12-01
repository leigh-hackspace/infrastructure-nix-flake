//! The request path: resolve a name to one row, put a box into the state that name asks
//! for, and hand the request to the engine. No choosing, ever.
//!
//! ## The one rule
//!
//! **A name is resolved only when it has exactly one answer.** That single sentence covers
//! every case, and it is why there is no order, no preference and no fallback in this file:
//!
//! * `services2/inkling-2-mini` — one row. Served.
//! * `qwen3.8-flash-next-coder-iq1m` — one row today would be two boxes, so it is refused
//!   with both qualified names in the message. Not because picking is hard, but because
//!   picking is the decision the design removed: a client that asked for a card and got a
//!   different one is worse off than one that got an error.
//! * `services9/anything`, or a pack this box does not offer — 404 naming that box's rows.
//! * A box that is down — 502 naming the box. **No other box appears in the response.**
//!
//! ## How the box is told
//!
//! One `ssh` to the box's `llm-node` account, which is the fleet's own hop shape
//! (`common/ssh-hop.nix`, rule 32) and keeps the box's control surface to one accepted key
//! and three verbs instead of a port to authenticate. It is *not* the fleet's shared hop
//! key: rule 33 requires an identity narrower than that, so the router has a key of its own
//! and the box accepts it only for the `llm-node` account, which owns nothing but the engine
//! it started. `BatchMode=yes` because a key that is not accepted must fail rather than ask
//! for a password in a unit with no terminal — the documented way a broken hop reads as "the
//! network is down".
//!
//! ## How the request is forwarded
//!
//! `curl`, to the front door's own LAN name, with the door's address pinned by
//! `--resolve`. Two reasons, both load-bearing:
//!
//! * The door's row for `strata.int` is what injects the engine key, so the router holds no
//!   credential at all — the rule every other caller in this fleet follows
//!   (`common/llm-hub-endpoints.nix`, `common/llm-endpoints.nix`). Reaching the engine's
//!   `10.3.1.21:8080` directly would put a key in a unit on the router.
//! * The pin means the resolution is not a question. The router runs on the box that
//!   *answers* `*.int`, and a router that asked its own dnsmasq to find its own nginx would
//!   be one editing of that table away from proxying to itself in a loop.
//!
//! ## Queue: depth, then deny
//!
//! Switching a card is not free (55 s to cold-load the Coder pack on services2, measured),
//! so a burst of requests naming two different packs would otherwise thrash the GPU
//! back and forth. Admission is a counter: at most `--queue-depth` requests may be waiting
//! on a box at once, and the next is refused with what is loading and how deep the line is.
//! The queue is **per box**, because the box is what the human chose — a global depth would
//! let one slow box starve the others, which is a decision about who gets served. There is
//! no wait budget and no cost estimate here: the router refuses on count, and never
//! estimates time.

use crate::plan::Combo;
use crate::plan::Row;
use common_json::parse;
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

/// What the request path needs, all of it rendered by the module: nothing here is a
/// secret, and none of it is an address a client can make the router resolve.
pub struct Config {
    /// Absolute path to `ssh`, named by the unit for the reason `llm-hub` names `curl`
    /// absolutely: a minimal PATH makes a missing tool look like a dead box.
    pub ssh: String,
    pub curl: String,
    /// The router's own key, and only useful for the `llm-node` accounts.
    pub key: String,
    /// `<user>@<address>` per plan box, rendered from `common/hosts.nix`.
    pub node_user: String,
    /// The door's own address, for `--resolve`: never a DNS lookup.
    pub door_addr: String,
    pub queue_depth: usize,
    /// Seconds a completion may run: the engine decides the answer is slow, and the router
    /// must not report that as a network failure.
    pub completion_timeout: u64,
}

/// One in-flight switch, for the deny message and for `/state`.
pub struct Queue {
    waiting: Mutex<HashMap<String, usize>>,
    depth: usize,
}

pub enum Admit {
    /// Counted in, and the caller must call `release`.
    In,
    /// Full: the tuple is (box, packs already queued).
    Full(String, usize),
}

impl Queue {
    pub fn new(depth: usize) -> Queue {
        Queue { waiting: Mutex::new(HashMap::new()), depth: depth.max(1) }
    }

    /// The counter's own tests: the depth is the only policy here, so it is the thing to
    /// pin. A queue that over-admits thrashes a card; one that under-admits is a 503 that
    /// reads as an outage, and the two failures look nothing alike on the page.
    pub fn admit(&self, box_id: &str, waiting: &AtomicUsize) -> Admit {
        let mut guard = match self.waiting.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let n = guard.entry(box_id.to_string()).or_insert(0);
        if *n >= self.depth {
            return Admit::Full(box_id.to_string(), *n);
        }
        *n += 1;
        waiting.fetch_add(1, Ordering::SeqCst);
        Admit::In
    }

    pub fn release(&self, box_id: &str) {
        let mut guard = match self.waiting.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if let Some(n) = guard.get_mut(box_id) {
            *n = n.saturating_sub(1);
        }
    }
}

/// What a resolved request means the router to do.
#[derive(Debug)]
pub enum Decision {
    Serve(Combo),
    /// A name with no answer, or more than one. The string is the client-facing reason and
    /// always names the menu, so a typo is one round trip rather than a bug report.
    Refuse(String),
}

/// Resolve a requested model name against the joined menu. Pure, and tested that way.
pub fn resolve(want: &str, rows: &[Row]) -> Decision {
    if want.is_empty() {
        return Decision::Refuse(format!("no `model` in the request. Offered: {}", menu_of(rows)));
    }
    if want.contains('/') {
        return match rows.iter().find(|r| r.combo.key == want) {
            Some(r) => Decision::Serve(r.combo.clone()),
            None => Decision::Refuse(format!(
                "{want:?} is not offered. Offered: {}",
                menu_of(rows)
            )),
        };
    }
    // Bare name: legal only while it has one answer. Counting rows is not choosing between
    // them — refusing *is* the no-decisions behaviour, and the message carries the choice
    // back to the human, where it belongs.
    let hits: Vec<&Row> = rows.iter().filter(|r| r.combo.pack == want).collect();
    match hits.len() {
        1 => Decision::Serve(hits[0].combo.clone()),
        0 => Decision::Refuse(format!("{want:?} is not offered. Offered: {}", menu_of(rows))),
        _ => {
            let keys: Vec<&str> = hits.iter().map(|r| r.combo.key.as_str()).collect();
            Decision::Refuse(format!(
                "{want:?} is loaded on {n} boxes, and this router does not pick between them: {}",
                keys.join(", "),
                n = hits.len()
            ))
        }
    }
}

fn menu_of(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "(nothing offered yet)".to_string();
    }
    rows.iter().map(|r| r.combo.key.as_str()).collect::<Vec<_>>().join(", ")
}

/// The box's own controller, as one ssh round trip. Returns its JSON, or the reason it
/// could not be had — and the reason is always reported, because "the box said nothing" and
/// "the box refused the key" are different incidents.
pub fn node_json(cfg: &Config, combo: &Combo, verb: &str, pack: &str) -> Result<serde::Json, String> {
    // The address, never the label: a router that resolves box names is one DNS edit away
    // from telling the wrong machine to move its GPU, and the wrong machine is the one that
    // answers with the model someone is waiting for.
    let target = format!("{}@{}", cfg.node_user, combo.addr);
    // Verbs, not paths. The box's forced command is what knows where `llm-node` lives
    // (`machines/services2/llm-node.nix`), so the request carries only the intent — and a
    // client that sent an absolute path would be refused by that very wrapper, which is the
    // proof the boundary is working rather than a reason to route around it.
    let remote = if pack.is_empty() {
        verb.to_string()
    } else {
        format!("{verb} {pack}")
    };
    let out = Command::new(&cfg.ssh)
        .args([
            "-i",
            &cfg.key,
            "-o",
            "BatchMode=yes",
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "ConnectTimeout=5",
            "-o",
            "StrictHostKeyChecking=yes",
            &target,
            &remote,
        ])
        .output()
        .map_err(|e| format!("{}: ssh {e}", combo.box_id))?;
    if !out.status.success() {
        return Err(format!(
            "{}: llm-node {verb} exited {}: {}",
            combo.box_id,
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    parse(&String::from_utf8_lossy(&out.stdout))
        .map_err(|e| format!("{}: bad llm-node json: {e}", combo.box_id))
}

/// Ask the box to run `pack`. A switch in flight is a *refusal*, not an error: the other
/// request that caused it is the thing to report.
#[derive(Debug)]
pub enum Loaded {
    Already,
    Switched(u64),
    /// (reason, seconds the switch has been running, if known)
    Busy(String),
    Failed(String),
}

pub fn ensure(cfg: &Config, combo: &Combo) -> Loaded {
    match node_json(cfg, combo, "ensure", &combo.pack) {
        Ok(j) => {
            let action = j.get("action").and_then(|v| v.as_str()).unwrap_or("");
            match action {
                "noop" => Loaded::Already,
                "loaded" => Loaded::Switched(j.get("switchMs").and_then(|v| v.as_u64()).unwrap_or(0)),
                other => Loaded::Failed(format!("llm-node said {other:?}")),
            }
        }
        // Exit 3 is the controller's lock: another switch is in flight on that box.
        Err(e) if e.contains("exited 3") || e.contains("in flight") => Loaded::Busy(e),
        Err(e) => Loaded::Failed(e),
    }
}

/// Wait until the engine behind a door name answers, or give up.
///
/// `llm-node` answers "the process is started"; that is not "the model is loaded". On this
/// fleet the gap is measured and it is not small — the Inkling pack takes ~2 s to read its
/// weights, the Coder pack about 55 s (`machines/services2/strata.nix`, time to `ready:`) — so
/// forwarding the instant a switch returns means connecting to a port that does not exist yet,
/// and the caller gets "no HTTP response" for an engine that was fine. The wait is bounded by
/// the declared cold-load cost plus a margin, so the number that decides it is the one already
/// on the menu, and the failure it produces is a named timeout rather than a truncation.
pub fn wait_ready(cfg: &Config, via: &str, budget_s: u64) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(budget_s.max(10));
    let resolve = format!("{via}:443:{}", cfg.door_addr);
    let mut last = String::from("not tried");
    while std::time::Instant::now() < deadline {
        let out = Command::new(&cfg.curl)
            .args([
                "-sS",
                "--fail",
                "--max-time",
                "5",
                "--connect-timeout",
                "3",
                "--resolve",
                &resolve,
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("https://{via}/v1/models"),
            ])
            .output();
        match out {
            Ok(o) if o.status.success() => return Ok(()),
            Ok(o) => {
                last = format!(
                    "{} {}",
                    String::from_utf8_lossy(&o.stdout).trim(),
                    String::from_utf8_lossy(&o.stderr).trim()
                );
            }
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(std::time::Duration::from_millis(2000));
    }
    Err(format!("{via} did not answer /v1/models within {budget_s}s (last: {last})"))
}

/// Forward one completion to the door, and get the engine's answer back verbatim.
///
/// Buffered, deliberately, in this version: `common-rs/web`'s `Reply` is a whole body, and
/// the alternative is a hand-rolled chunked pump between two pipes in the same commit that
/// adds the routing. The door's own row for these names already carries `proxyBuffering =
/// false` and a 3600 s timeout, so nothing between the engine and this call is buffering or
/// cutting; what is missing is only the incremental delivery, and that is the open item in
/// `docs/follow-ups.md`.
pub fn forward(cfg: &Config, via: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let dir = std::env::temp_dir().join(format!("llm-hub-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("body-{}", std::process::id()));
    let resolve = format!("{via}:443:{}", cfg.door_addr);
    let mut child = Command::new(&cfg.curl)
        .args([
            "-sS",
            "--fail-with-body",
            "--max-time",
            &cfg.completion_timeout.to_string(),
            "--connect-timeout",
            "10",
            "--resolve",
            &resolve,
            "-H",
            "content-type: application/json",
            "-X",
            "POST",
            "--data-binary",
            "@-",
            "-o",
            file.to_string_lossy().as_ref(),
            "-w",
            "%{http_code}",
            &format!("https://{via}{path}"),
        ])
        .stdin(std::process::Stdio::piped())
        // Not inherited. `spawn()` leaves stdout and stderr on the parent's fd, so `-w
        // %{http_code}` went into the journal (where the `200`s were sitting) while
        // `wait_with_output()` read back two empty pipes and reported "no HTTP response" for
        // requests that had succeeded. `output()` pipes them for you; this path cannot use
        // `output()` because the body has to be written after the spawn.
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: curl {e}", via))?;
    {
        // Written after the spawn rather than through `output()`: the body is the only
        // thing the engine needs, and a request that cannot be sent must not leave a curl
        // waiting on a stdin nobody will close.
        use std::io::Write;
        if let Some(mut si) = child.stdin.take() {
            si.write_all(body).map_err(|e| format!("{}: {e}", via))?;
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("{}: curl {e}", via))?;
    let code: u16 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(0);
    let body = std::fs::read(&file).unwrap_or_default();
    std::fs::remove_file(&file).ok();
    std::fs::remove_dir_all(&dir).ok();
    if code == 0 {
        // Everything curl gave us, because "no HTTP response" with an empty stderr is how a
        // wrong flag looks, and the previous version of this line could not tell that apart
        // from a dead engine: exit code, both streams, and whether anything was written.
        return Err(format!(
            "{via}: no HTTP response (curl exit {:?}, stdout {:?}, stderr {:?}, body {} bytes)",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr).trim(),
            body.len()
        ));
    }
    Ok((code, body))
}

/// Replace the `model` field so the engine sees the name it answers to, and everything else
/// byte-for-byte as the client sent it. Rewriting rather than re-serialising the whole body
/// is deliberate: a router that reserialises a request it does not understand is a router
/// that drops fields it has never heard of.
pub fn rewrite_model(body: &str, model: &str) -> Option<String> {
    let start = body.find("\"model\"")?;
    let colon = body[start..].find(':')? + start;
    let q1 = body[colon..].find('"')? + colon;
    let q2 = body[q1 + 1..].find('"')? + q1 + 1;
    let mut out = String::with_capacity(body.len());
    out.push_str(&body[..q1 + 1]);
    out.push_str(model);
    out.push_str(&body[q2..]);
    Some(out)
}

mod serde {
    pub use common_json::Json;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Combo;
    use crate::plan::Row;

    fn row(key: &str, box_id: &str, pack: &str) -> Row {
        Row {
            combo: Combo {
                key: key.into(),
                box_id: box_id.into(),
                addr: "10.0.0.9".into(),
                pack: pack.into(),
                title: key.into(),
                note: String::new(),
                via: "x.int.leighhack.org".into(),
                switchable: true,
                load_ms: 0,
            },
            state: "loaded".into(),
            context_window: Some(262144),
            context_source: "v1/models meta.n_ctx".into(),
            input: vec!["text".into()],
            reasoning: None,
            reasoning_source: String::new(),
            asked_unix: Some(1),
            node_state: None,
        }
    }

    fn rows() -> Vec<Row> {
        vec![
            row("services2/inkling-2-mini", "services2", "inkling-2-mini"),
            row("services2/qwen-coder", "services2", "qwen-coder"),
            row("services3/qwen-coder", "services3", "qwen-coder"),
        ]
    }

    fn served(d: Decision) -> String {
        match d {
            Decision::Serve(c) => c.key,
            Decision::Refuse(m) => panic!("refused: {m}"),
        }
    }

    #[test]
    fn a_qualified_name_selects_exactly_that_box_and_pack() {
        assert_eq!(served(resolve("services2/inkling-2-mini", &rows())), "services2/inkling-2-mini");
        assert_eq!(served(resolve("services3/qwen-coder", &rows())), "services3/qwen-coder");
    }

    #[test]
    fn a_bare_name_on_one_box_is_served_and_one_on_two_is_refused_naming_both() {
        // The measured case: the Coder pack answers on services2 and services3. Picking one
        // would be the decision this router is not allowed to make.
        let one = vec![row("services2/inkling-2-mini", "services2", "inkling-2-mini")];
        assert_eq!(served(resolve("inkling-2-mini", &one)), "services2/inkling-2-mini");

        match resolve("qwen-coder", &rows()) {
            Decision::Refuse(m) => {
                assert!(m.contains("services2/qwen-coder"), "{m}");
                assert!(m.contains("services3/qwen-coder"), "{m}");
            }
            other => panic!("must refuse, got {other:?}"),
        }
    }

    #[test]
    fn an_unknown_name_is_refused_with_the_menu() {
        match resolve("services2/nope", &rows()) {
            Decision::Refuse(m) => assert!(m.contains("services2/inkling-2-mini"), "{m}"),
            other => panic!("{other:?}"),
        }
        match resolve("", &rows()) {
            Decision::Refuse(m) => assert!(m.contains("no `model`"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_queue_admits_depth_then_denies_per_box() {
        let q = Queue::new(10);
        let n = AtomicUsize::new(0);
        for _ in 0..10 {
            assert!(matches!(q.admit("services2", &n), Admit::In));
        }
        match q.admit("services2", &n) {
            Admit::Full(b, depth) => assert_eq!((b.as_str(), depth), ("services2", 10)),
            Admit::In => panic!("admitted past the depth"),
        }
        // A different box is a different card, and one slow box must not starve it.
        assert!(matches!(q.admit("services3", &n), Admit::In));
        q.release("services2");
        assert!(matches!(q.admit("services2", &n), Admit::In));
    }

    #[test]
    fn only_the_model_field_moves_and_a_missing_one_is_no_rewrite() {
        let body = "{\"model\":\"services2/inkling-2-mini\",\"messages\":[],\"max_tokens\":40}";
        let out = rewrite_model(body, "inkling-2-mini").expect("rewritten");
        assert_eq!(out, "{\"model\":\"inkling-2-mini\",\"messages\":[],\"max_tokens\":40}");
        // A body with no `model` is not a completion request, and guessing one would be a
        // decision.
        assert!(rewrite_model("{\"messages\":[]}", "x").is_none());
    }
}
