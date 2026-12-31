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
//! * The door's row for `strata-services2.int` is what injects the engine key, so the router holds no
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
// The two halves of the pump: `Read` for the engine's stdout, `TcpStream` for the client's
// socket, which `pump` owns and ends (see `route::Pumped`).
use std::io::Read;
use std::net::TcpStream;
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

/// What a relayed answer did. The socket is owned by the call, so there is nothing left for
/// the caller to write; the strings are for the journal.
pub enum Pumped {
    /// A complete answer: a head, the body as it arrived, and the end of the body.
    Answered,
    /// There was no engine answer to copy, so the hub's own 502 came out — the same shape the
    /// buffered route answers, with the row's facts on its head — and the string is what it
    /// says inside.
    Own(String),
    /// The copy broke part way into an answer that had already begun. The client's reader
    /// stopped where the body stopped; nothing may be written after it, because a head that
    /// already promised a body is on the wire.
    Truncated(String),
}

/// The hub's own answer, for the case where there is no engine answer to copy. Same shape as
/// `forward`'s route (a 502 carrying the reason, the row's facts on the head), so a client
/// cannot tell the two apart except by the words inside and the log line outside.
fn own_answer(mut stream: TcpStream, extra: Vec<(String, String)>, msg: String) -> Pumped {
    let mut reply = common_web::Reply::json(502, &common_json::error_object(&msg));
    reply.headers.extend(extra);
    if let Err(e) = reply.send(&mut stream) {
        return Pumped::Own(format!("the hub's own answer did not reach the client either: {e}"));
    }
    Pumped::Own(msg.clone())
}

/// Copy a child's stdout into `sink`, and **reap the child only after that copy ends** — one
/// function, because the ordering is the whole reason it exists.
///
/// A pipe holds 64 KiB. A `wait()` issued while the child may still be writing to its stdout is
/// therefore a deadlock as soon as the answer is longer than that, and an inference answer
/// always is: measured 2026-12-01 on `gw` with the first version of `pump`, five hub threads sat
/// in `waitpid` while five curls sat blocked in `write()` on a full pipe, and the clients got
/// *zero bytes* — no head, no body, not even the hub's own 502 — for the whole `--max-time`.
/// `forward` above cannot hit this, because it hands curl a **file** to write to and so may
/// always reap; the moment a child's stdout is a pipe, drain first, always. The same ordering is
/// why `abandon` below is a function rather than a `child.wait()` at a call site.
///
/// A sink that fails — the client hung up mid-stream, the ordinary case for a model that turns
/// out to be slow — kills the child rather than leaving it generating tokens for nobody, and the
/// reap after a kill cannot hang: SIGKILL is not blockable, and the child's write end of the pipe
/// closed when it died.
fn relay(
    mut child: std::process::Child,
    mut pipe: std::process::ChildStdout,
    mut sink: impl FnMut(&[u8]) -> std::io::Result<()>,
) -> Result<(), String> {
    let mut err: Option<String> = None;
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => {
                break;
            }
            Ok(n) => {
                if let Err(e) = sink(&buf[..n]) {
                    err = Some(format!("{e}"));
                    let _ = child.kill();
                    break;
                }
            }
            Err(e) => {
                err = Some(format!("{e}"));
                let _ = child.kill();
                break;
            }
        }
    }
    drop(pipe);
    let reaped = child.wait();
    match err {
        Some(e) => Err(e),
        None => reaped.map(|_| ()).map_err(|e| e.to_string()),
    }
}

/// Give up on an answer this call has decided not to copy: kill, close the pipe, reap.
/// `relay`'s ordering rule applies here too — which is why this is a function and not a
/// `child.wait()` written at the call site, the shape that cost the network twenty minutes.
fn abandon(mut child: std::process::Child, pipe: Option<std::process::ChildStdout>) {
    let _ = child.kill();
    drop(pipe);
    let _ = child.wait();
}

/// Forward one completion **as it arrives**, rather than collecting it and sending it.
///
/// `forward` above is buffered, and on this fleet the buffer is the whole latency of an
/// answer: measured 2026-12-01 through the door, a streaming request whose answer was 346
/// server-sent events came back with `time_starttransfer` equal to `time_total` — 26 s — because
/// the hub read the engine's whole body into a file and answered once. A client that renders
/// tokens as they arrive (pi does, and its own request carries `"stream": true`) therefore waits
/// for the *entire* generation before its first word, and a long one pays a client's per-request
/// timeout for an engine that was answering the whole time. The pump writes every piece the
/// engine sends as its own chunked body chunk and flushes it, with `TCP_NODELAY` and
/// `X-Accel-Buffering: no` — the two things `common-rs/web::stream` names as the whole feature,
/// which this call site cannot provide by hand.
///
/// ## The two ways the first version of this was wrong, both measured the same day
///
/// **The head it reads is `HTTP/2`, not `HTTP/1.1`.** The door's `*.int` vhosts negotiate h2 over
/// TLS, and curl's `-i` prints the negotiated version: the real first line, read with `od -c`, is
/// `HTTP/2 200 \r\n`. So a parser that insists on `HTTP/1.1` fails *every* answer this route can
/// get — and fails as "there was no answer", which is the loudest-looking possible reading of a
/// bug that was in fact silent (`parse_head`). `forward` never noticed because it takes the status
/// from `-w %{http_code}`, which prints a number regardless of version: the flags that made the
/// buffered route boring are exactly what made it correct.
///
/// **The child may not be reaped while its stdout is still a pipe.** See `relay`. Both are the
/// same class as the three parse errors in `docs/building-rust-code.md`: a route that is written,
/// compiles, passes its unit tests, and has never met the door it dials.
///
/// ## What is deliberately not streamed
///
/// The engine's first byte arrives after this call's caller has already paid the model switch and
/// the readiness wait, so opening a stream before that wait would mean committing a `200` before
/// knowing one, and a load that then fails is a `502` decision with a `200` head already on the
/// wire. The load wait stays what it always was — named, bounded, a `504` rather than a
/// truncation — and the silence during it is the open half of this finding (`docs/follow-ups.md`).
///
/// ## Why the head comes from `-i`
///
/// The body *is* stdout now, so a `-w %{http_code}` write-out would land inside the stream being
/// forwarded, and the alternative — `--dump-header` to a file polled for the status line — has a
/// race worth naming, since that file's write sits in libc's stdio buffer while the 64 KiB pipe
/// behind the body fills, which one long answer reaches: curl blocked in a body write, hub blocked
/// on a header file that will never flush. `-i` puts head and body in the one stream, in order.
pub fn pump(cfg: &Config, via: &str, path: &str, body: &[u8], extra: Vec<(String, String)>, mut stream: TcpStream) -> Pumped {
    let resolve = format!("{via}:443:{}", cfg.door_addr);
    let mut child = match Command::new(&cfg.curl)
        .args([
            "-s",
            // curl's stdout is a pipe here, so libc's full buffering would hold a buffer-full of
            // events between writes; `-N` is what makes the engine's arrival pattern visible to
            // the reader below.
            "-N",
            // The head comes down in front of the body in the same stream, and is ours to parse
            // (see above). curl de-chunks the body after it, so the framing written below is ours
            // alone and nothing is framed twice.
            "-i",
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
            &format!("https://{via}{path}"),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Err(e) => {
            return own_answer(stream, extra, format!("{via}: curl {e}"));
        }
        Ok(c) => c,
    };
    {
        use std::io::Write;
        if let Some(mut si) = child.stdin.take() {
            if let Err(e) = si.write_all(body) {
                drop(si);
                let pipe = child.stdout.take();
                abandon(child, pipe);
                return own_answer(stream, extra, format!("{via}: the request could not be sent: {e}"));
            }
        }
    }
    let mut pipe = match child.stdout.take() {
        Some(p) => p,
        None => {
            return own_answer(stream, extra, format!("{via}: curl gave no stdout to pump"));
        }
    };
    // The head, one byte at a time to the blank line: it is small, and a whole-read here would
    // eat the first bytes of the body, which are the answer and must be forwarded.
    let mut head_buf: Vec<u8> = Vec::new();
    let mut head_err = String::new();
    loop {
        let mut one = [0u8; 1];
        match pipe.read(&mut one) {
            Ok(0) => {
                head_err = "the engine answered nothing".to_string();
                break;
            }
            Ok(_) => {
                head_buf.push(one[0]);
                if head_buf.len() >= 4 && &head_buf[head_buf.len() - 4..] == b"\r\n\r\n" {
                    break;
                }
                if head_buf.len() > 16 * 1024 {
                    head_err = "the engine's head is over 16 KiB".to_string();
                    break;
                }
            }
            Err(e) => {
                head_err = format!("{e}");
                break;
            }
        }
    }
    let head = String::from_utf8_lossy(&head_buf).to_string();
    let (code, content_type) = match parse_head(&head) {
        None => {
            // Do not `wait()` here: an engine mid-answer is blocked on a pipe nobody is reading,
            // and this branch is exactly the case the first version of this route hung in.
            let why = if head_err.is_empty() {
                "no status line".to_string()
            } else {
                head_err.clone()
            };
            let head_len = head_buf.len();
            abandon(child, Some(pipe));
            return own_answer(stream, extra, format!("{via}: no HTTP head from the engine ({why}, head {head_len} bytes)"));
        }
        Some(pair) => pair,
    };
    // An error, or a body with no events to deliver early: keep the whole-body framing (a
    // `Content-Length` answer, which is every other client of this endpoint already reads) rather
    // than a chunked copy of something that is already complete. A non-2xx *stream* lands here for
    // the same reason as the load wait above: an error is a decision about the request, and a
    // client that reads a framing error as an empty answer is the bug this half of the file exists
    // to stop.
    if code != 200 || !content_type.contains("event-stream") {
        let mut body_bytes: Vec<u8> = Vec::new();
        let relayed = relay(child, pipe, |b| {
            body_bytes.extend_from_slice(b);
            Ok(())
        });
        if let Err(e) = relayed {
            return own_answer(stream, extra, format!("{via}: the engine's answer stopped coming: {e}"));
        }
        let label = if content_type.is_empty() { "application/json" } else { content_type.as_str() };
        let mut reply = common_web::Reply::new(code, label, body_bytes);
        reply.headers.extend(extra);
        if let Err(e) = reply.send(&mut stream) {
            return Pumped::Truncated(format!("{via}: the answer did not reach the client: {e}"));
        }
        return Pumped::Answered;
    }
    let mut streamed = common_web::StreamReply::new(code, content_type.as_str());
    streamed.headers.extend(extra);
    let mut body_writer = match streamed.open(stream) {
        Err(e) => {
            // The head never reached the client, so this is still a decision that can be
            // reported — but the child has to go, or it generates for a socket nobody holds.
            abandon(child, Some(pipe));
            return Pumped::Truncated(format!("{via}: the client's socket died before the answer: {e}"));
        }
        Ok(w) => w,
    };
    let copied = relay(child, pipe, |b| {
        // One chunk per read, and the flush is inside `write`: batching the engine's events into
        // fewer, bigger writes is the exact thing `common-rs/web::stream` exists to prevent.
        body_writer.write(b)
    });
    if let Err(e) = copied {
        return Pumped::Truncated(format!("{via}: the answer stopped: {e}"));
    }
    if let Err(e) = body_writer.finish() {
        return Pumped::Truncated(format!("{via}: the answer ended on the way to the client: {e}"));
    }
    Pumped::Answered
}

/// The `-i` head block: the status the client must be answered with, and the content type the
/// body must be labelled with. `None` means "there is no answer to copy", which is the caller's
/// own 502 rather than a status — and a `200` here with an unreadable body is deliberately *not*
/// cleaned up into something friendlier, because a copy that quietly changes what the engine said
/// is a copy nobody can audit.
///
/// **Any `HTTP/<version>` is accepted, and that is a measured fact rather than generosity:** the
/// door serves h2 on the `*.int` names, so curl's `-i` prints `HTTP/2 200 ` (first bytes, `od
/// -c`: `H T T P / 2   2 0 0   \r \n`). A check for the literal `HTTP/1.1` rejects every answer
/// this route can be given, and reports it as "the engine sent no head" — the least informative
/// sentence this file could write about a status line that was sitting right there.
///
/// The content type is copied rather than asserted: what was measured 2026-12-01 before this
/// change is a `text/event-stream` body served under an `application/json` head, which a strict
/// parser reads as one JSON document that fails to parse. A head with no content type at all comes
/// back empty here, and `pump` labels only that case `application/json`, which is the label this
/// route's own refusions have always used.
pub fn parse_head(head: &str) -> Option<(u16, String)> {
    let mut parts = head.lines().next().unwrap_or("").split_whitespace();
    if !parts.next().unwrap_or("").starts_with("HTTP/") {
        return None;
    }
    let code: u16 = parts.next().unwrap_or("").parse().unwrap_or(0);
    if code == 0 {
        return None;
    }
    let mut content_type = String::new();
    for line in head.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-type") {
                content_type = v.trim().to_string();
            }
        }
    }
    Some((code, content_type))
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
                card: String::new(),
                addr: "10.0.0.9".into(),
                pack: pack.into(),
                abliterated: false,
                model_id: String::new(),
                title: key.into(),
                note: String::new(),
                via: "x.int.leighhack.org".into(),
                switchable: true,
                load_ms: 0,
                params: String::new(),
                speed: String::new(),
                speed_source: String::new(),
            },
            state: "loaded".into(),
            context_window: Some(262144),
            context_source: "v1/models meta.n_ctx".into(),
            // A live number: this pass measured it, so there is no second date.
            context_asked_unix: None,
            input: vec!["text".into()],
            reasoning: None,
            reasoning_source: String::new(),
            asked_unix: Some(1),
            node_state: None,
            live_speed: None,
            live_speed_asked_unix: None,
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

    #[test]
    fn the_head_the_door_sends_is_http2_and_a_head_is_still_a_head_in_1_1() {
        // Verbatim from the door, read with `od -c` on 2026-12-01: the `*.int` vhosts negotiate
        // h2 over TLS, so curl's `-i` prints `HTTP/2 200 ` — and the first version of `pump`
        // compared that token to the literal `HTTP/1.1`, so every answer this route can be given
        // was reported as "the engine sent no head".
        let h2 = "HTTP/2 200 \r\nserver: nginx\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n";
        let (code, ctype) = parse_head(h2).expect("the head the door actually sends is an answer");
        assert_eq!(code, 200);
        assert!(ctype.contains("event-stream"), "{ctype}");
        // Both forms the door can put on this socket, and the two refusals that are not.
        assert_eq!(parse_head("HTTP/1.1 502 Bad Gateway\r\ncontent-type: application/json\r\n\r\n").unwrap().0, 502);
        assert!(parse_head("").is_none(), "nothing is not an answer");
        assert!(parse_head("data: {\"id\":\"x\"}\r\n\r\n").is_none(), "a body is not a head");
    }

    #[test]
    fn relay_drains_a_pipe_bigger_than_the_pipe_before_it_reaps_the_child() {
        // A pipe holds 64 KiB, so reaping while the child may still be writing is a deadlock on
        // any answer longer than that — measured 2026-12-01 on `gw`, five hub threads in
        // `waitpid` against five curls blocked in `write()`, clients at zero bytes. The channel
        // timeout is the test: a regression here must fail rather than hang the suite.
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("head -c 200000 /dev/urandom")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("sh");
        let pipe = child.stdout.take().expect("a stdout pipe");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut got: Vec<u8> = Vec::new();
            let ran = relay(child, pipe, |b| {
                got.extend_from_slice(b);
                Ok(())
            });
            let _ = tx.send((got.len(), ran));
        });
        let (copied, ran) = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("relay never returned: that is the 64 KiB drain-before-reap deadlock");
        assert_eq!(copied, 200000, "{ran:?}");
        ran.expect("no copy error");
    }

    #[test]
    fn a_sink_that_fails_kills_the_child_instead_of_generating_for_nobody() {
        // pi hanging up mid-generation is the ordinary case. `relay` must stop the engine copy
        // and come back with the reason, not sit reading a stream nobody is waiting for.
        let mut child = Command::new("sh")
            .arg("-c")
            .arg("yes x | head -c 4000000")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("sh");
        let pipe = child.stdout.take().expect("a stdout pipe");
        let ran = relay(child, pipe, |_| Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe)));
        assert!(ran.is_err(), "the sink's error is the caller's report: {ran:?}");
    }
}
