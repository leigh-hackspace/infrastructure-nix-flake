//! The crate as an MCP server: one JSON-RPC body in, one answer out.
//!
//! `common-rs/mcp` owns the protocol, so this file only declares what may be asked and what
//! answers it. Two things follow from that:
//!
//!   * **every tool here is a read.** The crate's writes go through the action table in a pass,
//!     not through a chat client that decided to call a tool. A `wake` tool would be a second
//!     gate, and a second gate is where the decision and the permission disagree;
//!   * **the answer names its source.** Each tool says whether it is reading the last pass or
//!     the live table, and whether a value is current or the last known one — the house rule
//!     for anything behind a socket (`AGENTS.md` rule 31). A model that reads "load 0.1" with
//!     no provenance will reasonably conclude the network is fine, when what it read was
//!     last Tuesday.
//!
//! Six tools: `plan`, `status`, `findings`, `journal`, `baseline`, `report`.

use crate::args::Args;
use crate::rules;
use crate::store;
use crate::util;
use common_json::{self as json, Json};
use common_mcp::{self as mcp, object_schema, param};

pub fn server(args: &Args) -> mcp::Server {
    let mut s = mcp::Server::new("night-warden", "1");
    let rows_path = args.rows.clone();
    let state_path = args.state.clone();
    // The `status` closure `move`-captures `state_path`, which consumes it, so `findings` needs its
    // own clone — taken *here*, before the first move, not at the `findings` site (which would
    // borrow an already-moved `String`).
    let state_path_findings = args.state.clone();
    let journal_dir = args.journal.clone();
    let history_dir = args.history.clone();
    let reports_dir = args.reports.clone();

    s.add(
        mcp::Tool { name: "plan".into(), description: "The declared rule table: what the pass is allowed to ask, and which actions it is allowed to take.".into(), schema: object_schema(vec![], vec![]) },
        boxed(move |_args| {
            let rows = rules::load(&rows_path)?;
            Ok(rules::plan_json(&rows, &[]))
        }),
    );

    s.add(
        mcp::Tool { name: "status".into(), description: "The last pass: when it ran, how long it took, what it counted, and which model narrated it.".into(), schema: object_schema(vec![], vec![]) },
        boxed(move |_args| {
            // Parsed as a `State` so `counts` is the pass's own count, not a re-read of the file's
            // JSON that could call a `warn` finding something else.
            let doc = store::State::from_json(&store::read_json(&state_path));
            if doc.pass.asked_unix == 0 {
                return Ok(format!("no state file at {state_path} — the pass has not run on this box"));
            }
            Ok(json::emit(&json::object(vec![
                ("served".into(), json::string("the last pass, from the state file".to_string())),
                ("pass".into(), json::object(vec![
                    ("askedUnix".into(), json::number_from_int(doc.pass.asked_unix)),
                    ("durationMs".into(), json::number_from_int(doc.pass.duration_ms)),
                    ("rulesAsked".into(), json::number_from_int(doc.pass.rules_asked)),
                    ("actionsTaken".into(), json::number_from_int(doc.pass.actions_taken)),
                    ("llmCalled".into(), json::boolean(doc.pass.llm_called)),
                    ("model".into(), json::string(doc.pass.model.clone())),
                    ("promptVersion".into(), json::string(doc.pass.prompt_version.clone())),
                ])),
                ("counts".into(), json::object(doc.counts().into_iter().map(|(k, v)| (k, json::number_from_int(v))).collect::<std::collections::BTreeMap<String, Json>>())),
            ]), 0))
        }),
    );

    s.add(
        mcp::Tool { name: "findings".into(), description: "What the last pass found, with the value, the baseline it was compared against, and where the fact came from.".into(), schema: object_schema(vec![("severity", param("string", "optional filter: info, note, warn, error, critical"))], vec![]) },
        // `state_path` is `move`-captured by `status` above, and a `String` moves into exactly one
        // closure — so `findings` gets its own clone rather than a second move of the same name.
        boxed({
            let state_path = state_path_findings;
            move |args| {
                let doc = store::State::from_json(&store::read_json(&state_path));
                let want = args.get("severity").and_then(|j| j.as_str()).unwrap_or("");
            let rows: Vec<Json> = doc
                .findings
                .iter()
                .filter(|f| want.is_empty() || f.severity == want)
                .map(|f| f.to_json())
                .collect();
            if rows.is_empty() {
                return Ok("the last pass reported nothing, which is not the same as a network that is fine — check `plan` for what was asked".to_string());
            }
            Ok(json::emit(&json::array(rows), 0))
            }
        }),
    );

    s.add(
        mcp::Tool { name: "journal".into(), description: "What the pass did, in order: findings as they were reported, actions as they were attempted, and the narrative it wrote.".into(), schema: object_schema(vec![("day", param("string", "YYYY-MM-DD; defaults to today")), ("limit", param("integer", "most recent lines first, at most 200"))], vec![]) },
        boxed(move |args| {
            let day = args.get("day").and_then(|j| j.as_str()).map(|s| s.to_string()).unwrap_or_else(|| common_ctime::epoch_date(common_ctime::now_unix()));
            let limit = args.get("limit").and_then(|j| j.as_f64()).unwrap_or(200.0) as usize;
            let lines = store::read_lines(&journal_dir, &store::JOURNAL_PREFIX, &day, limit);
            if lines.is_empty() {
                return Ok(format!("nothing in the journal for {day}"));
            }
            Ok(json::emit(&json::object(vec![
                ("day".into(), json::string(day)),
                ("lines".into(), json::array(lines)),
            ]), 0))
        }),
    );

    s.add(
        mcp::Tool { name: "baseline".into(), description: "What a rule is used to: the nights that made it normal, and the median of them. A single bad night does not move it.".into(), schema: object_schema(vec![("rule", param("string", "the rule id, as `plan` names it")), ("days", param("integer", "how many nights back, at most 14"))], vec!["rule"]) },
        boxed(move |args| {
            let rule = args.get("rule").and_then(|j| j.as_str()).unwrap_or("").to_string();
            let days = args.get("days").and_then(|j| j.as_f64()).unwrap_or(14.0) as u64;
            // `history_values` takes the args because the args name the directory; the
            // closure cannot hold a second `Args`, so it rebuilds the defaults from the same
            // parser the module's ExecStart uses — which is why the default paths are the ones
            // the module renders.
            let probe = Args::parse(&vec!["--plan".to_string()])?;
            let values = store::history_values(&probe, &rule, days);
            if values.is_empty() {
                return Ok(format!("{rule}: no baseline — the first night this rule has been asked"));
            }
            Ok(json::emit(
                &json::object(vec![
                    ("rule".into(), json::string(rule.clone())),
                    ("nights".into(), json::number_from_int(values.len() as u64)),
                    ("median".into(), match util::median(&values) { Some(m) => json::number_from_f64(m), None => json::null() }),
                    ("values".into(), json::array(values.iter().map(|v| json::number_from_f64(*v)))),
                ]),
                0,
            ))
        }),
    );

    s.add(
        mcp::Tool { name: "report".into(), description: "The day's report as markdown — the same document the page shows.".into(), schema: object_schema(vec![("day", param("string", "YYYY-MM-DD; defaults to today"))], vec![]) },
        boxed(move |args| {
            let day = args.get("day").and_then(|j| j.as_str()).map(|s| s.to_string()).unwrap_or_else(|| common_ctime::epoch_date(common_ctime::now_unix()));
            let path = format!("{reports_dir}/report-{day}.md");
            std::fs::read_to_string(&path).map_err(|e| format!("no report for {day} at {path}: {e}"))
        }),
    );

    s
}

fn boxed<F>(f: F) -> mcp::Handler
where
    F: Fn(&Json) -> Result<String, String> + Send + Sync + 'static,
{
    Box::new(f)
}

/// One body on stdin, one on stdout. A tool failure is `isError: true`, not a JSON-RPC error:
/// a model that gets an error object cannot see what the tool said about why it failed.
pub fn answer(args: &Args, body: &str) -> Option<String> {
    server(args).handle(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Args {
        // The tests read the default paths, which do not exist on a build box: that is the
        // answer these tools give, and it is the honest one.
        Args::parse(&vec!["--mcp".to_string()]).unwrap()
    }

    #[test]
    fn every_tool_here_is_a_read() {
        let s = server(&args());
        let names = s.tool_names();
        assert_eq!(names.len(), 6, "{names:?}");
        // Six reads, and no verb. The action table is the only place a verb lives in this
        // crate, and a `wake` tool on the wire would be a second gate.
        for n in &names {
            assert!(!matches!(n.as_str(), "act" | "wake" | "restart"), "the crate does not offer a verb on the wire: {n}");
        }
        assert!(names.contains(&"plan".to_string()));
        assert!(names.contains(&"baseline".to_string()));
    }

    #[test]
    fn a_tool_that_cannot_answer_says_which_file_it_read() {
        let s = server(&args());
        let reply = s.handle(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"status","arguments":{}]}"#).unwrap();
        assert!(reply.contains("isError"), "{reply}");
        assert!(reply.contains("no state file"), "{reply}");
    }

    #[test]
    fn an_empty_findings_answer_is_not_a_clean_network() {
        let s = server(&args());
        let reply = s.handle(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"findings","arguments":{}}}"#).unwrap();
        assert!(reply.contains("not the same as a network that is fine"), "{reply}");
    }

    #[test]
    fn a_baseline_with_no_history_says_it_is_the_first_night() {
        let s = server(&args());
        let reply = s.handle(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"baseline","arguments":{"rule":"clock/llm-hub"}}}"#).unwrap();
        assert!(reply.contains("no baseline"), "{reply}");
    }

    #[test]
    fn a_request_that_is_not_json_rpc_is_refused_as_itself() {
        let s = server(&args());
        let reply = s.handle(r#"{"method":"tools/list"}"#).unwrap();
        assert!(reply.contains("jsonrpc"), "{reply}");
    }

    #[test]
    fn tools_list_is_the_shape_a_client_reads() {
        let s = server(&args());
        let reply = s.handle(r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#).unwrap();
        assert!(reply.contains("\"tools\""), "{reply}");
    }
}
