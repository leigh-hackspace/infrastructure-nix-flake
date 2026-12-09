//! magnitude-monitor: what Magnitude is running at, on one page.
//!
//! Every number here is *asked*, never copied. The flake supplies where to ask (the
//! engine's own app API on loopback, and the engine's own log path); the expert-bank
//! slots, the disk spill, the per-request `tok/s` and the CPU-site jobs come out of the
//! engine, because those are the facts that moved under a live session on 2026-12-09 and
//! a hand-copied dashboard would have kept asserting the old ones (AGENTS.md rule 31).
//!
//! Three modes, for the reason `llm-hub` states and this crate inherits: the two jobs
//! fail differently, so one process would mix them.
//!
//! * `--probe` asks the app API, reads the log's tail, writes `--state` atomically,
//!   prints one line, and exits **0 even with a dead engine** — it runs from a timer, and
//!   a failed unit there buys nothing except hiding the line that says which read failed.
//!   A failed read carries the last good block forward, with *its* `asked_unix`, so the
//!   page can label it `last reported` rather than present a stale number as live.
//! * `--serve` answers `GET /` (the page) and `GET /state` (the same facts, machine-shaped),
//!   reading the file per request so a wedged probe cannot take the page down.
//! * `--status` prints the probe's line from the file, having asked nobody — for a poller
//!   or a person standing on the box.
//!
//! The bind is the LAN address, like every other front-door page here (`frigate-monitor`
//! does the same), and the gate is `common/front-door.nix`'s `lan` ACL rather than the
//! socket. It used to *refuse* a non-loopback bind — which made the declared URL a
//! permanent 502, because the front door runs on `gw`, another box, and a router cannot
//! reach a `127.0.0.1` listener. The page reads nothing secret (the engine token is read
//! from `/proc` at ask time and never rendered), so the row's ACL is the right gate.

mod engine;
mod history;
mod page;
mod prefill;
mod requests;
mod snapshot;

use common_service::arg;
use std::io::Write;
use std::net::TcpListener;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn usage() -> ! {
    println!(
        "magnitude-monitor {VERSION} — what Magnitude is running at, on one page.

  --probe              ask the engine, read the log, write --state, print one line, exit 0
  --serve              answer GET / (the page) and GET /state (the same facts)
  --status             print that line from --state, without asking
  --state PATH         state file (required; written by --probe, read by the others)
  --log PATH           the engine's log (required; ~/.magnitude/logs/inference.log)
  --bind ADDR          --serve bind (default 0.0.0.0; the front door's lan ACL is the gate)
  --port N             --serve port (default 8214)
  --curl PATH          curl to ask with (default curl; the unit names it absolutely)
  --ss PATH            ss to find the supervisor's port with (default ss)
  --proc PATH          /proc to discover the supervisor in (default /proc)
  --timeout SECONDS    per request (default 15)
  --max-requests N     rows kept in the requests table (default 30)
  --history DIR        append one JSONL line per pass to DIR/history-YYYY-MM-DD.jsonl
                       (no default: absent means keep no history)
  --history-days N     prune whole day files older than N (default 90)
  --prefill-probe-every N  probe the prefill rate every N seconds (default 0 = never;
                       the probe spends GPU time, so the unit opts in explicitly)
  --help
"
    );
    std::process::exit(0);
}

/// Write, then rename. A page must never read a half-written file.
fn atomic_write(path: &str, text: &str) -> Result<(), String> {
    let tmp = format!("{path}.tmp");
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{tmp}: {e}"))?;
        f.write_all(text.as_bytes()).map_err(|e| format!("{tmp}: {e}"))?;
        f.flush().map_err(|e| format!("{tmp}: {e}"))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{path}: {e}"))
}

fn load(path: &str) -> Option<snapshot::Snapshot> {
    let text = std::fs::read_to_string(path).ok()?;
    snapshot::Snapshot::from_json(&text).ok()
}

fn cmd_probe(state: &str, log: &str, curl: &str, ss: &str, proc_root: &str, timeout_s: u64, max_rows: usize, history_dir: &str, history_days: u64, prefill_every_s: u64) -> i32 {
    let now = epoch();
    let previous = load(state);
    let meminfo = snapshot::meminfo();

    // Two independent reads, carried independently: the socket can be down while the log
    // is readable, and the reverse. Each block keeps the stamp of the pass that measured it.
    let engine = engine::ask(curl, ss, proc_root, timeout_s, now);
    // One read of each source, then split the outcome into "the value" and "why not", so a
    // growing log cannot be observed twice with different lengths.
    let engine_note = engine.as_ref().err().cloned();
    let engine = engine.ok();
    let rows_result = requests::read(log, max_rows);
    let row_note = rows_result.as_ref().err().cloned();
    let rows = rows_result.ok();

    let mut notes: Vec<String> = Vec::new();
    if let Some(err) = &row_note {
        notes.push(format!("log: {err}"));
    }

    let mut snap = match (engine.as_ref(), previous) {
        (Some(e), _) => snapshot::Snapshot::from_engine(e, meminfo, rows.unwrap_or_default(), log, now),
        (None, Some(old)) => {
            // Carry the engine's blocks with their own `asked_unix`; refresh the wall-clock
            // fact (meminfo) and the log rows, which did not fail.
            notes.insert(0, format!("engine: {}", engine_note.unwrap_or_else(|| "read failed".into())));
            let mut s = old;
            s.generated_unix = now;
            s.meminfo = meminfo;
            s.log_path = log.to_string();
            if let Some(r) = rows {
                s.requests = r;
                s.requests_asked_unix = now;
            }
            s
        }
        (None, None) => {
            // Nothing to carry: there is no page to lie with, so say so and leave the
            // unit's journal holding why. A zeroed snapshot would look like an idle engine.
            eprintln!(
                "magnitude-monitor: nothing to report — {}",
                notes.first().cloned().unwrap_or_else(|| engine_note.unwrap_or_else(|| "engine read failed".into()))
            );
            return 1;
        }
    };

    // The prefill probe is a *third* independent read, and the most expensive one: it
    // spends GPU time, so it runs on its own cadence kept in the snapshot (a oneshot
    // timer has no memory). Carried like the other blocks — the last measured rate stays
    // on the page with `prefill.error` naming the pass that failed, rather than dropping
    // to a dash that would look like a measurement of zero.
    if prefill::due(snap.prefill.asked_unix, prefill_every_s, now) {
        match engine::discover(ss, proc_root)
            .and_then(|ep| prefill::ask(curl, &ep, &snap.bank.model_id, &prefill::nonce(now), timeout_s, now))
        {
            Ok(sample) => {
                snap.prefill = snapshot::Prefill {
                    asked_unix: sample.asked_unix,
                    tokens: sample.tokens,
                    elapsed_ms: sample.elapsed_ms,
                    tokps: sample.tokps,
                    completion_id: sample.completion_id,
                    error: String::new(),
                };
            }
            Err(err) => {
                notes.push(format!("prefill: {err}"));
                // Recorded even when no probe has ever succeeded: `asked_unix == 0` renders
                // as a dash ("no probe yet"), and the JSON still carries *why* — otherwise
                // the first pass of a deploy (which raced the engine's restart here) left
                // zeros with an empty `error`, which reads as "nothing has run" rather than
                // "the attempt failed because the engine was mid-restart".
                snap.prefill.error = err;
            }
        }
    }

    if let Err(err) = atomic_write(state, &snap.to_json()) {
        eprintln!("magnitude-monitor: {err}");
        return 1;
    }

    // The history is a *secondary* output: a full disk must not turn a good probe into a
    // failed one, because `/state` and the page are what a person acts on. So a history
    // error is a note on the printed line and in the journal, never a non-zero exit — the
    // same split `notes` already uses for the engine and the log.
    if !history_dir.is_empty() {
        if let Err(err) = history::append_bank(history_dir, &snap) {
            notes.push(format!("history: {err}"));
        }
        if let Err(err) = history::append_prefill(history_dir, &snap) {
            notes.push(format!("history: {err}"));
        }
        if let Err(err) = history::append_newest_request(history_dir, &snap) {
            notes.push(format!("history: {err}"));
        }
        if let Err(err) = history::prune(history_dir, history_days, now) {
            notes.push(format!("history: {err}"));
        }
    }

    let mut line = format!("magnitude-monitor: {}", snap.one_line());
    if !notes.is_empty() {
        line.push_str(&format!(" (carried: {})", notes.join(", ")));
    }
    println!("{line}");
    0
}

fn cmd_status(state: &str) -> i32 {
    match load(state) {
        Some(s) => {
            println!("magnitude-monitor: {}", s.one_line());
            0
        }
        None => {
            eprintln!("magnitude-monitor: {state} is missing or unreadable — has --probe run?");
            1
        }
    }
}

fn cmd_serve(bind: &str, port: u16, state: &str) -> i32 {
    let listener = match TcpListener::bind(format!("{bind}:{port}")) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("magnitude-monitor: cannot bind {bind}:{port}: {e}");
            return 1;
        }
    };
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let Some(req) = common_web::read_request(&mut stream) else { continue };
        let path = req.path().split('?').next().unwrap_or("/").to_string();
        let text = std::fs::read_to_string(&state).unwrap_or_default();
        let reply = match path.as_str() {
            "/" | "/index.html" => match snapshot::Snapshot::from_json(&text) {
                // `html`, not `text`: `page::render` emits a full document, and a
                // `text/plain` body is a page the browser shows as marked-up source rather
                // than a page.  `common_web::Reply::html` is the helper it should have used
                // from the start.
                Ok(s) => common_web::Reply::html(200, &page::render(&s)),
                Err(_) => common_web::Reply::text(503, "magnitude-monitor: no snapshot yet — has `--probe` run?"),
            },
            "/state" => common_web::Reply::new(200, "application/json", text.into_bytes()),
            "/healthz" => common_web::Reply::text(200, "ok\n"),
            _ => common_web::Reply::text(404, "not found\n"),
        };
        let _ = common_web::write_response(
            &mut stream,
            reply.status,
            &reply.content_type,
            &reply.body,
            &reply.headers,
        );
    }
    0
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.iter().any(|a| a == "--help") {
        usage();
    }
    let state = arg(&argv, "--state", None);
    let log = arg(&argv, "--log", None);
    let bind = arg(&argv, "--bind", Some("0.0.0.0"));
    let port: u16 = arg(&argv, "--port", Some("8214")).parse().unwrap_or(8214);
    let curl = arg(&argv, "--curl", Some("curl"));
    let ss = arg(&argv, "--ss", Some("ss"));
    let proc_root = arg(&argv, "--proc", Some("/proc"));
    let timeout_s: u64 = arg(&argv, "--timeout", Some("15")).parse().unwrap_or(15);
    let max_rows: usize = arg(&argv, "--max-requests", Some("30")).parse().unwrap_or(30);
    // The history directory is **not** defaulted: an empty string means "do not write one",
    // so a unit that forgets the flag keeps no history rather than writing to a guessed
    // path. The module names `/var/lib/magnitude-monitor` explicitly.
    let history_dir = arg(&argv, "--history", Some(""));
    let history_days: u64 = arg(&argv, "--history-days", Some("90")).parse().unwrap_or(90);
    // `0` (the default) means "never probe": the probe spends GPU time, so it is opt-in
    // per unit rather than per binary — the same default-off discipline as `--history`.
    let prefill_every_s: u64 = arg(&argv, "--prefill-probe-every", Some("0")).parse().unwrap_or(0);

    if state.is_empty() || log.is_empty() {
        eprintln!("magnitude-monitor: --state and --log are both required");
        std::process::exit(2);
    }
    if argv.iter().any(|a| a == "--probe") {
        std::process::exit(cmd_probe(&state, &log, &curl, &ss, &proc_root, timeout_s, max_rows, &history_dir, history_days, prefill_every_s));
    }
    if argv.iter().any(|a| a == "--status") {
        std::process::exit(cmd_status(&state));
    }
    if argv.iter().any(|a| a == "--serve") {
        std::process::exit(cmd_serve(&bind, port, &state));
    }
    usage();
}
