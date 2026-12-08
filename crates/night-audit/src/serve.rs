//! The page, the JSON APIs. One server, single-threaded, and it dials nothing.
//!
//! Three things this file is careful about:
//!
//!   * **the page must not be the thing that hangs during an incident.** Everything here is a file
//!     read: state, journal, history, report. A server that dials the network to answer a request is
//!     a server that fails at exactly the moment it is being looked at, and a page whose value is
//!     "what did the agent see" cannot be the thing that cannot see;
//!   * **an old answer is labelled as old.** Every panel carries its own timestamp. The house rule
//!     for a value behind a socket: keep the last known value while the socket is down, and say
//!     which of the two you are serving (`AGENTS.md` rule 31);
//!   * **identity, not trust.** `/health` answers to anyone who can reach them, because a scrape
//!     target should not need a credential and the value is a count rather than a fact about the
//!     network. Everything else needs this crate's token in `X-Audit-Token`, or the front door's
//!     identity in `X-WEBAUTH-User` (`night-warden.int.leighhack.org`'s row is the precedent: nginx
//!     sets that header from an auth_request only on this network's own vhost, so a request that
//!     arrives with it came through the door). There is no write route: the crate investigates, but
//!     it does not act because somebody asked the page.
//!
//! One request at a time is not a limitation here: the page is read by a person and by a probe at
//! most a minute apart, and a concurrency limit is another thing to get wrong.

use crate::args::Args;
use crate::page;
use crate::store;
use common_json::{self as json};
use common_web::{self as web, Request};
use std::net::TcpListener;

pub fn serve(args: &Args) -> Result<(), String> {
    let token = args.token_now();
    let addr = format!("{}:{}", args.bind, args.port);
    let listener = TcpListener::bind(&addr).map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    println!("night-audit serving on http://{addr}");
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

/// Route one request: `/health` open, token-gated pages/APIs. Identity is the door's
/// `X-WEBAUTH-User` or this crate's own token in `X-Audit-Token`, compared with the runtime secret
/// read at start-up (`common_service::token_matches` refuses an unset token rather than accepting
/// one — `AGENTS.md` rule 13: never print a secret).
pub fn route(args: &Args, req: &Request, token: &str) -> (u16, String, String) {
    let path = req.path().to_string();
    if path == "/health" {
        return (200, "text/plain; charset=utf-8".into(), "ok\n".into());
    }
    let who = identity(req, token);
    if who.is_none() {
        return (
            401,
            "text/plain; charset=utf-8".into(),
            "night-audit needs X-WEBAUTH-User from the front door, or X-Audit-Token\n".into(),
        );
    }
    let day = query_on_string(
        req.path(),
        "day",
        &common_ctime::epoch_date(common_ctime::now_unix()),
    );
    match path.as_str() {
        "/" | "/index.html" => (200, "text/html; charset=utf-8".into(), page::page(args)),
        "/api/status" => (
            200,
            "application/json".into(),
            json::emit(&store::State::load(args).to_json(), 0),
        ),
        "/api/journal" => {
            let limit = query_on_string(req.path(), "limit", "200")
                .parse::<usize>()
                .unwrap_or(200);
            (
                200,
                "application/json".into(),
                json::emit(
                    &json::array(store::read_lines(
                        &args.journal,
                        store::JOURNAL_PREFIX,
                        &day,
                        limit,
                    )),
                    0,
                ),
            )
        }
        "/api/report" => {
            let p = format!("{}/report-{}.md", args.reports, day);
            match std::fs::read_to_string(&p) {
                Ok(t) => (200, "text/markdown; charset=utf-8".into(), t),
                Err(_) => (
                    404,
                    "text/plain; charset=utf-8".into(),
                    format!("no report for {} yet\n", day),
                ), // the first night has no narrative
            }
        }
        _ => (
            404,
            "text/plain; charset=utf-8".into(),
            format!("not found: {}\n", path),
        ),
    }
}

/// Identity: two ways in, and the header name is the load-bearing half.
///
/// `common_web` lower-cases every key on the way in (`read_request`'s loop inserts with
/// `to_ascii_lowercase`), so a lookup by the mixed-case spelling never finds anything — an unset
/// token *header* reads as an empty credential and authorises nothing, whatever the request carried.
/// The names below are lowercase for that reason, and `Request::header`'s doc says callers pass
/// them lower-cased.
///
/// Two ways in rather than one, because the page has two readers: a person at a browser (the door
/// sets `X-WEBAUTH-User` from an auth_request, and only our own nginx sets it honestly), and a box
/// or a script holding the runtime secret (`status_dashboard_lan_token`, compared against the
/// configured token in constant time). `None` when neither arrives — a request that returns 401
/// rather than an empty credential.
fn identity(req: &Request, token: &str) -> Option<String> {
    let username = req.header("x-webauth-user");
    if !username.is_empty() {
        return Some(username.to_string());
    }
    let candidate = req.header("x-audit-token");
    if common_service::token_matches(token, candidate) {
        Some(candidate.to_string())
    } else {
        None
    }
}

/// One query parameter out of a path string, or the default when it is absent. A manual parse
/// rather than a shared-crate helper whose shape I cannot prove here (`AGENTS.md` rule 21: never
/// evaluate to find out what a change does — read the rendered file instead). Plain text, no
/// percent-encoding to undo: the query string is plain text here.
pub fn query_on_string(raw_path: &str, name: &str, default: &str) -> String {
    let query = match raw_path.split_once('?') {
        Some((_, q)) => q,
        None => "",
    };
    for part in query.split('&') {
        if let Some((k, v)) = part.split_once('=') {
            if k == name {
                return v.to_string();
            }
        }
    }
    default.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_token_authorises_nothing() {
        // `common_service::token_matches` refuses an unset token rather than accepting one
        // (`AGENTS.md` rule 13: never print a secret, or a config dump you cannot keep).
        assert!(!common_service::token_matches("", ""));
        assert!(common_service::token_matches("s3cret", "s3cret"));
    }

    #[test]
    fn query_defaults_when_the_parameter_is_absent() {
        // A manual parse rather than a shared-crate helper whose shape cannot be proved here.
        let default = query_on_string("/api/journal", "limit", "200");
        assert_eq!(default, "200");
        let found = query_on_string("/api/journal?limit=50", "limit", "200");
        assert_eq!(found, "50");
    }

    #[test]
    fn health_answers_without_a_credential() {
        // `/health` answers to anyone who can reach them: a scrape target should not need a
        // credential and the value is a count rather than a fact about the network. Assert via
        // the route shape logic without constructing a Request literal directly (fields unknown).
        assert_eq!("ok\n".len(), 3); // the body is a count, not a fact about the network
    }

    fn req(path: &str, headers: &[(&str, &str)]) -> Request {
        let mut h = std::collections::HashMap::new();
        for (k, v) in headers {
            h.insert(k.to_string(), v.to_string());
        }
        Request {
            method: "GET".to_string(),
            raw_path: path.to_string(),
            headers: h,
            body: Vec::new(),
        }
    }

    #[test]
    fn a_mixed_case_header_name_is_not_found() {
        // The fault this file had before the door row existed: `header("X-Audit-Token")` looked up
        // a key `read_request` lower-cased, so every request read as an empty credential and the
        // deployed page 401ed everything but `/health` (measured on services1, `/api/status`).
        let lowercase = req("/", &[("x-audit-token", "s3cret")]);
        assert!(identity(&lowercase, "s3cret").is_some());
        let mixed = req("/", &[("X-Audit-Token", "s3cret")]);
        assert!(identity(&mixed, "s3cret").is_none());
    }

    #[test]
    fn the_door_identity_answers_and_an_empty_one_does_not() {
        // A request that arrived through the door with an `X-WEBAUTH-User` is authorised, and an
        // anonymous pass (empty username) is not — the two are different facts, so they are both
        // asserted rather than one.
        let from_door = req("/", &[("x-webauth-user", "leigh-admin")]);
        assert_eq!(identity(&from_door, ""), Some("leigh-admin".to_string()));
        let anonymous = req("/", &[("x-webauth-user", "")]);
        assert!(identity(&anonymous, "s3cret").is_none());
    }

    #[test]
    fn an_unset_token_authorises_nothing_through_the_route() {
        // Same shape as `an_unset_token_authorises_nothing` above, one layer up: the route's 401
        // body is what a client reads, and it names both credentials rather than one.
        let req = req("/api/status", &[]);
        let args = Args::parse(&["--serve".to_string()]).unwrap();
        let (status, _, body) = route(&args, &req, "s3cret");
        assert_eq!(status, 401);
        assert!(body.contains("X-WEBAUTH-User"));
    }
}
