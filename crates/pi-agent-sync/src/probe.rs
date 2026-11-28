//! Asking an endpoint what it is running — through the shared reader.
//!
//! The reading itself is `common-rs/llm`: the two dialects (`data[]` and the Ollama
//! `models[]` list), `/props`, the provenance field every number rides with, and the rule
//! that a 200 with an empty model list is a real HTTP success and a useless answer. It
//! lives there because `crates/llm-hub` asks the same question of the same engines, and
//! two copies of a dialect parser is how the fleet ended up with four hand-written model
//! lists that had all drifted (AGENTS.md rule 2, `docs/pi-agent-models.md`).
//!
//! What is left here is pi's two contributions, and they are both small on purpose:
//!
//! * **the URL pair for one declared endpoint** — `baseUrl` is the model-list prefix and
//!   `probeRoot` is where `/props` lives, which `common/pi-endpoints.nix` states
//!   separately because a proxy in front of one route and not the other is a real case.
//! * **the shape of the answer `main.rs` consumes**: a `Report` that always exists, even
//!   for a socket that refused — because the caller's job is to decide what a failure
//!   means, and it cannot decide that about an absence.
//!
//! The policy that makes pi *pi* — keep the previous model list when an ask is unusable,
//! never let an empty answer erase a good one, merge rather than overwrite pi's file — is
//! in `src/main.rs` (which reads the last run's status file and says how many endpoints
//! were unusable) and `src/render.rs` (which merges into what is already on disk), not
//! here and not in the shared crate: it is about pi's file, and the hub has a different
//! answer to the same fault — it keeps the list too, and labels its age.
//!
//! Nothing here is a secret and nothing is logged beyond URLs, status codes and model ids:
//! the request path is a GET with no body, so a transcript of this program's output cannot
//! leak a key (`common/llm-endpoints.nix`'s header owns who does authenticate, and why it
//! is the front door rather than this program).

pub use common_llm::Model;
pub use common_llm::Report;

use crate::config::Endpoint;
use common_llm::model_list_url;
use common_llm::probe as probe_shared;
use common_llm::props_url;

/// Probe one endpoint. Never fails, and never returns "no answer": a box with one dead
/// engine still has the others to write, and a caller that has to handle `None` is a
/// caller that will eventually handle it by writing nothing.
pub fn probe(ep: &Endpoint, curl: &str, timeout_s: u64) -> Report {
    probe_shared(
        &ep.id,
        &model_list_url(&ep.base_url),
        &props_url(&ep.probe_root),
        curl,
        timeout_s,
    )
}

#[cfg(test)]
mod tests {
    use crate::config::Endpoint;
    use crate::config::load;

    /// One endpoint, through the reader of the real file format rather than a struct
    /// literal: which URLs get asked is decided by what a declaration says *and* by
    /// `config.rs`'s defaults, and a test that hand-built an `Endpoint` would not see a
    /// default change under it.
    fn ep(name: &str, row: &str) -> Endpoint {
        let json = format!(r#"{{"endpoints":[{{{row}}}]}}"#);
        let dir = std::env::temp_dir().join(format!("pi-agent-sync-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{name}.json"));
        std::fs::write(&p, json).unwrap();
        let mut cfg = load(&p).unwrap_or_else(|e| panic!("{name}: {}", e.join("; ")));
        cfg.endpoints.remove(0)
    }

    #[test]
    fn a_declared_probe_root_is_asked_instead_of_the_derived_one() {
        // The reason `probeRoot` exists as a field at all: a proxy in front of the model
        // list that does not front the props route is a real deployment
        // (`common/pi-endpoints.nix` names it for exactly that reason), and a probe that
        // derived the second URL from the first would report a source line for a request
        // that never ran. Nothing listens on either port, so the two URLs the `Report`
        // carries back are the whole observable — and they are carried back precisely so a
        // status line can name them without a second table.
        let e = ep(
            "split",
            r#""id":"split","name":"split","baseUrl":"http://127.0.0.1:1/v1","probeRoot":"http://127.0.0.1:2""#,
        );
        let r = super::probe(&e, "curl", 1);
        assert_eq!(r.endpoint_id, "split");
        assert_eq!(r.models_url, "http://127.0.0.1:1/v1/models");
        assert_eq!(r.props_url, "http://127.0.0.1:2/props");
    }

    #[test]
    fn a_row_that_declares_no_probe_root_asks_the_origin_of_its_own_url() {
        // The default, asserted on the way through the config reader: `/props` is a
        // sibling of the `/v1` prefix, never nested under it — which is what the live
        // engines do (`/v1/props` answers 404 on both dialects, measured 2026-11-28).
        let e = ep("defaulted", r#""id":"defaulted","name":"defaulted","baseUrl":"http://127.0.0.1:1/v1""#);
        let r = super::probe(&e, "curl", 1);
        assert_eq!(r.props_url, "http://127.0.0.1:1/props");
    }

    #[test]
    fn a_dead_endpoint_is_a_report_and_not_an_absence() {
        // `main.rs` decides what a failure means — keep the previous list, say which —
        // precisely because this function always answers. If it could return nothing,
        // "engine down" and "engine has no models" would arrive at the same place, and
        // that pair is the one distinction `docs/pi-agent-models.md` says the fleet got
        // wrong once already.
        let e = ep("dead", r#""id":"dead","name":"dead","baseUrl":"http://127.0.0.1:1/v1""#);
        let r = super::probe(&e, "curl", 1);
        assert!(r.models.is_empty());
        assert!(!r.usable());
        assert!(r.error.is_some(), "a dead socket must say so: {:?}", r.error);
        assert_eq!(r.models_http, "000", "curl could not connect at all");
    }
}
