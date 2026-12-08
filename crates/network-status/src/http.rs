//! The routing table: which path answers what, and with which reason.
//!
//! The other half of the split `docs/follow-ups.md` named — `args` owns the flags,
//! `main` owns the sampler loop, and this file owns the table that used to sit
//! between them in `main.rs`.
//!
//! The rules the tests below keep are the ones that cost somebody a day, and they
//! apply to every route here:
//!
//!   * **a disabled verb says which switch disabled it, and never answers an empty
//!     success.** `/api/connections` with `--no-conns`, `/api/leases` with no
//!     `--leases-file`, `/api/servers` with no `--servers` and `/api/wake/<name>`
//!     with no `--wake` all answer 404 with the flag named, because an empty table
//!     or an empty object reads as "checked, and there were none" — a conclusion an
//!     operator would act on.
//!   * **an unreadable source is 503 with the operating system's own words**, not a
//!     200 with nothing in it (`/api/leases`).
//!   * **the write verb needs the door's header** (`POST /api/wake/<name>`,
//!     `wake.rs`), because "the ACL is the access control" is a statement about who
//!     may *read* this box's `/proc`, not about who may change a box's state.
//!   * **`Reply` carries `Vec<u8>`**, because one asset is a wasm binary: the shell
//!     is `text/html` and cacheable-but-not, the bundle is cacheable, and an unknown
//!     path falls back to the shell so a bookmark of `/#leases` still opens.

use crate::args::Args;
use crate::flows;
use crate::flows::Query as FlowQuery;
use crate::leases;
use crate::model::{HistoryPoint, Snapshot, State};
use crate::probe;
use crate::render::{history_json, metrics_text, snapshot_json};
use crate::servers;
use crate::serve::{page, serve_asset};
use crate::wake;
use common_json::quoted;
use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::Arc;

/// The filter `/api/connections` uses when the request asks for none.
pub fn conn_query(args: &Args) -> FlowQuery {
    FlowQuery {
        min_age: args.conn_min_age,
        min_bytes: args.conn_min_bytes,
        min_bps: 0.0,
        needle: None,
        kind: None,
        sort: flows::Sort::Rate,
        limit: args.conn_max_rows,
    }
}

/// The filter `/api/leases` uses when the request asks for none.
pub fn lease_query(args: &Args) -> leases::Query {
    leases::Query {
        max_left: -1,
        needle: None,
        vlan: None,
        net: None,
        limit: args.lease_max_rows,
        sort: leases::Sort::Expires,
        reverse: false,
    }
}

/// `["vlan225","vlan226"]` — small helper the config's VLAN list needs.
pub fn json_strings(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|s| quoted(s)).collect();
    format!("[{}]", inner.join(","))
}

/// `args.local` as a JSON array of the prefix strings as given.
pub fn local_prefixes_json(args: &Args) -> String {
    let inner: Vec<String> = args.local_nets.specs().iter().map(|s| quoted(s)).collect();
    format!("[{}]", inner.join(","))
}

/// The snapshot's metrics plus the connection table's.  Kept out of
/// `metrics_text` so that function stays a pure rendering of one snapshot and
/// its tests need no state; the two halves are exported under separate
/// `router_connection*` names for the same reason.
pub fn metrics_with_conns(s: &Snapshot, state: &State, args: &Args) -> String {
    let mut out = metrics_text(s);
    if args.conns {
        out.push_str(&state.flows.lock().unwrap().metrics(args.conn_min_age));
    }
    if let Some(path) = args.wan_metrics_file.as_deref() {
        if let Ok(wan) = std::fs::read_to_string(path) {
            out.push_str(&wan);
            if !wan.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

pub fn route(
    method: &str,
    path: &str,
    query: &HashMap<String, String>,
    headers: &HashMap<String, String>,
    state: &State,
    args: &Args,
) -> common_web::Reply {
    match (method, path) {
        ("GET", "/api/config") => common_web::Reply::json(
            200,
            &format!(
                r#"{{"wan":{},"title":{},"interval":{},"connections":{{"enabled":{},"min_age":{},"min_bytes":{},"max_rows":{},"stale":{},"local_prefixes":{}}},"leases":{{"enabled":{},"ttl":{},"max_rows":{},"vlans":{}}},"wan_status":{{"enabled":{}}}}}"#,
                quoted(&args.wan),
                quoted(&args.title),
                args.interval.as_secs(),
                args.conns,
                args.conn_min_age,
                args.conn_min_bytes,
                args.conn_max_rows,
                args.conn_stale,
                local_prefixes_json(args),
                args.leases,
                args.lease_ttl,
                args.lease_max_rows,
                json_strings(&args.local_nets.vlan_labels()),
                args.wan_status_file.is_some(),
            ),
        ),
        ("GET", "/api/snapshot") => {
            let g = state.last.lock().unwrap();
            match g.as_ref() {
                Some(s) => common_web::Reply::json(200, &snapshot_json(s, args)),
                None => common_web::Reply::json(
                    503,
                    r#"{"error":"no data yet (first router probe in progress)"}"#,
                ),
            }
        }
        ("GET", "/metrics") => {
            let g = state.last.lock().unwrap();
            let ctype = "text/plain; version=0.0.4; charset=utf-8";
            match g.as_ref() {
                Some(s) => common_web::Reply::new(
                    200,
                    ctype,
                    metrics_with_conns(s, state, args).into_bytes(),
                ),
                None => common_web::Reply::new(
                    200,
                    ctype,
                    "no data yet (first router probe in progress)"
                        .as_bytes()
                        .to_vec(),
                ),
            }
        }
        ("GET", "/api/history") => {
            let g = state.history.lock().unwrap();
            let points: Vec<&HistoryPoint> = g.iter().collect();
            common_web::Reply::json(200, &history_json(&points))
        }
        ("GET", "/api/connections") => {
            if !args.conns {
                return common_web::Reply::json(
                    404,
                    r#"{"error":"connection table disabled (started with --no-conns)"}"#,
                );
            }
            let defaults = conn_query(args);
            let q = flows::parse_query(query, &defaults);
            let g = state.flows.lock().unwrap();
            common_web::Reply::json(200, &g.json(&q, &defaults, args.interval.as_secs()))
        }
        ("GET", "/api/leases") => {
            // Three ways this can be off, each said out loud rather than answered
            // with an empty table: the operator disabled it, no lease file was
            // configured, or the file exists and this process may not read it.
            if !args.leases {
                return common_web::Reply::json(
                    404,
                    r#"{"error":"lease table disabled (started with --no-leases)"}"#,
                );
            }
            let Some(path) = args.leases_file.as_deref() else {
                return common_web::Reply::json(
                    404,
                    r#"{"error":"lease table disabled (no --leases-file)"}"#,
                );
            };
            let defaults = lease_query(args);
            let q = leases::parse(query, &defaults);
            match leases::json(
                path,
                &q,
                &defaults,
                probe::now_ts(),
                &args.local_nets,
                args.lease_ttl,
                args.lease_max_rows,
            ) {
                Ok(body) => common_web::Reply::json(200, &body),
                // The file is root-only unless `machines/gw/lease-reader.nix`
                // has put this account in its group; a 503 with the OS's own
                // words is the receipt for that, not a table that reads empty.
                Err(e) => common_web::Reply::json(503, &format!(r#"{{"error":{}}}"#, quoted(&e))),
            }
        }
        // The WAN supervisor's own status. It is a file rather than a shared
        // data structure on purpose: the daemon must keep working if this
        // dashboard is stopped, and the dashboard must show the last known
        // ranking if the daemon restarts. Missing is an error, never `{}`.
        ("GET", "/api/wan") => match args.wan_status_file.as_deref() {
            None => common_web::Reply::json(
                404,
                r#"{"error":"WAN status disabled (no --wan-status)"}"#,
            ),
            Some(path) => match std::fs::read_to_string(path) {
                Ok(body) => common_web::Reply::new(200, "application/json", body.into_bytes()),
                Err(e) => common_web::Reply::json(
                    503,
                    &format!(
                        r#"{{"error":{}}}"#,
                        quoted(&format!("cannot read {path}: {e}"))
                    ),
                ),
            },
        },
        // The Servers tab (`/api/servers`).  Empty server list means the tab is
        // not configured, and the handler answers 404 rather than `{}`.  The
        // health cache travels with it: rule 31's cache is process-wide, and
        // the handler serves it and refreshes behind it.
        ("GET", "/api/servers") => servers::handler(args, &state.flows, &state.health),
        // The one write verb this box serves, and the only route that reads a
        // header.  `wake.rs` owns the reasons for each status; what the table
        // adds is that a GET does not match, so a wake cannot be triggered by a
        // link, an `<img>`, or a browser's own prefetch.
        ("POST", _) if path.starts_with("/api/wake/") => {
            let name = common_web::percent_decode(&path["/api/wake/".len()..]);
            wake::handler(args, state, &name, headers)
        }
        // The SPA. `/assets/…` is the embedded bundle; anything else is a page route,
        // which a single-page app answers with its own index.html — that is why a bookmark
        // of `/#leases` or a stray `/favicon.ico` still opens the page instead of 404ing.
        ("GET", "/") => {
            let mut r = page(&args.title);
            // One-time cache flush for a browser holding a pre-tab bundle: visit
            // `/?flush=1` and the old wasm is evicted before the shell loads it.
            if query.get("flush").map(|v| v == "1").unwrap_or(false) {
                r.headers
                    .push(("Clear-Site-Data".to_string(), "\"cache\"".to_string()));
            }
            r
        }
        ("GET", p) if p.starts_with("/assets/") => match serve_asset(&p[8..]) {
            Some(r) => r,
            None => page(&args.title),
        },
        ("GET", p) => match serve_asset(p.trim_start_matches('/')) {
            Some(r) => r,
            None => page(&args.title),
        },
        _ => common_web::Reply::json(404, r#"{"error":"not found"}"#),
    }
}

pub fn handle_client(mut stream: TcpStream, state: &Arc<State>, args: &Args) {
    let request = match common_web::read_request(&mut stream) {
        Some(request) => request,
        None => return,
    };

    // request.path() drops any query string so asset routes resolve by path;
    // /api/connections is the one GET route that reads the query string, and it
    // reads it off the raw path through the shared parser.
    let query = common_web::query_params(&request.raw_path);
    let reply = route(
        &request.method,
        request.path(),
        &query,
        &request.headers,
        state,
        args,
    );
    // `send`, not `respond`: an asset needs a `Cache-Control` of its own, and the body is
    // bytes because one of them is a wasm binary.
    let _ = reply.send(&mut stream);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nets::Localness;
    use crate::model::tests::test_args;

    fn args_with(conns: bool) -> Args {
        let mut args = test_args();
        args.conns = conns;
        args
    }

    /// A `Reply` body is bytes, because one of the things this server answers is a wasm
    /// binary; the tests read it as text because the assertions are about sentences.
    fn body_of(r: &common_web::Reply) -> String {
        String::from_utf8_lossy(&r.body).to_string()
    }

    #[test]
    fn the_connection_endpoints_follow_the_switch() {
        // `--no-conns` is for a probe target with no conntrack table of its own;
        // it must not answer the endpoint with an empty table that looks like a
        // quiet network, and it must not lose the rest of the API either.
        let state = Arc::new(State::new(&[], None));
        let off = args_with(false);
        let on = args_with(true);
        let empty = HashMap::new();

        let r = route("GET", "/api/connections", &empty, &empty, &state, &off);
        assert_eq!(r.status, 404, "{}", body_of(&r));
        let r = route("GET", "/api/connections", &empty, &empty, &state, &on);
        assert_eq!(r.status, 200);
        let r = route("GET", "/api/snapshot", &empty, &empty, &state, &off);
        assert_eq!(
            r.status,
            503,
            "no snapshot before the first probe: {}",
            body_of(&r)
        );

        // The config is what the SPA reads its min-age default out of, so it has
        // to say the same thing the filter will.
        let cfg = body_of(&route("GET", "/api/config", &empty, &empty, &state, &on));
        assert!(
            cfg.contains(&format!("\"min_age\":{}", on.conn_min_age)),
            "{cfg}"
        );
        assert!(cfg.contains("\"enabled\":true"), "{cfg}");
        assert!(cfg.contains("\"interval\":5"), "{cfg}");
    }

    #[test]
    fn the_lease_endpoint_follows_the_switch_and_says_which_reason() {
        // Three ways `/api/leases` can be off, and each has a different sentence:
        // the operator disabled it, no file was configured, or the file is there
        // and this process may not read it.  None of them may answer with an empty
        // table, because "no DHCP clients" is a conclusion an operator acts on.
        let state = Arc::new(State::new(&[], None));
        let empty = HashMap::new();

        let mut off = args_with(true);
        off.leases = false;
        off.leases_file = Some("/tmp/does-not-matter".into());
        let r = route("GET", "/api/leases", &empty, &empty, &state, &off);
        assert_eq!(r.status, 404, "{}", body_of(&r));
        assert!(body_of(&r).contains("--no-leases"), "{}", body_of(&r));

        let no_file = args_with(true);
        assert!(no_file.leases_file.is_none());
        let r = route("GET", "/api/leases", &empty, &empty, &state, &no_file);
        assert_eq!(r.status, 404, "{}", body_of(&r));
        assert!(body_of(&r).contains("no --leases-file"), "{}", body_of(&r));

        let unreadable = {
            let mut a = args_with(true);
            a.leases_file = Some("/nonexistent/dnsmasq.leases".into());
            a
        };
        let r = route("GET", "/api/leases", &empty, &empty, &state, &unreadable);
        assert_eq!(
            r.status,
            503,
            "an unreadable file is an error, not a table: {}",
            body_of(&r)
        );
        assert!(
            body_of(&r).contains("dnsmasq.leases"),
            "the OS's own reason is the receipt: {}",
            body_of(&r)
        );
    }

    #[test]
    fn the_lease_table_renders_rows_and_ignores_dnsmasqs_header() {
        // The live file was measured with 49 lines of which one was dnsmasq's own
        // `duid` header; that header must be counted as skipped and not become a
        // row, and a lease inside a labelled block must come back `known` so the
        // page can draw a bar it can justify.
        let path = std::env::temp_dir().join("network-status-http-leases-test");
        std::fs::write(
            &path,
            concat!(
                "duid 00:01:00:01:32:6b:9c:78:00:25:90:d3:f0:ea\n",
                "1900000000 aa:bb:cc:dd:ee:ff 10.3.2.50 laptop *\n",
                "1900000000 * 10.3.2.0 * *\n",
            ),
        )
        .expect("temp lease file");

        let mut args = args_with(true);
        args.leases_file = Some(path.to_str().expect("utf-8 path").into());
        args.lease_ttl = 86_400;
        // A labelled block, so "this lease's length is the one the router hands
        // out" is a fact the response can state rather than a guess.
        let mut local_nets = Localness::new(&[]);
        local_nets.add_named(&["vlan226=10.3.2.0/24".to_string()]);
        args.local_nets = local_nets;
        let state = Arc::new(State::new(&[], None));

        let mut q = HashMap::new();
        q.insert("sort".to_string(), "name".to_string());
        let r = route("GET", "/api/leases", &q, &empty_headers(), &state, &args);
        let body = body_of(&r);
        assert_eq!(r.status, 200, "{body}");
        assert_eq!(r.content_type, "application/json");
        assert!(body.contains("\"skipped\":1"), "{body}");
        assert!(body.contains("\"total\":2"), "{body}");
        assert!(body.contains("\"name\":\"laptop\""), "{body}");
        assert!(body.contains("\"known\":true"), "{body}");
        // The `*` hostname is dnsmasq's "client sent none", not the name `*`.
        assert!(!body.contains("\"name\":\"*\""), "{body}");
        assert!(body.contains("\"generated\":true"), "{body}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_asset_name_cannot_escape_and_the_shell_is_not_cacheable() {
        // The response path returns `Reply` rather than a (status, content-type, String)
        // triple for one reason: a `String` cannot hold a wasm binary, and the asset this page
        // loads is one. What is testable without a bundle in this build is the two rules that
        // do not depend on which bundle was embedded.
        let args = args_with(true);
        let state = Arc::new(State::new(&[], None));
        let empty = HashMap::new();

        // An embedded asset has no directory to escape into, so `..` can only fail to
        // match — which is the SPA fallback, not a file outside the bundle.
        assert!(serve_asset("../index.html").is_none());
        let r = route("GET", "/assets/../../etc/passwd", &empty, &empty, &state, &args);
        assert_eq!(r.status, 200);
        assert_eq!(
            r.content_type,
            "text/html; charset=utf-8",
            "{}",
            body_of(&r)
        );

        // index.html is the file that names the bundle, so caching it pins a page to a bundle
        // it no longer refers to. The assets are cacheable and the shell is not.
        let shell = serve_asset("index.html").expect("build.rs always writes an index.html entry");
        assert_eq!(shell.content_type, "text/html; charset=utf-8");
        assert!(
            !shell
                .headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("cache-control")),
            "the shell must not be served with a Cache-Control"
        );
    }

    #[test]
    fn a_wake_cannot_be_triggered_by_a_get() {
        // The route is `("POST", …)`, and that is what keeps a link, an `<img
        // src>` and a browser's prefetch from pressing the button.
        //
        // What a GET to the path answers is the SPA shell, because that is this
        // table's rule for every unmatched GET — `/#leases`, a stray
        // `/favicon.ico`, and today a wrong `/api/*` name too: an SPA answers a
        // page route with its own index.html.  What is asserted here is that the
        // wake handler was never reached — no 403, no JSON, nothing sent — rather
        // than that the path 404s, which the catch-all has never done.
        let mut args = args_with(true);
        args.wake = vec![wake::Target {
            name: "services1".into(),
            mac: wake::Mac::parse("c8:d3:ff:a5:b2:25").unwrap(),
        }];
        args.wake_token = "s3cret".into();
        let state = Arc::new(State::new(&[], None));
        let empty = HashMap::new();
        let r = route("GET", "/api/wake/services1", &empty, &empty, &state, &args);
        let body = body_of(&r);
        assert_eq!(r.content_type, "text/html; charset=utf-8", "{body}");
        assert!(!body.contains("X-Status-Token"), "the wake handler must not answer a GET: {body}");
        assert!(!body.contains("\"ok\""), "{body}");
    }

    fn empty_headers() -> HashMap<String, String> {
        HashMap::new()
    }
}
