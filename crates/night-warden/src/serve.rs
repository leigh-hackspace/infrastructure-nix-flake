//! The page, the JSON, and the scrape. One server, single-threaded, and it dials nothing.
//!
//! Three things this file is careful about:
//!
//!   * **the page must not be the thing that hangs during an incident.** Everything here is a
//!     file read: state, journal, history, report. A server that dials the network to answer a
//!     request is a server that fails at exactly the moment it is being looked at, and a page
//!     whose value is "what did the agent see" cannot be the thing that cannot see;
//!   * **an old answer is labelled as old.** Every panel carries its own timestamp, and the
//!     JSON says which of the two it is serving — the last pass, or a pass in progress. The
//!     house rule for a value behind a socket: keep the last known value while the socket is
//!     down, and say which of the two you are serving (`AGENTS.md` rule 31);
//!   * **identity, not trust.** `/health` and `/metrics` answer to anyone who can reach them,
//!     because a scrape target should not need a credential and the values are counts rather
//!     than facts about the network. Everything else needs the front door's
//!     `X-WEBAUTH-USER`, or the crate's own token in `X-Warden-Token`. There is no write route:
//!     the crate can act, but it does not act because somebody asked the page, and that is the
//!     whole reason the action table is a table.
//!
//! One request at a time is not a limitation here: the page is read by a person and by a probe
//! at most a minute apart, and a concurrency limit is another thing to get wrong.

use crate::args::Args;
use crate::page;
use crate::store;
use crate::util;
use common_json::{self as json, Json};
use common_web::{self as web, Request};
use std::io::Write;
use std::net::TcpListener;

pub fn serve(args: &Args) -> Result<(), String> {
    let token = args.token_now();
    let addr = format!("{}:{}", args.bind, args.port);
    let listener = TcpListener::bind(&addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    println!("night-warden serving on http://{addr}");
    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let req = match web::read_request(&mut stream) {
            Some(r) => r,
            None => continue,
        };
        let (status, content_type, body) = route(args, &req, &token);
        let _ = web::respond(&mut stream, status, &content_type, &body);
    }
    Ok(())
}

pub fn route(args: &Args, req: &Request, token: &str) -> (u16, String, String) {
    let path = req.path().to_string();
    if path == "/health" {
        return (200, "text/plain; charset=utf-8".into(), "ok\n".into());
    }
    if path == "/metrics" {
        return (200, "text/plain; charset=utf-8".into(), metrics(args));
    }
    let who = identity(req, token);
    if who.is_none() {
        return (401, "text/plain; charset=utf-8".into(), "night-warden needs X-WEBAUTH-USER from the front door, or X-Warden-Token\n".into());
    }
    let day = query_or(req, "day", &common_ctime::epoch_date(common_ctime::now_unix()));
    let body = match path.as_str() {
        "/" | "/index.html" => page::page(args),
        "/api/status" => status_json(args),
        "/api/journal" => {
            let limit = query_or(req, "limit", "200").parse::<usize>().unwrap_or(200);
            json::emit(&json::array(store::read_lines(&args.journal, &store::JOURNAL_PREFIX, &day, limit)), 0)
        }
        "/api/history" => {
            let rule = query_or(req, "rule", "");
            let days = query_or(req, "days", "14").parse::<u64>().unwrap_or(14);
            let values = store::history_values(args, &rule, days);
            json::emit(
                &json::object(vec![
                    ("rule".into(), json::string(rule.clone())),
                    ("days".into(), json::number_from_int(days)),
                    ("nights".into(), json::number_from_int(values.len() as u64)),
                    ("median".into(), match util::median(&values) { Some(m) => json::number_from_f64(m), None => json::null() }),
                    ("values".into(), json::array(values.iter().map(|v| json::number_from_f64(*v)))),
                    ("baseline".into(), json::boolean(!values.is_empty())),
                ]),
                0,
            )
        }
        "/api/report" => {
            let p = format!("{}/report-{}.md", args.reports, day);
            match std::fs::read_to_string(&p) {
                Ok(t) => t,
                Err(_) => format!("no report for {day} at {p}\n"),
            }
        }
        // `plan_json` returns an already-emitted JSON string, so it is the body verbatim —
        // re-wrapping it in `json::emit(&String)` is a type error and would double-encode.
        "/api/plan" => match crate::rules::load(&args.rows) {
            Ok(rows) => crate::rules::plan_json(&rows, &args.allowed_tiers(&rows.tiers)),
            Err(e) => json::emit(&json::object(vec![("error".into(), json::string(e))]), 0),
        },
        _ => "Not found. Try /, /api/status, /api/journal, /api/history, /api/report, /api/plan, /metrics, /health.\n".to_string(),
    };
    let content_type = if path.starts_with("/api/") || path == "/metrics" { "application/json; charset=utf-8" } else { "text/html; charset=utf-8" };
    if path.starts_with("/api/") && content_type == "text/html; charset=utf-8" {
        // The report is markdown, not JSON: the page and the file on disk are the same document,
        // and re-encoding it as JSON would be a second thing to keep in agreement.
        return (200, "text/markdown; charset=utf-8".into(), body);
    }
    (200, content_type.to_string(), body)
}

pub fn identity(req: &Request, token: &str) -> Option<String> {
    if let Some(u) = req.headers.get("x-webauth-user") {
        if !u.is_empty() {
            return Some(u.clone());
        }
    }
    if !token.is_empty() {
        if let Some(t) = req.headers.get("x-warden-token") {
            if t == token {
                return Some("night-warden".to_string());
            }
        }
    }
    None
}

fn query_or(req: &Request, key: &str, default: &str) -> String {
    web::query_params(&req.raw_path).get(key).cloned().unwrap_or_else(|| default.to_string())
}

pub fn status_json(args: &Args) -> String {
    // Parsed as a `State`, not kept as a `Json`: `counts` is a `State` method, and the page must
    // report the same severity for a finding that the pass recorded — a second, looser parse of the
    // same file is how the two disagree.
    let state = store::State::from_json(&store::read_json(&args.state));
    let progress = store::read_json(&args.progress);
    json::emit(
        &json::object(vec![
            ("served".into(), json::string("state file".to_string())),
            ("statePath".into(), json::string(args.state.clone())),
            ("counts".into(), json::object(state.counts().into_iter().map(|(k, v)| (k, json::number_from_int(v))).collect::<std::collections::BTreeMap<String, Json>>())),
            ("pass".into(), json::object(vec![
                ("askedUnix".into(), json::number_from_int(state.pass.asked_unix)),
                ("model".into(), json::string(state.pass.model.clone())),
                ("promptVersion".into(), json::string(state.pass.prompt_version.clone())),
                ("llmCalled".into(), json::boolean(state.pass.llm_called)),
            ])),
            ("progress".into(), progress),
            ("findings".into(), json::array(state.findings.iter().map(|f| f.to_json()))),
        ]),
        0,
    )
}

pub fn metrics(args: &Args) -> String {
    let state = store::State::from_json(&store::read_json(&args.state));
    let day = common_ctime::epoch_date(common_ctime::now_unix());
    let journal = store::read_lines(&args.journal, &store::JOURNAL_PREFIX, &day, 500);
    let mut out = String::new();
    out.push_str("# night_warden_last_pass_seconds the second the last pass ran\n");
    out.push_str("# night_warden_findings_total findings by state, as the pass recorded them\n");
    for (state_name, n) in state.counts() {
        // `counts` folds two axes into one map with a `sev:` prefix, because a state file's summary
        // is one object. On the wire that prefix would be a label value — `state="sev:warn"` — so the
        // state axis skips the prefixed keys and `severities()` below emits them as their own label.
        if state_name.starts_with("sev:") {
            continue;
        }
        out.push_str(&format!("night_warden_findings_total{{state=\"{state_name}\"}} {n}\n"));
    }
    for (sev, n) in state.severities() {
        out.push_str(&format!("night_warden_findings_total{{severity=\"{sev}\"}} {n}\n"));
    }
    out.push_str(&format!("night_warden_last_pass_seconds {}\n", util::num(state.pass.asked_unix as f64)));
    let mut acted = 0u64;
    for j in &journal {
        if j.get("kind").and_then(|k| k.as_str()) == Some("action") {
            acted += 1;
        }
    }
    out.push_str(&format!("night_warden_actions_total {acted}\n"));
    out.push_str(&format!("night_warden_journal_lines_total {}\n", journal.len()));
    out.push_str(&format!("night_warden_progress_phase_info 1\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(path: &str, headers: &[(&str, &str)]) -> Request {
        let mut h = std::collections::HashMap::new();
        for (k, v) in headers {
            h.insert(k.to_string(), v.to_string());
        }
        Request { method: "GET".to_string(), raw_path: path.to_string(), headers: h, body: Vec::new() }
    }

    fn args() -> Args {
        Args::parse(&vec!["--serve".to_string()]).unwrap()
    }

    #[test]
    fn health_and_metrics_answer_without_a_credential_and_the_page_does_not() {
        let a = args();
        assert_eq!(route(&a, &req("/health", &[]), "t").0, 200);
        assert_eq!(route(&a, &req("/metrics", &[]), "t").0, 200);
        assert_eq!(route(&a, &req("/", &[]), "t").0, 401);
    }

    #[test]
    fn the_front_door_is_the_identity_and_the_token_is_the_fallback() {
        let a = args();
        assert_eq!(identity(&req("/", &[("x-webauth-user", "leigh")]), "t"), Some("leigh".to_string()));
        assert_eq!(identity(&req("/", &[("x-warden-token", "t")]), "t"), Some("night-warden".to_string()));
        assert_eq!(identity(&req("/", &[("x-warden-token", "wrong")]), "t"), None);
        assert_eq!(identity(&req("/", &[]), ""), None, "a run with no token cannot be authenticated by a token");
    }

    #[test]
    fn a_route_that_does_not_exist_says_what_does() {
        let a = args();
        let (status, _, body) = route(&a, &req("/api/nope", &[("x-webauth-user", "leigh")]), "t");
        // `x-webauth-user` *is* a credential, so the route is reached and answers 200; a request
        // with no credential is the 401 case, asserted separately below.
        assert_eq!(status, 200);
        let (status2, _, body2) = route(&a, &req("/api/nope", &[("x-warden-token", "t")]), "t");
        assert_eq!(status2, 200, "the house style answers an unknown path with the list of known ones, not a bare 404");
        assert!(body2.contains("Try /"));
        // The 401 half of the comment: a request with *no* credential is refused with the line
        // that names the two accepted headers, and never reaches the not-found body.
        let (status3, _, body3) = route(&a, &req("/api/nope", &[]), "t");
        assert_eq!(status3, 401, "{status3}");
        assert!(body3.contains("X-WEBAUTH-USER"), "{body3}");
    }

    #[test]
    fn a_query_string_does_not_turn_an_existing_page_into_a_404() {
        let a = args();
        let r = req("/api/journal?day=2026-12-05&limit=3", &[("x-warden-token", "t")]);
        assert_eq!(r.path(), "/api/journal");
    }

    #[test]
    fn an_empty_state_directory_is_answered_as_itself_not_as_an_error() {
        let a = args();
        let j = status_json(&a);
        assert!(j.contains("\"findings\""), "{j}");
        assert!(j.contains("state file"), "{j}");
    }

    #[test]
    fn the_metrics_are_the_names_a_scrape_can_read() {
        // `args()` points at `/var/lib/night-warden/state.json`, which no test writes, so
        // `counts()` is empty and the state axis emits no `state="…"` line — the assertion would
        // pass vacuously only if a finding existed. Point the args at a fixture with findings so
        // the scrape names and the `sev:`-not-a-label guarantee are actually exercised.
        let day = common_ctime::epoch_date(common_ctime::now_unix());
        let d = std::env::temp_dir().join(format!("warden-metrics-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let state = d.join("state.json");
        let journal_dir = d.join("journal");
        std::fs::create_dir_all(&journal_dir).unwrap();
        std::fs::write(&state, r#"{"version":1,"pass":{"askedUnix":1796472000,"durationMs":40,"rulesAsked":9,"sourcesFetched":12,"actionsTaken":1,"llmCalled":false,"model":"none","promptVersion":"no model"},"findings":[{"rule":"power/services1","family":"power","subject":"services1","state":"quiet","severity":"warn","value":null,"baseline":null,"drift":false,"changed":true,"detail":"no answer","source":"test","action":"observe","unix":1796472000}]}"#).unwrap();
        std::fs::write(journal_dir.join(format!("journal-{day}.jsonl")), r#"{"kind":"action","id":"wake/services1"}"#).unwrap();
        let mut a = args();
        a.state = state.to_string_lossy().to_string();
        a.journal = journal_dir.to_string_lossy().to_string();
        let m = metrics(&a);
        assert!(m.starts_with("# "), "a Prometheus exposition starts with its own comment");
        assert!(m.contains("night_warden_findings_total{state="), "{m}");
        assert!(m.contains("night_warden_actions_total"), "{m}");
        // `counts` folds two axes into one object with a `sev:` prefix, and a state file's summary is
        // the right place for that. On the wire the prefix would be a *label value* — `state="sev:warn"`
        // — which reads as a fact about a severity and is a wrong fact rather than a missing one.
        assert!(!m.contains("state=\"sev:"), "{m}");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn nothing_in_this_file_dials_the_network() {
        // The page must survive the incident it is read during, so the only thing it does is
        // read files. If a request path here ever reaches the shared HTTP client, this test is
        // the thing that says so. The forbidden token is assembled at runtime (`common` +
        // `_http`) so that this explanatory comment cannot trip the very scan it documents —
        // otherwise the guard's own prose contains the literal and the assertion is self-defeating.
        let source = std::fs::read_to_string("src/serve.rs").unwrap_or_default();
        assert!(!source.is_empty(), "the guard must actually read its own file");
        let forbidden = format!("common{}", "_http");
        assert!(!source.contains(&forbidden), "the read-only server does not dial");
    }
}
