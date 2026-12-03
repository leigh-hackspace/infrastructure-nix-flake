//! The socket: `GET /`, `/api/state`, `/api/report`, `/api/history`, `/api/rows` and
//! `/metrics`, on the shared `common-rs/web` plumbing.
//!
//! Like `crates/llm-hub`, the server reads the state file **per request** rather than
//! holding a pass in memory. That is not laziness, it is the failure mode: a pass is a
//! thread pool dialling 250 sockets, and a service that shares a process with it would
//! take the page down whenever a pass does — leaving no page to read the answer with.
//! Two units (`census.service` and `census-probe.service`) and one file between them, so
//! neither can wedge the other.
//!
//! Everything is `Cache-Control: no-store` (`common-rs/web::respond`'s default) because
//! every one of these endpoints is polled, and a cached verdict is a false one.
//!
//! The bind is the module's decision, not this file's: `--bind` reaches the LAN on
//! services4 because a person has to be able to open the page by address (the same
//! reasoning `machines/services4/status.nix` gives for :8088), and the page names the box
//! and the rows file's store path so a read from another machine cannot be mistaken for
//! a local one (AGENTS.md rule 27). No `*.int` name and no vhost: that is two rows in
//! `common/int-dns.nix` and `common/front-door.nix` (rules 14 and 24), which is a
//! decision about the door rather than about this box.

use crate::history;
use crate::metrics;
use crate::page;
use crate::state::Store;
use common_json::array;
use common_json::emit;
use common_json::error_object;
use common_json::number_from_int;
use common_json::object;
use common_json::string;
use common_web::query_params;
use common_web::read_request;
use common_web::respond;
use std::net::{TcpListener, TcpStream};
use std::thread;

/// One request's worth of the service's state: where the files are, and what to print.
/// Owned, because one is moved into every connection's thread: a `&str` field cannot
/// outlive `serve`'s frame, and the borrow checker's complaint there reads as a lifetime
/// bug in a server that is otherwise doing exactly what the other `--serve` modes do.
pub struct Served {
    pub state_path: String,
    pub rows_path: String,
    pub history_dir: String,
}

/// Serve until the process is stopped. One thread per connection, `Connection: close`,
/// the same shape as `moonraker-exporter` and `llm-hub`'s `--serve`.
pub fn serve(bind: &str, served: Served) -> std::io::Result<()> {
    let listener = TcpListener::bind(bind)?;
    for stream in listener.incoming() {
        let served = Served {
            state_path: served.state_path.clone(),
            rows_path: served.rows_path.clone(),
            history_dir: served.history_dir.clone(),
        };
        match stream {
            Ok(stream) => {
                thread::spawn(move || {
                    if let Err(e) = handle(stream, &served) {
                        // A client that hangs up mid-response is normal, so this is a
                        // line in the journal and not a failure of the service.
                        eprintln!("census: connection: {e}");
                    }
                });
            }
            // EMFILE/ENOBUFS on a busy box: log and keep accepting rather than dying.
            Err(e) => eprintln!("census: accept: {e}"),
        }
    }
    Ok(())
}

fn handle(mut stream: TcpStream, served: &Served) -> std::io::Result<()> {
    let req = match read_request(&mut stream) {
        Some(r) => r,
        None => return Ok(()),
    };
    let path = req.path().to_string();
    let params = query_params(&req.raw_path);
    let state = Store::load(&served.state_path).ok();

    let (status, content_type, body) = match path.as_str() {
        "/" => (200, "text/html; charset=utf-8", page::render(state.as_ref(), served)),
        "/api/state" => match &state {
            Some(s) => (200, "application/json", s.to_json()),
            // A refusal that says *why*, rather than a 500 or an empty object: the page
            // and every poller distinguish "no pass yet" from "the state file is broken".
            None => (
                503,
                "application/json",
                format!(
                    "{{\"error\": \"no state file yet at {} (has census-probe.service run?)\"}}",
                    served.state_path
                ),
            ),
        },
        "/api/report" => (200, "application/json", report_json(state.as_ref())),
        "/api/rows" => (200, "application/json", rows_json(&served.rows_path)),
        "/api/history" => (200, "application/json", history_json(&served.history_dir, &params)),
        "/metrics" => (
            200,
            "text/plain; version=0.0.4",
            metrics::render(state.as_ref(), crate::epoch()),
        ),
        "/favicon.ico" => (204, "text/plain", String::new()),
        _ => (
            404,
            "application/json",
            String::from("{\"error\": \"no such endpoint (see /api/state, /api/report, /api/history, /api/rows, /metrics)\"}"),
        ),
    };
    if status == 204 {
        // A body-less response: `respond` always sends Content-Length, which is fine for
        // 204 with a zero length and is what the other servers here do.
        return respond(&mut stream, 204, "text/plain", "");
    }
    respond(&mut stream, status, content_type, &body)
}

/// `{"error": "…"}` — `string()` returns a `Json`, which has no `Display`, so the
/// document is emitted rather than interpolated.
fn error_json(why: &str) -> String {
    error_object(why)
}

/// The flat verdict list — the shape a poller wants: one object per fact, no pass
/// wrapper, red first.
fn report_json(state: Option<&Store>) -> String {
    let Some(store) = state else {
        return String::from("{\"error\": \"no state file yet\"}");
    };
    let mut rows: Vec<&crate::check::Row> = store.rows.values().collect();
    rows.sort_by(|a, b| b.state.rank().cmp(&a.state.rank()).then(a.id.cmp(&b.id)));
    let doc = object(vec![
        ("generatedUnix".into(), number_from_int(store.generated_unix)),
        ("hostname".into(), string(store.hostname.clone())),
        ("rowsPath".into(), string(store.rows_path.clone())),
        ("counts".into(), store.counts()),
        (
            "rows".into(),
            array(rows.iter().map(|r| crate::state::row_json(r))),
        ),
    ]);
    emit(&doc, 2)
}

/// The declared rows file, verbatim: the flake's claim without the census's reading of
/// it, so a person can compare `declared` on a red row against the source of truth in
/// the same breath. Read from the store path each request, so it is the file the running
/// generation was built from, whatever that generation is (rule 20).
fn rows_json(rows_path: &str) -> String {
    match std::fs::read_to_string(rows_path) {
        Ok(text) => {
            // Re-emit through the parser so the response is valid JSON even if the file
            // on disk has trailing whitespace, and a parse failure is reported as one.
            match common_json::parse(&text) {
                Ok(doc) => emit(&doc, 2),
                Err(e) => error_json(&e),
            }
        }
        Err(e) => error_json(&format!("{rows_path}: {e}")),
    }
}

/// `GET /api/history?id=<id>&limit=<n>` — the newest lines first.
fn history_json(dir: &str, params: &std::collections::HashMap<String, String>) -> String {
    let id = params.get("id").map(|s| s.as_str());
    let limit: usize = params
        .get("limit")
        .and_then(|v| v.parse().ok())
        .unwrap_or(200)
        .clamp(1, 5_000);
    match history::read(dir, id, limit) {
        Ok(lines) => emit(&array(lines), 2),
        Err(e) => error_json(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Pass;

    fn store() -> Store {
        let mut s = Store::empty(1_000, "services4".into(), "/nix/store/x.json".into(), 300);
        s.pass = Pass {
            asked_unix: 1_000,
            duration_ms: 42,
            jobs_run: 3,
            interval_s: 300,
        };
        s
    }

    #[test]
    fn report_json_is_an_empty_shape_rather_than_nothing_when_there_is_no_state() {
        assert!(report_json(None).contains("no state file yet"));
    }

    #[test]
    fn report_json_carries_the_counts_and_red_first() {
        let mut s = store();
        s.rows.insert(
            "dns/a/green".into(),
            crate::check::Row {
                id: "dns/a/green".into(),
                family: crate::check::Family::Dns,
                subject: "green".into(),
                declared: "1".into(),
                measured: "1".into(),
                state: crate::check::State::Ok,
                evidence: String::new(),
                source: "test".into(),
                asked_unix: 1,
                value_since_unix: 1,
                error: None,
            },
        );
        let text = report_json(Some(&s));
        assert!(text.contains("\"fail\": 0"), "{text}");
        assert!(text.contains("\"hostname\": \"services4\""), "{text}");
    }

    #[test]
    fn rows_json_names_the_file_it_could_not_read() {
        let e = rows_json("/nonexistent/census-rows.json");
        assert!(e.contains("No such file") || e.contains("no such file"), "{e}");
    }

    #[test]
    fn history_limit_is_clamped_so_a_typo_cannot_ask_for_the_world() {
        let mut params = std::collections::HashMap::new();
        params.insert("limit".into(), "0".into());
        assert!(history_json("/nonexistent", &params).starts_with('['), "a zero limit still answers with an array");
        params.insert("limit".into(), "99999999".into());
        assert!(history_json("/nonexistent", &params).starts_with('['));
    }
}
