//! The tiers, and the only place an action happens.
//!
//! Five tiers, and each is a class of verb rather than a verb:
//!
//!   * `observe` — say it. Every rule's default, and the tier a rule with no action row has;
//!   * `nudge` — look again, once, at the same fact. The cheapest possible "is it still
//!     wrong", and the one that turns a transient into a finding worth acting on or a non-event;
//!   * `wake` — a Wake-on-LAN frame, for a machine the flake already said may be woken: a
//!     `dns-records` row with a `wake` MAC and a `wol <name>` in the router's `wakeHosts`. A
//!     machine with neither is not a machine this crate may switch on;
//!   * `restart` — one systemd unit, through the status dashboard's existing endpoint, for a
//!     unit named in the rule table. The deny list is checked here as well as on the
//!     dashboard, because the dashboard is a *gate* and this is the *decision*, and a decision
//!     that trusts a gate it did not implement is a decision that changes when somebody
//!     changes the gate;
//!   * `escalate` — write it down loudly. No verb: a finding the agent cannot fix becomes a
//!     journal line, a report section and a page row, and that is the whole tier.
//!
//! Four things decide whether an action happens, in this order, and each one is recorded as
//! the reason it did not:
//!
//!   1. the tier is in the allowlist the module rendered (`--allow-tiers` may only narrow it);
//!   2. the action id resolves to a row in the action table — an id a model invented is not a
//!      permission, and a model that invents one is reported as a proposal, not obeyed;
//!   3. the unit or target is not on the deny list;
//!   4. the per-pass and per-day caps, and the dry-run flag.
//!
//! Then, and this is the half that makes an agent different from a script: **the action is
//! verified**. A restart that "succeeded" and left the unit failed is not a fix, and the
//! outcome line says which of the two it was. An action recorded as done because the POST
//! returned 200 is a claim about a request, not about a network.

use crate::ask::{ask, Ctx, Reader};
use crate::rules::{Action, Rows};
use crate::rules::Rule;
use crate::store::{ActionRecord, Finding};
use crate::util;

pub const TIERS: &[&str] = &["observe", "nudge", "wake", "restart", "escalate"];

/// The POST half, as a trait, so a test can be sure it is not dialling the network. The
/// header of `crates/common-rs/http` is the reason this is a trait at all: a test that needs
/// a listener is a test that can pass while the thing it is checking is broken.
pub trait Poster {
    fn post(&self, url: &str, token: &str) -> Result<String, String>;
}

pub struct HttpPoster;

impl HttpPoster {
    pub fn new() -> HttpPoster {
        HttpPoster
    }
}

impl Poster for HttpPoster {
    fn post(&self, url: &str, token: &str) -> Result<String, String> {
        // Both names, because the two endpoints that take a write ask for them differently:
        // the status dashboard compares `X-Status-Token`, and the network-status page accepts
        // `X-WEBAUTH-USER` as the identity a front door would have injected. Sending one and
        // hoping is how a write verb silently becomes a 401 in a journal nobody reads. The
        // token is passed, never printed.
        let headers = [("X-Status-Token", token), ("X-WEBAUTH-USER", "night-warden")];
        let r = common_http::post_json(url, "", &headers)?;
        if r.ok() {
            Ok(r.body)
        } else {
            Err(r.describe())
        }
    }
}

#[derive(Clone, Debug)]
pub struct Gate<'a> {
    pub tiers: Vec<String>,
    pub dry_run: bool,
    pub token: &'a str,
    pub journal_today: u64,
    pub pass_actions: u64,
}

/// Would this action be allowed? A `String` rather than a `bool`, because the reason a thing
/// was not allowed is the finding. A pass that silently does nothing looks identical on the
/// page to a pass that was refused, and the whole point of the page is that they are not the
/// same thing.
pub fn why_not(rows: &Rows, action: &Action, gate: &Gate) -> String {
    if action.tier == "observe" {
        return String::new();
    }
    if !gate.tiers.contains(&action.tier) {
        // Name the vocabulary the table knows, so a refusal that says `wake` is not allowed
        // also says what *is* a tier here — `TIERS` is the one list, not a second copy in prose.
        return format!("tier `{}` is not in the allowlist for this run (the tiers are: {})", action.tier, TIERS.join(", "));
    }
    if action.tier == "restart" && rows.deny_units.contains(&action.unit) {
        return format!("unit {} is on the deny list", action.unit);
    }
    if gate.token.is_empty() {
        return "no token: the runtime secret is not readable by this process".to_string();
    }
    if gate.pass_actions >= rows.budget.max_actions_per_pass {
        return format!("per-pass cap of {} reached", rows.budget.max_actions_per_pass);
    }
    if gate.journal_today >= rows.budget.daily_actions {
        return format!("per-day cap of {} reached", rows.budget.daily_actions);
    }
    String::new()
}

pub fn run(ctx: &Ctx, reader: &mut Reader, rule: &Rule, finding: &Finding, gate: &Gate, poster: &dyn Poster) -> ActionRecord {
    let base = ActionRecord {
        id: finding.action.clone(),
        tier: "observe".to_string(),
        target: finding.subject.clone(),
        rule: finding.rule.clone(),
        asked_by: "rule".to_string(),
        outcome: String::new(),
        reason: String::new(),
        before: String::new(),
        after: String::new(),
        unix: ctx.now,
    };
    let action = match crate::rules::find_action(ctx.rows, &finding.action) {
        Some(a) => a,
        None => return ActionRecord { outcome: "no action row".to_string(), reason: "a rule cannot grant itself a verb".to_string(), ..base },
    };
    let base = ActionRecord { tier: action.tier.clone(), target: action.target.clone(), reason: action.reason.clone(), ..base };
    if gate.dry_run {
        return ActionRecord { outcome: "dry-run".to_string(), ..base };
    }
    let reason = why_not(ctx.rows, action, gate);
    if !reason.is_empty() {
        return ActionRecord { outcome: "refused".to_string(), reason, ..base };
    }
    if action.tier == "nudge" {
        // The second look is a *second look*, not the answer we already wrote down.
        reader.refresh(&rule.url);
        let again = ask(ctx, reader, rule);
        return ActionRecord {
            outcome: if again.state == "ok" { "resolved on the second look".to_string() } else { "still wrong".to_string() },
            before: util::one_line(&finding.detail, 200),
            after: util::one_line(&again.detail, 200),
            ..base
        };
    }
    let sent = poster.post(&action.url, gate.token);
    let outcome = match &sent {
        Ok(_body) => {
            // A read that is not the cached one: the answer in the cache is the answer from
            // before the action, and verifying against it would always say "nothing changed".
            reader.refresh(&rule.url);
            let verified = ask(ctx, reader, rule);
            if verified.state == "ok" {
                "sent, and the fact is now right".to_string()
            } else {
                format!("sent, but the fact is still {} — the request worked and the network did not", verified.state)
            }
        }
        Err(e) => format!("failed: {e}"),
    };
    ActionRecord { outcome, ..base }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::Resolver;

    struct FakePoster {
        reply: String,
    }

    impl Poster for FakePoster {
        fn post(&self, _url: &str, token: &str) -> Result<String, String> {
            if token.is_empty() {
                return Err("no token".to_string());
            }
            Ok(self.reply.clone())
        }
    }

    struct FakeResolver;
    impl Resolver for FakeResolver {
        fn resolve(&self, _name: &str) -> Vec<String> {
            Vec::new()
        }
    }

    // `Default::default()` then assigning the few fields this fixture cares about (including
    // nested `budget.*`) reads clearer than a literal repeating every `Rows` field.
    #[allow(clippy::field_reassign_with_default)]
    fn rows() -> Rows {
        let mut r = Rows::default();
        r.tiers = TIERS.iter().map(|t| t.to_string()).collect();
        r.deny_units = vec!["sops-restore-state.service".to_string()];
        r.budget.max_actions_per_pass = 2;
        r.budget.daily_actions = 3;
        r.actions.push(Action { id: "wake/services1".into(), tier: "wake".into(), target: "services1".into(), url: "http://10.3.1.1:8091/api/wake/services1".into(), unit: String::new(), reason: "declared wake MAC".into() });
        r.actions.push(Action { id: "restart/netd".into(), tier: "restart".into(), target: "gw".into(), url: "http://10.3.1.1:8088/api/restart/netd.service".into(), unit: "netd.service".into(), reason: "the guard unit".into() });
        r.actions.push(Action { id: "restart/sops".into(), tier: "restart".into(), target: "gw".into(), url: "http://10.3.1.1:8088/api/restart/sops-restore-state.service".into(), unit: "sops-restore-state.service".into(), reason: "would destroy state".into() });
        r.actions.push(Action { id: "nudge/root-disk".into(), tier: "nudge".into(), target: "services4".into(), url: "".into(), unit: String::new(), reason: "look again before saying it".into() });
        r
    }

    fn finding(action: &str) -> Finding {
        Finding {
            rule: "power/services1".into(),
            family: "power".into(),
            subject: "services1".into(),
            state: "quiet".into(),
            severity: "warn".into(),
            model_severity: None,
            gate: true,
            value: Some(0.0),
            baseline: Some(1.0),
            drift: false,
            changed: true,
            detail: "no answer".into(),
            source: "test".into(),
            action: action.to_string(),
            unix: 1_796_472_000,
        }
    }

    fn rule() -> Rule {
        Rule { id: "power/services1".into(), family: "power".into(), subject: "services1".into(), source: "test".into(), url: "http://x/api/servers".into(), metric: "verdict".into(), severity: "warn".into(), action: "wake/services1".into(), gate: true, cmp: "eq".into(), threshold: "answered".into(), note: String::new() }
    }

    fn gate<'a>(tiers: &[String], token: &'a str, dry: bool, today: u64, pass: u64) -> Gate<'a> {
        Gate { tiers: tiers.to_vec(), dry_run: dry, token, journal_today: today, pass_actions: pass }
    }

    fn run_one(action: &str, gate: &Gate, poster: &dyn Poster) -> ActionRecord {
        let args = crate::args::Args::parse(&["--plan".to_string()]).unwrap();
        let r = rows();
        let prev = crate::store::State::default();
        let resolver = FakeResolver;
        let ctx = Ctx { args: &args, rows: &r, prev: &prev, now: 1_796_472_000, llm_calls: 0, resolver: &resolver };
        let mut reader = Reader::new(&args);
        run(&ctx, &mut reader, &rule(), &finding(action), gate, poster)
    }

    #[test]
    fn a_tier_not_in_the_allowlist_is_refused_before_anything_is_dialled() {
        let poster = FakePoster { reply: "ok".into() };
        let g = gate(&["observe".to_string()], "tok", false, 0, 0);
        let out = run_one("wake/services1", &g, &poster);
        assert_eq!(out.outcome, "refused");
        assert!(out.reason.contains("allowlist"), "{out:?}");
    }

    #[test]
    fn the_deny_list_is_checked_here_and_not_only_on_the_dashboard() {
        let poster = FakePoster { reply: "ok".into() };
        let g = gate(&["restart".to_string()], "tok", false, 0, 0);
        let out = run_one("restart/sops", &g, &poster);
        assert_eq!(out.outcome, "refused");
        assert!(out.reason.contains("deny list"), "{out:?}");
    }

    #[test]
    fn an_action_id_a_model_invented_is_not_a_permission() {
        let poster = FakePoster { reply: "ok".into() };
        let g = gate(&["wake".to_string()], "tok", false, 0, 0);
        let out = run_one("reboot/services1", &g, &poster);
        assert_eq!(out.outcome, "no action row");
    }

    #[test]
    fn a_run_with_no_token_refuses_rather_than_sending_an_empty_credential() {
        let poster = FakePoster { reply: "ok".into() };
        let g = gate(&["wake".to_string()], "", false, 0, 0);
        let out = run_one("wake/services1", &g, &poster);
        assert_eq!(out.outcome, "refused");
        assert!(out.reason.contains("no token"), "{out:?}");
    }

    #[test]
    fn the_daily_cap_is_counted_against_the_journal_not_against_this_pass() {
        let poster = FakePoster { reply: "ok".into() };
        let g = gate(&["wake".to_string()], "tok", false, 3, 0);
        let out = run_one("wake/services1", &g, &poster);
        assert_eq!(out.outcome, "refused");
        assert!(out.reason.contains("per-day cap"), "{out:?}");
    }

    #[test]
    fn a_dry_run_records_the_action_it_would_have_taken() {
        let poster = FakePoster { reply: "ok".into() };
        let g = gate(&["wake".to_string()], "tok", true, 0, 0);
        let out = run_one("wake/services1", &g, &poster);
        assert_eq!(out.outcome, "dry-run");
        assert_eq!(out.asked_by, "rule", "the rule table asked for it, not a model");
        assert_eq!(out.tier, "wake");
    }

    #[test]
    fn a_nudge_that_finds_the_fact_is_right_is_not_a_reported_failure() {
        let poster = FakePoster { reply: "ok".into() };
        let _g = gate(&["nudge".to_string()], "tok", false, 0, 0);
        let args = crate::args::Args::parse(&["--plan".to_string()]).unwrap();
        let r = rows();
        let prev = crate::store::State::default();
        let resolver = FakeResolver;
        let ctx = Ctx { args: &args, rows: &r, prev: &prev, now: 1_796_472_000, llm_calls: 0, resolver: &resolver };
        let mut reader = Reader::new(&args);
        // The second look is the whole tier, so the test has to be able to say what the
        // second look says — without dialling anything: the first answer is quiet, the second
        // answers.
        reader.put("http://x/api/servers", r#"{"servers":{"services1":{"verdict":"quiet","name":"services1","wake":true}}}"#);
        reader.put_after("http://x/api/servers", r#"{"servers":{"services1":{"verdict":"answered","name":"services1","wake":true}}}"#);
        let out = run(&ctx, &mut reader, &rule(), &finding("nudge/root-disk"), &gate(&["nudge".to_string()], "tok", false, 0, 0), &poster);
        assert_eq!(out.outcome, "resolved on the second look", "{out:?}");
    }

    #[test]
    fn an_action_that_only_posts_is_not_yet_a_fix() {
        let poster = FakePoster { reply: "ok".into() };
        let g = gate(&["wake".to_string()], "tok", false, 0, 0);
        let args = crate::args::Args::parse(&["--plan".to_string()]).unwrap();
        let r = rows();
        let prev = crate::store::State::default();
        let resolver = FakeResolver;
        let ctx = Ctx { args: &args, rows: &r, prev: &prev, now: 1_796_472_000, llm_calls: 0, resolver: &resolver };
        let mut reader = Reader::new(&args);
        // The answer after the frame is the same as the answer before it: the frame went out,
        // the box did not answer, and the outcome has to say which of those it recorded.
        reader.put("http://x/api/servers", r#"{"servers":{"services1":{"verdict":"quiet","name":"services1","wake":true}}}"#);
        reader.put_after("http://x/api/servers", r#"{"servers":{"services1":{"verdict":"quiet","name":"services1","wake":true}}}"#);
        let out = run(&ctx, &mut reader, &rule(), &finding("wake/services1"), &g, &poster);
        assert!(out.outcome.contains("the fact is still quiet"), "{out:?}");
        assert!(out.outcome.contains("the request worked and the network did not"));
    }
}
