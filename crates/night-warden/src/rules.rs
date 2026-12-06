//! The rule table, as the box reads it.
//!
//! `common/night-warden-rows.nix` renders it and `common/check-night-warden-rows.nix`
//! refuses the shapes that would make a finding impossible, at evaluation time. What is
//! here is the same list read at runtime, plus the half an evaluation cannot do: it checks
//! that every `severity` and every `tier` is a name the table declared, and that every rule's
//! `action` resolves to a row in the action table. Both halves exist on purpose — a rule
//! whose action is a typo is a rule that cannot do anything, and the eval-time guard says
//! which side of the pair is wrong (rule 31's argument reversed).
//!
//! Two things the crate never does with this table:
//!
//!   * it does not re-derive a fact the network already answers. The rules that read a
//!     socket read the socket that already owns the fact — `crates/census` for the network
//!     tables, `crates/network-status` for the lease and wake blocks, `crates/status-dashboard`
//!     for units. The table names the *source*, and a finding quotes it;
//!   * it does not let the table grant authority. The action table is the only way an
//!     action can be taken, and a model's suggestion is an *id* looked up in it, never a
//!     command.

use common_json::{self as json, Json};
use common_ctime as ctime;
use std::collections::BTreeMap;

pub const ROWS_VERSION: u64 = 1;

/// One rule: a fact, the place the declaration lives, the socket that answers it, and the
/// action the flake allows for it.
#[derive(Debug, Clone)]
pub struct Rule {
    pub id: String,
    pub family: String,
    pub subject: String,
    /// The declaration this rule compares against — a `common/*.nix` table, or the name of
    /// the socket that owns the fact.
    pub source: String,
    /// The URL to dial. Empty for a rule the crate answers from its own state.
    pub url: String,
    /// The series or JSON key the value is read from, named in the table.
    pub metric: String,
    pub severity: String,
    /// `observe`, or an id in the action table.
    pub action: String,
    /// Whether the rule reports only when its answer moved (`change`) or every night
    /// (`every`). The `ok`/`fail` words are census's and mean the same thing here; `quiet`
    /// is the router's Servers tab word, kept because it is the state a nightly agent is
    /// actually about.
    pub gate: bool,
    /// How the value is compared with the expectation: `lt`, `gt`, `eq`, `ne`, `present`,
    /// `absent`. `present`/`absent` are the two that a *set* needs, because a fact like "every
    /// MAC in the live lease table is in the declared set" has no number to compare.
    pub cmp: String,
    /// The expectation, as the table spells it. A number where the comparison is numeric
    /// and a word where it is a verdict (`answered`, `ok`), because both are in the same
    /// table and a page has to print both.
    pub threshold: String,
    pub note: String,
}

/// One action. A tier is a *class of verb*, and the allowlist in the module is what decides
/// whether this crate may use it at all.
#[derive(Debug, Clone)]
pub struct Action {
    pub id: String,
    pub tier: String,
    pub target: String,
    pub url: String,
    /// The unit for a `restart`, the name for a `wake`. Empty otherwise.
    pub unit: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct Wake {
    pub name: String,
    pub mac: String,
    // A wake action reaches the box by POSTing the action table's URL (the router resolves the
    // MAC), so the destination subnet and the `dns-records.nix` line that declared the MAC are
    // parsed for provenance on the rendered table but read by no Rust arm yet.
    #[allow(dead_code)]
    pub dest: String,
    #[allow(dead_code)]
    pub declared_by: String,
}

#[derive(Debug, Clone, Default)]
pub struct Budget {
    pub max_llm_calls: u64,
    pub max_tokens: u64,
    pub prompt_version: String,
    pub cooldown_s: u64,
    pub daily_actions: u64,
    pub max_days: u64,
    pub max_actions_per_pass: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Llm {
    /// The order to try, as `common/llm-plans.nix` declares it.
    pub order: Vec<String>,
    pub bases: BTreeMap<String, String>,
    // The base URL a route answers on (`bases`) is dialled; the certificate authority root
    // (`roots`) rides along on the rendered table for provenance but is read by no TLS arm yet.
    #[allow(dead_code)]
    pub roots: BTreeMap<String, String>,
}

#[derive(Debug, Default)]
pub struct Rows {
    pub version: u64,
    pub hostname: String,
    pub zone: String,
    // `IPAddressAllow` on the rendered unit reads `networks` straight from the JSON the helper
    // emits; the binary parses the list for the plan's provenance but enforces no rule against
    // it in-process.
    #[allow(dead_code)]
    pub networks: Vec<String>,
    pub hosts: BTreeMap<String, String>,
    /// Every MAC the network declares (`common/dns-records.nix`), as mac → name. The live
    /// lease table can hold a MAC this table never declared, and that difference is a fact
    /// only the live table can answer — which is why it is read, not copied (rule 31).
    pub macs: BTreeMap<String, String>,
    /// Every model a plan or an endpoint names, as the flake declares it. What the hub actually
    /// serves is asked on the pass; this is what it was supposed to serve.
    pub declared_models: Vec<String>,
    pub severities: Vec<String>,
    pub tiers: Vec<String>,
    pub deny_units: Vec<String>,
    pub budget: Budget,
    pub llm: Llm,
    pub wake: Vec<Wake>,
    pub rules: Vec<Rule>,
    pub actions: Vec<Action>,
}

fn str_field(doc: &Json, key: &str) -> String {
    doc.get(key).and_then(|j| j.as_str()).unwrap_or_default().to_string()
}

fn str_list(doc: &Json, key: &str) -> Vec<String> {
    doc.get(key)
        .and_then(|j| j.as_array())
        .map(|a| a.iter().filter_map(|j| j.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default()
}

fn str_map(doc: &Json, key: &str) -> BTreeMap<String, String> {
    doc.get(key)
        .and_then(|j| j.as_object())
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
        .unwrap_or_default()
}

/// Read the rendered table. A file that is not the shape this crate wrote is an error, not
/// an empty rule list: an empty rule list is a pass that reports "nothing wrong".
pub fn load(path: &str) -> Result<Rows, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return Err(format!("cannot read {path}: {e}")),
    };
    let doc = json::parse(&text).map_err(|e| format!("{path}: {e}"))?;
    let version = doc.get("version").and_then(|j| j.as_u64()).unwrap_or(0);
    if version > ROWS_VERSION {
        return Err(format!("{path}: rows version {version} is newer than this binary's {ROWS_VERSION}"));
    }
    let mut rows = Rows {
        version,
        hostname: str_field(&doc, "hostname"),
        zone: str_field(&doc, "zone"),
        networks: str_list(&doc, "networks"),
        hosts: doc
            .get("hosts")
            .and_then(|j| j.as_object())
            .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
            .unwrap_or_default(),
        macs: str_map(&doc, "macs"),
        declared_models: str_list(&doc, "declaredModels"),
        severities: str_list(&doc, "severities"),
        tiers: str_list(&doc, "tiers"),
        deny_units: str_list(&doc, "denyUnits"),
        llm: Llm {
            order: str_list(&doc, "order"),
            bases: str_map(&doc, "bases"),
            roots: str_map(&doc, "roots"),
        },
        ..Rows::default()
    };
    let budget = match doc.get("budget") {
        Some(b) => Budget {
            max_llm_calls: b.get("maxLlmCalls").and_then(|j| j.as_u64()).unwrap_or(1),
            max_tokens: b.get("maxTokens").and_then(|j| j.as_u64()).unwrap_or(3000),
            prompt_version: b.get("promptVersion").and_then(|j| j.as_str()).unwrap_or("night-warden/1").to_string(),
            cooldown_s: b.get("cooldownS").and_then(|j| j.as_u64()).unwrap_or(86_400),
            daily_actions: b.get("dailyActions").and_then(|j| j.as_u64()).unwrap_or(3),
            max_days: b.get("maxDays").and_then(|j| j.as_u64()).unwrap_or(14),
            max_actions_per_pass: b.get("maxActionsPerPass").and_then(|j| j.as_u64()).unwrap_or(2),
        },
        None => Budget::default(),
    };
    rows.budget = budget;

    for r in doc.get("rules").and_then(|j| j.as_array()).unwrap_or(&[]) {
        rows.rules.push(Rule {
            id: str_field(r, "id"),
            family: str_field(r, "family"),
            subject: str_field(r, "subject"),
            source: str_field(r, "source"),
            url: str_field(r, "url"),
            metric: str_field(r, "metric"),
            severity: str_field(r, "severity"),
            action: str_field(r, "action"),
            gate: r.get("gate").and_then(|j| j.as_bool()).unwrap_or(false),
            cmp: str_field(r, "cmp"),
            threshold: str_field(r, "threshold"),
            note: str_field(r, "note"),
        });
    }
    for a in doc.get("actions").and_then(|j| j.as_array()).unwrap_or(&[]) {
        rows.actions.push(Action {
            id: str_field(a, "id"),
            tier: str_field(a, "tier"),
            target: str_field(a, "target"),
            url: str_field(a, "url"),
            unit: str_field(a, "unit"),
            reason: str_field(a, "reason"),
        });
    }
    for w in doc.get("wake").and_then(|j| j.as_array()).unwrap_or(&[]) {
        rows.wake.push(Wake {
            name: str_field(w, "name"),
            mac: str_field(w, "mac"),
            dest: str_field(w, "dest"),
            declared_by: str_field(w, "declaredBy"),
        });
    }
    if rows.rules.is_empty() {
        return Err(format!("{path}: no rules — a pass with no rules reports nothing, which is not the same as a network that is fine"));
    }
    for r in &rows.rules {
        if r.id.is_empty() {
            return Err(format!("{path}: a rule with no id"));
        }
        if !rows.severities.contains(&r.severity) {
            return Err(format!("{path}: rule {} has severity `{}` which the table did not declare", r.id, r.severity));
        }
        if r.action != "observe" && find_action(&rows, &r.action).is_none() {
            return Err(format!(
                "{path}: rule {} names action `{}`, which is not in the action table — a rule cannot grant itself a verb",
                r.id, r.action
            ));
        }
    }
    for a in &rows.actions {
        if !rows.tiers.contains(&a.tier) {
            return Err(format!("{path}: action {} has tier `{}`, not declared", a.id, a.tier));
        }
    }
    Ok(rows)
}

pub fn find_rule<'a>(rows: &'a Rows, id: &str) -> Option<&'a Rule> {
    rows.rules.iter().find(|r| r.id == id)
}

pub fn find_action<'a>(rows: &'a Rows, id: &str) -> Option<&'a Action> {
    rows.actions.iter().find(|a| a.id == id)
}

/// The plan, as JSON: what would be asked, of whom, against which declaration, and which
/// verbs the pass is allowed to use. Nothing is dialled, which is what makes this safe to
/// run on the router (`just warden-plan`).
pub fn plan_json(rows: &Rows, allowed: &[String]) -> String {
    let rules = json::array(rows.rules.iter().map(|r| {
        json::object(vec![
            ("id".into(), json::string(r.id.clone())),
            ("family".into(), json::string(r.family.clone())),
            ("subject".into(), json::string(r.subject.clone())),
            ("source".into(), json::string(r.source.clone())),
            ("url".into(), json::string(r.url.clone())),
            ("metric".into(), json::string(r.metric.clone())),
            ("severity".into(), json::string(r.severity.clone())),
            ("action".into(), json::string(r.action.clone())),
            ("gate".into(), json::boolean(r.gate)),
            ("cmp".into(), json::string(r.cmp.clone())),
            ("threshold".into(), json::string(r.threshold.clone())),
            ("note".into(), json::string(r.note.clone())),
        ])
    }));
    let actions = json::array(rows.actions.iter().map(|a| {
        json::object(vec![
            ("id".into(), json::string(a.id.clone())),
            ("tier".into(), json::string(a.tier.clone())),
            ("target".into(), json::string(a.target.clone())),
            ("url".into(), json::string(a.url.clone())),
            ("unit".into(), json::string(a.unit.clone())),
            ("reason".into(), json::string(a.reason.clone())),
            ("allowed".into(), json::boolean(allowed.contains(&a.tier))),
        ])
    }));
    json::emit(
        &json::object(vec![
            ("host".into(), json::string(rows.hostname.clone())),
            ("rowsVersion".into(), json::number_from_int(rows.version)),
            ("rules".into(), rules),
            ("actions".into(), actions),
            ("tiers".into(), json::string_array(rows.tiers.clone())),
            ("allowedTiers".into(), json::string_array(allowed.to_vec())),
            ("wakeTargets".into(), json::string_array(rows.wake.iter().map(|w| w.name.clone()).collect::<Vec<String>>())),
            ("budget".into(), json::object(vec![
                ("maxLlmCalls".into(), json::number_from_int(rows.budget.max_llm_calls)),
                ("maxTokens".into(), json::number_from_int(rows.budget.max_tokens)),
                ("promptVersion".into(), json::string(rows.budget.prompt_version.clone())),
                ("cooldownS".into(), json::number_from_int(rows.budget.cooldown_s)),
                ("dailyActions".into(), json::number_from_int(rows.budget.daily_actions)),
                ("maxDays".into(), json::number_from_int(rows.budget.max_days)),
            ])),
            ("generatedUnix".into(), json::number_from_int(ctime::now_unix())),
        ]),
        2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"{"version":1,"hostname":"services4","zone":"leighhack.org","networks":["10.3.1.0/24"],"hosts":{"services4":"10.3.1.23"},"severities":["info","note","warn","critical"],"tiers":["observe","wake"],"budget":{"maxLlmCalls":1,"maxTokens":2000,"promptVersion":"night-warden/1","cooldownS":86400,"dailyActions":3,"maxDays":14,"maxActionsPerPass":2},"order":["llm-hub"],"bases":{"llm-hub":"https://llm.int.leighhack.org/v1"},"roots":{"llm-hub":"https://llm.int.leighhack.org"},"wake":[{"name":"services1","mac":"c8:d3:ff:a5:be:7c","dest":"10.3.1.255","declaredBy":"common/dns-records.nix"}],"rules":[{"id":"power/services1","family":"power","subject":"services1","source":"common/dns-records.nix","url":"http://10.3.1.1:8091/api/servers","metric":"verdict","severity":"warn","action":"wake/services1","gate":true,"cmp":"ne","threshold":"answered","note":"a wake MAC declared"}],"actions":[{"id":"wake/services1","tier":"wake","target":"services1","url":"http://10.3.1.1:8091/api/wake/services1","unit":"","reason":"the reservation has a wake MAC"}]}"#;

    fn write_tmp(text: &str) -> String {
        // `std::process::id()` alone is the *same* value for every test in the binary, and cargo
        // runs them in parallel — so one test's `remove_file` deletes another's mid-read, which
        // surfaces as the parser's `unexpected end of input` on a zero-length file. A counter
        // (atomic, so it is safe across the parallel tests) makes each write its own path.
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = format!("/tmp/warden-rows-{}-{}.json", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn reads_the_shape_the_helper_renders() {
        let path = write_tmp(MINIMAL);
        let rows = load(&path).expect("the table the check refuses to render must be readable here");
        assert_eq!(rows.rules.len(), 1);
        assert_eq!(rows.budget.max_tokens, 2000);
        assert_eq!(rows.wake[0].mac, "c8:d3:ff:a5:be:7c");
        assert_eq!(rows.rules[0].threshold, "answered");
        assert_eq!(find_action(&rows, "wake/services1").unwrap().tier, "wake");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn an_action_that_is_not_a_row_is_an_error_not_a_permission() {
        let bad = MINIMAL.replace("\"action\":\"wake/services1\"", "\"action\":\"wake/nope\"");
        let path = write_tmp(&bad);
        let e = load(&path).unwrap_err();
        assert!(e.contains("not in the action table"), "{e}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_table_with_no_rules_is_not_a_clean_network() {
        let bad = MINIMAL.replace("\"rules\":[", "\"rules\":[],\"empty\":[");
        let path = write_tmp(&bad);
        let e = load(&path).unwrap_err();
        assert!(e.contains("no rules"), "{e}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_severity_the_table_never_declared_is_refused() {
        let bad = MINIMAL.replace("\"severity\":\"warn\"", "\"severity\":\"urgent\"");
        let path = write_tmp(&bad);
        let e = load(&path).unwrap_err();
        assert!(e.contains("did not declare"), "{e}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn the_plan_names_the_declaration_and_the_allowed_tiers() {
        let path = write_tmp(MINIMAL);
        let rows = load(&path).unwrap();
        let plan = plan_json(&rows, &["observe".to_string()]);
        assert!(plan.contains("\"action\": \"wake/services1\""));
        // `wake` is a verb the pass was not allowed here: the plan says so, so a `--dry-run`
        // reading of it is the same answer as a run that refuses.
        assert!(plan.contains("\"allowed\": false"));
        std::fs::remove_file(&path).ok();
    }
}
