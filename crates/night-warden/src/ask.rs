//! Ask one rule, and keep the provenance of the answer.
//!
//! Every arm here is the same shape: read the fact from the place it lives (a socket, or a
//! file the flake rendered), compare it with the expectation the table declared, and say
//! which of the two the answer came from. The two states that are not `ok` or `fail` are the
//! ones that matter most at 3 a.m.:
//!
//!   * `quiet` — nobody answered. A rule that turned a connection failure into a `0` would
//!     report "disk is fine" on a box that is down, which is the exact mistake
//!     `crates/census/src/check.rs` exists to prevent;
//!   * `unknown` — a value we have from an earlier night, not from tonight. The page prints
//!     `stale` for it, and says so.
//!
//! Nothing in this file decides anything. It reports what it found; `judge` is the whole
//! decision, and `act.rs` is the only place an action happens.

use crate::args::Args;
use common_prom as prom;
use crate::rules::{Rows, Rule};
use crate::store::{Finding, State};
use crate::util;
use common_http as http;
use common_json::{self as json, Json};
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Source {
    // The full provenance of one read (the URL, HTTP status, fetch second, and whether it is
    // tonight's measurement or a remembered value) is parsed and carried, but the current
    // `ask_*` arms read only `body`/`error` and derive the state from the verdict word. The
    // remaining fields are the model the README's provenance contract describes; wiring
    // `current`/`unix` through onto `Finding` is an open item, so keep the schema rather than
    // delete the fields the parse populates.
    #[allow(dead_code)]
    pub url: String,
    #[allow(dead_code)]
    pub status: u16,
    pub body: String,
    pub error: String,
    #[allow(dead_code)]
    pub unix: u64,
    /// Whether this answer is tonight's measurement or something remembered. A page that
    /// prints the second as if it were the first is the page that said `ok` about a box that
    /// was not asked.
    #[allow(dead_code)]
    pub current: bool,
}

pub struct Reader<'a> {
    args: &'a Args,
    cache: BTreeMap<String, Source>,
    /// A canned answer for the *second* read of a URL. Only a test writes to it; the pass
    /// never does. It exists because verification (the second look, in `act.rs`) is the half
    /// of this crate that is worth testing, and a test that verifies by dialling the network
    /// is a test that passes when the network is the thing that is broken.
    after: BTreeMap<String, String>,
    pub fetched: u64,
}

impl<'a> Reader<'a> {
    pub fn new(args: &'a Args) -> Reader<'a> {
        Reader { args, cache: BTreeMap::new(), after: BTreeMap::new(), fetched: 0 }
    }

    /// One GET per URL per pass. Every endpoint in this crate is read-only, so a second read
    /// of the same fact is not a fresher fact — it is the same fact paid for twice, on a
    /// network the pass is trying not to disturb.
    pub fn fetch(&mut self, url: &str) -> Source {
        if let Some(hit) = self.cache.get(url) {
            return hit.clone();
        }
        let source = self.read(url);
        self.cache.insert(url.to_string(), source.clone());
        source
    }

    /// A read that is not cached, for the one family whose fact *is* the time it took.
    pub fn probe(&mut self, url: &str) -> (u64, Source) {
        let start = std::time::Instant::now();
        let source = self.fetch_uncached(url);
        (start.elapsed().as_millis() as u64, source)
    }

    fn fetch_uncached(&mut self, url: &str) -> Source {
        self.read(url)
    }

    /// One read. `common_http` is GET-only by construction and refuses `https` by design, so
    /// every rule URL is a LAN http URL; when the table names an `https` source — the hub, which
    /// is a front-door `*.int` name that injects the engine key — the read goes through
    /// `common_llm::fetch`, because that is where the flag set lives (`-w '\n%{http_code}'`, no
    /// `--fail`, so a 502 keeps the body that names the dead upstream). A second copy of those
    /// flags in this crate would be a second answer to "did the call fail or did the process
    /// fail", and the two are different facts.
    ///
    /// The third kind of fact is a fact in a file this box's own module renders (`file://`), and
    /// it is not a network call: a file that is not there is a statement about this box, not
    /// about the network, so it gets its own error rather than the word `quiet`. `/etc/ssh
    /// /ssh_known_hosts` is the case that forced this: the pin is a file, the truth behind it is
    /// not a socket, and rule 31 only applies to facts that live behind one.
    fn read(&mut self, url: &str) -> Source {
        self.fetched += 1;
        if is_tls(url) {
            let f = common_llm::fetch(&self.args.curl, url, self.args.http_timeout_s);
            return Source { url: url.to_string(), status: f.code.parse::<u16>().unwrap_or(0), body: f.body, error: f.error.unwrap_or_default(), unix: common_ctime::now_unix(), current: true };
        }
        if let Some(path) = url.strip_prefix("file://") {
            return match std::fs::read_to_string(path) {
                Ok(body) => Source { url: url.to_string(), status: 200, body, error: String::new(), unix: common_ctime::now_unix(), current: true },
                Err(e) => Source { url: url.to_string(), status: 0, body: String::new(), error: format!("{path}: {e}"), unix: common_ctime::now_unix(), current: true },
            };
        }
        match http::request("GET", url, None, &[], Duration::from_secs(self.args.http_timeout_s)) {
            Ok(r) => {
                // `status`/`error` are read from `r` *before* `body` moves out of it — `body: r.body`
                // partially moves `r`, so a later `r.ok()`/`r.describe()` borrow is E0382.
                let status = r.status;
                let error = if r.ok() { String::new() } else { r.describe() };
                Source {
                    url: url.to_string(),
                    status,
                    body: r.body,
                    error,
                    unix: common_ctime::now_unix(),
                    current: true,
                }
            }
            Err(e) => Source { url: url.to_string(), status: 0, body: String::new(), error: e, unix: common_ctime::now_unix(), current: true },
        }
    }

    /// A canned answer, for a test that must not dial the network. Only a test uses this: the
    /// pass builds a Reader from the flags.
    #[cfg(test)]
    pub fn put(&mut self, url: &str, body: &str) {
        self.fetched += 1;
        self.cache.insert(
            url.to_string(),
            Source { url: url.to_string(), status: 200, body: body.to_string(), error: String::new(), unix: 1_796_472_000, current: true },
        );
    }

    /// Read again, ignoring the cache. This is the verification half: the answer already in
    /// the cache is the answer from before the action, and verifying against it would always
    /// say "nothing changed", which is the most common way an agent reports a fix that did
    /// not happen.
    pub fn refresh(&mut self, url: &str) -> Source {
        self.cache.remove(url);
        let source = match self.after.get(url) {
            Some(body) => {
                self.fetched += 1;
                Source { url: url.to_string(), status: 200, body: body.clone(), error: String::new(), unix: common_ctime::now_unix(), current: true }
            }
            None => self.read(url),
        };
        // And it becomes the cache, so the rule read after it is read against the answer the
        // action produced rather than the one the action replaced.
        self.cache.insert(url.to_string(), source.clone());
        source
    }

    #[cfg(test)]
    pub fn put_after(&mut self, url: &str, body: &str) {
        self.after.insert(url.to_string(), body.to_string());
    }
}

/// The name a rule asks about, resolved. A trait so the DNS arm can be tested without
/// dialling the resolver: the judgement is the interesting half, and a test that needs the
/// network is a test that fails when the network is the thing being checked.
pub trait Resolver {
    fn resolve(&self, name: &str) -> Vec<String>;
}

pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn resolve(&self, name: &str) -> Vec<String> {
        match (name, 0u16).to_socket_addrs() {
            Ok(addrs) => addrs.map(|a| a.ip().to_string()).collect(),
            Err(_) => Vec::new(),
        }
    }
}

use std::net::ToSocketAddrs;

pub struct Ctx<'a> {
    // Every arm reaches the paths it needs through `Reader` (which owns `args`), so `Ctx.args`
    // is carried for symmetry with the other per-ask context but read nowhere yet.
    #[allow(dead_code)]
    pub args: &'a Args,
    pub rows: &'a Rows,
    pub prev: &'a State,
    pub now: u64,
    pub llm_calls: u64,
    pub resolver: &'a dyn Resolver,
}

/// What the pass asks for. `report` is the answer to "does this belong on the page and in
/// the narrative": a change-only rule that said the same thing as last night does not, and
/// that is the rule that keeps the nightly report readable as the fleet grows.
/// Which client a rule URL gets: TLS only when the table names a front-door `*.int` name, and
/// only through `common_llm`. This is the whole scheme decision, so it can be read and tested
/// without dialling.
pub fn is_tls(url: &str) -> bool {
    url.starts_with("https://")
}

pub fn ask(ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> Finding {
    let (state, value, detail) = match rule.family.as_str() {
        "self" => ask_self(ctx, rule),
        "clock" => ask_clock(ctx, reader, rule),
        "dns" => ask_dns(ctx, reader, rule),
        "leases" => ask_leases(ctx, reader, rule),
        "ssh" => ask_ssh(ctx, reader, rule),
        "units" => ask_units(ctx, reader, rule),
        "power" => ask_power(ctx, reader, rule),
        "prom" => ask_prom(ctx, reader, rule),
        "llm" => ask_llm(ctx, reader, rule),
        "wake" => ask_wake(ctx, reader, rule),
        other => ("unknown".to_string(), None, format!("no arm for family `{other}`")),
    };
    let ok = decide_ok(&rule.cmp, &rule.threshold, value, &detail);
    // A `None` here is a mis-declared `cmp`, not "nobody answered", so it reports `fail`
    // (README §states: fail is "the comparison could not be evaluated"). A family arm that
    // itself decided `fail`/`quiet`/`unknown` (`ask_wake` returning `fail` for a MAC the box
    // says is not armed) is authoritative and is not re-decided; only an arm that returned
    // `ok` — including a `verdict` of `answered`, which is a word the `eq`/`ne` comparison
    // judges — flows through `decide`, so `answered` against `eq: answered` normalizes to `ok`.
    let state = match ok {
        None => "fail".to_string(),
        _ if state == "fail" || state == "unknown" || state == "quiet" => state,
        Some(true) => "ok".to_string(),
        Some(false) => "fail".to_string(),
    };
    let prev = ctx.prev.findings.iter().find(|f| f.rule == rule.id);
    let changed = prev.map(|p| p.state != state).unwrap_or(true);
    Finding {
        rule: rule.id.clone(),
        family: rule.family.clone(),
        subject: rule.subject.clone(),
        state,
        severity: rule.severity.clone(),
        model_severity: None,
        gate: rule.gate,
        value,
        baseline: None,
        drift: false,
        changed,
        detail: util::one_line(&detail, 400),
        source: rule.source.clone(),
        action: rule.action.clone(),
        unix: ctx.now,
    }
}

/// `Some(ok)` for a comparison this crate can evaluate; `None` when the `cmp` word is one the
/// table never defined. The caller turns `None` into `fail` even over an `unknown`/`quiet`
/// short-circuit: the README lists `fail` as "the comparison could not be evaluated", and a
/// mis-declared `cmp` is a rule-table error the pass must not hide behind "no previous pass".
fn decide_ok(cmp: &str, threshold: &str, value: Option<f64>, text: &str) -> Option<bool> {
    let want = threshold.parse::<f64>().ok();
    Some(match cmp {
        "lt" => value.map(|v| v < want.unwrap_or(f64::INFINITY)).unwrap_or(false),
        "gt" => value.map(|v| v > want.unwrap_or(f64::NEG_INFINITY)).unwrap_or(false),
        "eq" => match (value, want) {
            (Some(v), Some(w)) => v == w,
            // A `verdict` arm returns `text` decorated with `— <source>` (`"answered — test"`),
            // so a raw `text == threshold` is always false even though the arm already set
            // `value = 0.0` for "matched the expected word". When the arm supplied a numeric
            // verdict against a word threshold, 0 *is* the equality; only fall back to a bare
            // text compare when the arm gave no value at all.
            (Some(v), None) => v == 0.0 || text == threshold || v.to_string() == threshold,
            (None, _) => text == threshold,
        },
        "ne" => match (value, want) {
            (Some(v), Some(w)) => v != w,
            (Some(v), None) => v != 0.0 && text != threshold && v.to_string() != threshold,
            (None, _) => text != threshold,
        },
        "present" => value.is_some(),
        "absent" => value.is_none(),
        // A comparison the table did not define is not a pass and not "unevaluable-because-no-answer":
        // it is a mis-declared rule, which is `fail` at the table level regardless of the fact.
        _ => return None,
    })
}

fn ask_self(ctx: &Ctx, rule: &Rule) -> (String, Option<f64>, String) {
    if ctx.prev.pass.asked_unix == 0 {
        return ("unknown".to_string(), None, "no previous pass to compare with".to_string());
    }
    match rule.metric.as_str() {
        "passAgeS" => (
            "ok".to_string(),
            Some((ctx.now - ctx.prev.pass.asked_unix) as f64),
            format!("last pass {} ({})", ctime_stamp(ctx.prev.pass.asked_unix), human_age(ctx.now - ctx.prev.pass.asked_unix)),
        ),
        "llmCalls" => (
            "ok".to_string(),
            Some(ctx.llm_calls as f64),
            format!("{} model call(s) this pass, budget {}", ctx.llm_calls, ctx.rows.budget.max_llm_calls),
        ),
        "actions" => (
            "ok".to_string(),
            Some(ctx.prev.pass.actions_taken as f64),
            format!("{} action(s) last pass, daily cap {}", ctx.prev.pass.actions_taken, ctx.rows.budget.daily_actions),
        ),
        other => ("unknown".to_string(), None, format!("no arm for self metric `{other}`")),
    }
}

fn ask_clock(_ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    let (first, src1) = reader.probe(&rule.url);
    if !src1.error.is_empty() {
        return ("quiet".to_string(), None, format!("first measurement: {}", src1.error));
    }
    let (second, src2) = reader.probe(&rule.url);
    if !src2.error.is_empty() {
        return ("quiet".to_string(), None, format!("second measurement: {}", src2.error));
    }
    (
        "ok".to_string(),
        Some(second as f64),
        format!("{first} ms then {second} ms from {}; the median of the nights that made this normal is what says whether {second} is what this box is", util::one_line(&rule.url, 120)),
    )
}

fn ask_dns(ctx: &Ctx, _reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    // The resolver is asked, not the table. `common/hosts.nix` is the declaration; the answer
    // is what the network says tonight, and the two disagreeing is the finding.
    let name = if rule.subject.contains('.') { rule.subject.clone() } else { format!("{}.{}", rule.subject, ctx.rows.zone) };
    let got = ctx.resolver.resolve(&name);
    let declared = ctx.rows.hosts.get(&rule.subject).cloned();
    match (got.is_empty(), &declared) {
        (true, Some(want)) => ("quiet".to_string(), Some(0.0), format!("{name} answers nothing; {want} is what {source} says it should", source = rule.source)),
        (true, None) => ("quiet".to_string(), Some(0.0), format!("{name} answers nothing and is not in the address table")),
        (false, Some(want)) if got.iter().any(|g| g == want) => ("ok".to_string(), Some(0.0), format!("{name} answers {want}")),
        (false, Some(want)) => ("fail".to_string(), Some(1.0), format!("{name} answers {} but {} declares {want} — the resolver and the table are two facts and only one of them is tonight's", got.join(","), rule.source)),
        (false, None) => ("fail".to_string(), Some(1.0), format!("{name} answers {got} but no table declares it: {got}", got = got.join(","))),
    }
}

fn ask_leases(ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    let src = reader.fetch(&rule.url);
    if !src.error.is_empty() {
        return ("quiet".to_string(), None, src.error.clone());
    }
    let doc = match json::parse(&src.body) {
        Ok(d) => d,
        Err(e) => return ("quiet".to_string(), None, format!("{rule}: {e}", rule = rule.id)),
    };
    let leases = doc.get("leases").and_then(|j| j.as_array()).map(<[Json]>::to_vec).unwrap_or_default();
    match rule.metric.as_str() {
        "unpinnedMac" => {
            let odd: Vec<String> = leases.iter().filter_map(|l| {
                let mac = l.get("mac").and_then(|j| j.as_str())?.to_string();
                (!ctx.rows.macs.contains_key(&mac)).then_some(format!("{} ({})", mac, l.get("name").and_then(|j| j.as_str()).unwrap_or("?")))
            }).collect();
            (if odd.is_empty() { "ok" } else { "fail" }.to_string(), Some(odd.len() as f64), if odd.is_empty() { format!("{} lease(s), every MAC in {}", leases.len(), rule.source) } else { format!("lease MAC not in {}: {}", rule.source, odd.join("; ")) })
        }
        "poolPct" => {
            let nets = doc.get("nets").and_then(|j| j.as_array()).map(<[Json]>::to_vec).unwrap_or_default();
            let top = nets.iter().filter_map(|n| n.get("pct").and_then(|j| j.as_f64())).fold(0.0f64, f64::max);
            ("ok".to_string(), Some(top), format!("the fullest pool is at {top:.1}% ({} lease(s) across {} net(s))", leases.len(), nets.len()))
        }
        "unknownLeases" => {
            let n = leases.iter().filter(|l| l.get("known").and_then(|j| j.as_bool()).unwrap_or(false)).count();
            ("ok".to_string(), Some(n as f64), format!("{} lease(s) hold a name the address table does not declare", n))
        }
        other => ("unknown".to_string(), None, format!("no arm for leases metric `{other}`")),
    }
}

fn ask_ssh(ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    // `common/ssh-known-hosts.nix` is rendered to the one file every ssh reads. A host the
    // table declares and the file does not pin is a host whose key will be accepted from
    // anywhere, which is the fact this rule is about.
    let src = reader.fetch(&rule.url);
    if !src.error.is_empty() {
        // A pin file that cannot be read is `unknown`, not `quiet`: nothing answered, and the
        // thing that failed is a file on this box rather than a socket on the network. `quiet`
        // is the word for a device that did not reply, and using it for a missing file would make
        // a broken unit read as a quiet network.
        let state = if rule.url.starts_with("file://") { "unknown" } else { "quiet" };
        return (state.to_string(), None, src.error.clone());
    }
    let missing: Vec<String> = ctx.rows.hosts.iter().filter(|(_, addr)| !src.body.lines().any(|l| l.split_whitespace().next() == Some(addr.as_str()) || l.split_whitespace().next() == Some(rule.subject.as_str()))).map(|(n, _)| n.clone()).collect();
    (if missing.is_empty() { "ok" } else { "fail" }.to_string(), Some(missing.len() as f64), format!("{} of {} declared hosts are not in {}; missing: {}", ctx.rows.hosts.len() - missing.len(), ctx.rows.hosts.len(), rule.source, if missing.is_empty() { "none".to_string() } else { missing.join(", ") }))
}

fn ask_units(_ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    let src = reader.fetch(&rule.url);
    if !src.error.is_empty() {
        return ("quiet".to_string(), None, src.error.clone());
    }
    let doc = match json::parse(&src.body) {
        Ok(d) => d,
        Err(e) => return ("quiet".to_string(), None, format!("{rule}: {e}", rule = rule.id)),
    };
    let units = doc.get("units").and_then(|j| j.as_array()).map(<[Json]>::to_vec).unwrap_or_default();
    let failed: Vec<String> = units.iter().filter(|u| u.get("active").and_then(|j| j.as_str()) == Some("failed")).map(|u| u.get("name").and_then(|j| j.as_str()).unwrap_or("?").to_string()).collect();
    let timeout = units.iter().filter(|u| u.get("timeoutS").and_then(|j| j.as_f64()).unwrap_or(90.0) > rule.threshold.parse::<f64>().unwrap_or(90.0)).count();
    let value = match rule.metric.as_str() {
        "failedUnits" => failed.len() as f64,
        "longestTimeout" => timeout as f64,
        other => return ("unknown".to_string(), None, format!("no arm for units metric `{other}`")),
    };
    ("ok".to_string(), Some(value), if failed.is_empty() { format!("{} unit(s), none failed, none waits longer than {}s", units.len(), rule.threshold) } else { format!("failed: {}", failed.join(", ")) })
}

fn ask_power(_ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    let src = reader.fetch(&rule.url);
    if !src.error.is_empty() {
        return ("quiet".to_string(), None, src.error.clone());
    }
    let doc = match json::parse(&src.body) {
        Ok(d) => d,
        Err(e) => return ("quiet".to_string(), None, format!("{rule}: {e}", rule = rule.id)),
    };
    let row = match doc.get("servers").and_then(|j| j.as_object()).and_then(|o| o.get(&rule.subject)) {
        Some(r) => r,
        None => return ("quiet".to_string(), None, format!("{} does not answer for {} — no row, not an empty row", rule.url, rule.id)),
    };
    let detail = match rule.metric.as_str() {
        "verdict" => row.get("verdict").and_then(|j| j.as_str()).unwrap_or("").to_string(),
        "chargePct" => row.get("chargePct").and_then(|j| j.as_f64()).map(|v| format!("{v}%")).unwrap_or_default(),
        "upsschedRunning" => row.get("upsschedRunning").and_then(|j| j.as_f64()).map(|v| format!("{}", v as i64)).unwrap_or_default(),
        other => return ("unknown".to_string(), None, format!("no arm for power metric `{other}`")),
    };
    if detail.is_empty() {
        return ("quiet".to_string(), None, format!("the answer for {} has no {metric}", rule.subject, metric = rule.metric));
    }
    let value = detail.parse::<f64>().ok().or_else(|| match rule.metric.as_str() {
        // A verdict is a word, not a number. The comparison still has an answer — the table
        // said which word it expects — but the `value` is the count of expectations that did
        // not hold, which is what a page can chart.
        "verdict" => Some(if detail == rule.threshold { 0.0 } else { 1.0 }),
        _ => None,
    });
    // For the `verdict` metric the word *is* the state: `answered`/`seen`/`quiet`/`unknown`
    // are network-status's stable verdict strings, so a `quiet` row is the `quiet` state, not
    // an `ok` that `decide` later flips to `fail`. Other power metrics (chargePct, a running
    // timer) keep the measured-number path, where the comparison alone decides the state.
    let state = match rule.metric.as_str() {
        "verdict" => detail.clone(),
        _ => "ok".to_string(),
    };
    (state, value, format!("{detail} — {source}", source = rule.source))
}

fn ask_prom(_ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    let src = reader.fetch(&rule.url);
    if !src.error.is_empty() {
        return ("quiet".to_string(), None, src.error.clone());
    }
    let samples = prom::parse(&src.body);
    // A power rule's subject is a mountpoint. That assumption is this crate's rule shape, not the
    // parser's, so it is spelled here: the shared crate takes the label it is given (`value_for`
    // moved back here from `common-rs/prom` for exactly that reason).
    let sample = prom::value_for(&samples, &rule.metric, "mountpoint", &rule.subject);
    match sample {
        Some(s) => ("ok".to_string(), Some(s.value), format!("{} = {} ({})", rule.metric, util::num(s.value), s.labels.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(","))),
        None => ("quiet".to_string(), None, format!("{}: the exporter never published {}; absent is not zero", rule.id, rule.metric)),
    }
}

fn ask_llm(ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    let src = reader.fetch(&rule.url);
    if !src.error.is_empty() {
        return ("quiet".to_string(), None, format!("{}: {}", rule.subject, src.error));
    }
    let doc = match json::parse(&src.body) {
        Ok(d) => d,
        Err(e) => return ("quiet".to_string(), None, format!("{rule}: {e}", rule = rule.id)),
    };
    let served: Vec<String> = doc.get("data").and_then(|j| j.as_array()).map(|a| a.iter().filter_map(|m| m.get("id").and_then(|j| j.as_str()).map(|s| s.to_string())).collect()).unwrap_or_default();
    match rule.metric.as_str() {
        "modelMissing" => {
            let missing: Vec<String> = ctx.rows.declared_models.iter().filter(|m| !served.contains(m)).cloned().collect();
            ("ok".to_string(), Some(missing.len() as f64), format!("{} of {} declared models are not served{}", missing.len(), ctx.rows.declared_models.len(), if missing.is_empty() { String::new() } else { format!(": {}", missing.join(", ")) }))
        }
        "modelUndeclared" => {
            let extra: Vec<String> = served.iter().filter(|m| !ctx.rows.declared_models.contains(m)).cloned().collect();
            ("ok".to_string(), Some(extra.len() as f64), format!("{} served model(s) no plan names{}", extra.len(), if extra.is_empty() { String::new() } else { format!(": {}", extra.join(", ")) }))
        }
        other => ("unknown".to_string(), None, format!("no arm for llm metric `{other}`")),
    }
}

fn ask_wake(ctx: &Ctx, reader: &mut Reader, rule: &Rule) -> (String, Option<f64>, String) {
    let src = reader.fetch(&rule.url);
    if !src.error.is_empty() {
        return ("quiet".to_string(), None, src.error.clone());
    }
    let doc = match json::parse(&src.body) {
        Ok(d) => d,
        Err(e) => return ("quiet".to_string(), None, format!("{rule}: {e}", rule = rule.id)),
    };
    let row = match doc.get("servers").and_then(|j| j.as_object()).and_then(|o| o.get(&rule.subject)) {
        Some(r) => r,
        None => return ("quiet".to_string(), None, format!("no row for {}", rule.subject)),
    };
    let live = row.get("wake").and_then(|j| j.as_bool()).unwrap_or(false);
    let declared = ctx.rows.wake.iter().any(|w| w.name == rule.subject);
    if !declared {
        return ("ok".to_string(), Some(0.0), format!("{} has no wake MAC in {}", rule.subject, rule.source));
    }
    let mac = ctx.rows.wake.iter().find(|w| w.name == rule.subject).map(|w| w.mac.clone()).unwrap_or_default();
    let verdict = row.get("verdict").and_then(|j| j.as_str()).unwrap_or("unknown").to_string();
    if live && verdict == "quiet" {
        return ("fail".to_string(), Some(1.0), format!("{verdict}: {subject} has a wake MAC ({mac}) declared by {source} and has said nothing for 300s — a NIC that can be woken and a box that is not answering are the same fact read twice", subject = rule.subject, mac = mac, source = rule.source));
    }
    if live {
        return ("ok".to_string(), Some(0.0), format!("{verdict}: armed, as {source} declares", source = rule.source));
    }
    ("fail".to_string(), Some(1.0), format!("the live answer says the NIC is not armed, but {source} declares {mac} — the table and the box disagree, and the box is the one that answers ({verdict})", source = rule.source, mac = mac, verdict = verdict))
}

fn ctime_stamp(unix: u64) -> String {
    common_ctime::utc_stamp(unix)
}

fn human_age(secs: u64) -> String {
    if secs < 3600 {
        return format!("{secs}s");
    }
    format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeResolver(Vec<(String, Vec<String>)>);
    impl Resolver for FakeResolver {
        fn resolve(&self, name: &str) -> Vec<String> {
            self.0.iter().find(|(n, _)| n == name).map(|(_, a)| a.clone()).unwrap_or_default()
        }
    }

    // `Default::default()` then assigning the few fields this fixture cares about reads
    // clearer than a literal repeating every `Rows` field.
    #[allow(clippy::field_reassign_with_default)]
    fn rows() -> Rows {
        let mut r = Rows::default();
        r.hostname = "services4".into();
        r.zone = "leighhack.org".into();
        r.hosts.insert("services1".into(), "10.3.1.25".into());
        r.declared_models = vec!["lfm3".into()];
        r.macs.insert("c8:d3:ff:a5:be:7c".into(), "services1".into());
        r.wake.push(crate::rules::Wake { name: "services1".into(), mac: "c8:d3:ff:a5:be:7c".into(), dest: "10.3.1.255".into(), declared_by: "common/dns-records.nix".into() });
        r
    }

    fn rule(family: &str, metric: &str, url: &str, cmp: &str, threshold: &str) -> Rule {
        Rule {
            id: format!("{family}/{metric}"),
            family: family.to_string(),
            subject: "services1".to_string(),
            source: "test".to_string(),
            url: url.to_string(),
            metric: metric.to_string(),
            severity: "warn".to_string(),
            action: "observe".to_string(),
            gate: true,
            cmp: cmp.to_string(),
            threshold: threshold.to_string(),
            note: String::new(),
        }
    }

    struct Fixture {
        args: Args,
        rows: Rows,
        prev: State,
        resolver: FakeResolver,
    }

    fn fixture(resolver: FakeResolver) -> Fixture {
        Fixture { args: Args::parse(&["--plan".to_string()]).unwrap(), rows: rows(), prev: State::default(), resolver }
    }

    fn ctx(f: &Fixture) -> Ctx<'_> {
        Ctx { args: &f.args, rows: &f.rows, prev: &f.prev, now: 1_796_472_000, llm_calls: 0, resolver: &f.resolver }
    }

    #[test]
    fn a_fact_in_a_rendered_file_is_read_as_a_file_not_as_a_socket() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver);
        let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        let path = format!("/tmp/night-warden-known-hosts-{}", std::process::id());
        std::fs::write(&path, "10.3.1.25 ecdsa-sha2-nistp256 AAAA\n").unwrap();
        let got = ask(&c, &mut reader, &rule("ssh", "pin", &format!("file://{path}"), "eq", "0"));
        assert_eq!(got.state, "ok", "{got:?}");
        // The same rule against a file that is not there: `unknown`, because the failure is this
        // box's, not a device that chose not to answer.
        let missing = ask(&c, &mut reader, &rule("ssh", "pin", "file:///proc/night-warden-no-such-file", "eq", "0"));
        assert_eq!(missing.state, "unknown", "{missing:?}");
        assert!(missing.detail.contains("no-such-file"), "{missing:?}");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_rule_that_names_an_https_source_is_read_by_the_shared_flag_set_not_by_this_crate() {
        // `common_http` refuses `https`, and that refusal is the point: the only way this crate
        // reaches a TLS origin is `common_llm`, in one place, with the same flags every other
        // caller uses.
        assert!(is_tls("https://llm.int.leighhack.org/v1/models"));
        assert!(!is_tls("http://10.3.1.23:9100/metrics"));
        assert!(!is_tls("file:///etc/ssh/ssh_known_hosts"));
    }

    #[test]
    fn a_fact_behind_a_socket_that_does_not_answer_is_quiet() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver); let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        let f = ask(&c, &mut reader, &rule("power", "verdict", "http://127.0.0.1:9/api/servers", "eq", "answered"));
        assert_eq!(f.state, "quiet");
        assert_eq!(f.value, None, "a connection failure is not a measurement of 0");
    }

    #[test]
    fn a_resolver_and_a_table_that_disagree_are_a_finding() {
        let resolver = FakeResolver(vec![("services1.leighhack.org".into(), vec!["10.3.1.99".into()])]);
        let f = fixture(resolver); let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        let f = ask(&c, &mut reader, &rule("dns", "resolvesTo", "", "lt", "1"));
        assert_eq!(f.state, "fail");
        assert!(f.detail.contains("10.3.1.99") && f.detail.contains("10.3.1.25"));
    }

    #[test]
    fn a_lease_whose_mac_the_table_never_declared_is_reported_as_itself() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver); let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        reader.put("http://x/api/leases", r#"{"leases":[{"ip":"10.3.1.50","name":"phone","mac":"aa:bb:cc:dd:ee:ff","known":false,"expires":0,"ttl":0,"pct":1.0}],"nets":[{"net":"10.3.1.0/24","pct":1.0}]}"#);
        let f = ask(&c, &mut reader, &rule("leases", "unpinnedMac", "http://x/api/leases", "eq", "0"));
        assert_eq!(f.state, "fail");
        assert_eq!(f.value, Some(1.0));
        assert!(f.detail.contains("aa:bb:cc:dd:ee:ff"));
    }

    #[test]
    fn a_wake_mac_the_box_disagrees_with_is_the_kind_of_bug_this_crate_exists_to_find() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver); let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        reader.put("http://x/api/servers", r#"{"servers":{"services1":{"verdict":"quiet","name":"services1","wake":false}},"generated":1796472000}"#);
        let f = ask(&c, &mut reader, &rule("wake", "wake", "http://x/api/servers", "present", ""));
        assert_eq!(f.state, "fail", "the table declares a wake MAC and the box says the NIC is not armed");
        assert!(f.detail.contains("not armed"));
    }

    #[test]
    fn a_series_an_exporter_never_published_is_absent_not_zero() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver); let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        reader.put("http://x/metrics", "# HELP x
# TYPE x gauge\nnode_load1 0.2\n");
        let f = ask(&c, &mut reader, &rule("prom", "node_filesystem_avail_bytes", "http://x/metrics", "gt", "100000000"));
        assert_eq!(f.state, "quiet");
        assert_eq!(f.value, None);
    }

    #[test]
    fn one_read_per_fact_per_pass() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver); let _c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        reader.put("http://x/api/leases", "{\"leases\":[],\"nets\":[]}");
        let before = reader.fetched;
        for _ in 0..3 {
            let src = reader.fetch("http://x/api/leases");
            assert_eq!(src.body, "{\"leases\":[],\"nets\":[]}");
        }
        assert_eq!(reader.fetched, before, "the cached read is not a second dial");
    }

    #[test]
    fn a_comparison_this_crate_cannot_evaluate_is_not_a_pass() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver); let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        let f = ask(&c, &mut reader, &rule("self", "passAgeS", "", "maybe", "1"));
        assert_eq!(f.state, "fail", "an undefined comparison cannot be an ok");
    }

    #[test]
    fn a_first_night_has_no_previous_pass_to_compare_with() {
        let resolver = FakeResolver(Vec::new());
        let f = fixture(resolver); let c = ctx(&f);
        let mut reader = Reader::new(&f.args);
        let f = ask(&c, &mut reader, &rule("self", "passAgeS", "", "lt", "3600"));
        assert_eq!(f.state, "unknown");
        assert!(f.detail.contains("no previous pass"));
    }
}
