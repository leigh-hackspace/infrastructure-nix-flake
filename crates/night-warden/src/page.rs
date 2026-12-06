//! What the page shows, in the order a person reads it at 8 a.m.
//!
//! Seven panels, and the order is the argument:
//!
//!   1. **now** — the phase the pass is in, and how old that answer is. A page that shows a
//!     pass in progress is the difference between "it is working" and "it is hung", and the
//!     pass is the only thing that can say which;
//!   2. **the headline** — the model's first line, or the deterministic summary when the change
//!     gate kept the model out. The page says which of the two it is, because they are different
//!     claims;
//!   3. **what it found**, with the value, the baseline it was compared against, and where the
//!     fact came from;
//!   4. **what it cannot fix** — findings whose severity is above what this run is allowed to
//!     act on. These are the ones that need a person, and they are separated from the rest
//!     because a page that mixes them reads as noise;
//!   5. **what it did** — the action, whether it was asked by the rule table or proposed by the
//!     model, and the state *after* the action. A row that only says "posted" is not a fix;
//!   6. **what it suggested** — proposals, allowed or not, with the tier that made the decision;
//!   7. **provenance** — model, route, prompt version, call time, tokens, and the elapsed time.
//!
//! `quiet`, `unknown` and `stale` are shown as themselves and never as a number. The page is
//! served by the crate's own read-only server, so a pass that is stuck cannot take the page
//! down: every panel is a file, and a file that is old is labelled as old rather than redrawn
//! as current.

use crate::args::Args;
use crate::store::{self, Narrative, Progress};
use crate::util;
use common_json::Json;

pub fn page(args: &Args) -> String {
    let state = store::State::from_json(&store::read_json(&args.state));
    let narrative = Narrative::read(args);
    let progress = Progress::read(args).unwrap_or_default();
    let day = common_ctime::epoch_date(common_ctime::now_unix());
    let journal = store::read_lines(&args.journal, &store::JOURNAL_PREFIX, &day, 300);
    let now = common_ctime::now_unix();

    let mut out = String::new();
    out.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Night Warden</title>");
    out.push_str("<style>body{font:14px/1.5 ui-monospace,monospace;margin:2rem auto;max-width:62rem;color:#111}h1{font-size:1.2rem}h2{font-size:1rem;margin-top:1.6rem}table{border-collapse:collapse;width:100%}td,th{padding:.35rem .5rem;border-bottom:1px solid #ddd;text-align:left;vertical-align:top}th{font-weight:600}.quiet{color:#777}.stale{color:#a05}.fail{color:#b00}.ok{color:#070}.info{color:#555}.warn{color:#a60}.note{color:#333}.panel{margin-bottom:1.4rem}.muted{color:#666}code{background:#f4f4f4;padding:.1rem .3rem}</style></head><body>");
    out.push_str("<h1>Night Warden — <span class=\"muted\">");
    out.push_str(&util::esc(&narrative.model));
    out.push_str("</span></h1>");

    panel(&mut out, "Now", &now_panel(&progress, now));
    panel(&mut out, "Headline", &headline(&narrative));
    findings_table(&mut out, "What it found", &state.findings);
    serious_table(&mut out, "What it cannot fix", &state.findings);
    action_table(&mut out, "What it did", &journal, "action");
    proposal_table(&mut out, &narrative, args, rows_ref(args));
    provenance(&mut out, &narrative, &progress, args);

    out.push_str("<p class=\"muted\"><a href=\"/api/status\">state as JSON</a> · <a href=\"/api/journal\">today's journal</a> · <a href=\"/api/history\">baselines</a> · <a href=\"/metrics\">metrics</a> · <a href=\"/health\">health</a></p>");
    out.push_str("</body></html>");
    out
}

fn panel(out: &mut String, title: &str, body: &str) {
    out.push_str(&format!("<div class=\"panel\"><h2>{title}</h2><p>{body}</p></div>"));
}

fn now_panel(progress: &Progress, now: u64) -> String {
    if progress.phase.is_empty() {
        return "no pass has run yet on this box".to_string();
    }
    let age = now.saturating_sub(progress.updated_unix);
    // `>= 3600`, not `> 3600`: a pass exactly an hour old is old. `an_old_pass_is_called_old`
    // pins `updated_unix` and asks at +3600s, and `Progress::new` stamps `updated_unix` with
    // real `now_unix()`, so the fixture must override it (as it does) and the boundary must
    // include the hour.
    let stale = if age >= 3600 { " (stale: this is the last pass, not a live one)" } else { "" };
    format!(
        "phase <code>{phase}</code> · rule <code>{rule}</code> · {done}/{total} rules · {actions} action(s) · updated {when}{stale}",
        phase = util::esc(&progress.phase),
        rule = util::esc(&progress.rule),
        done = progress.rules_done,
        total = progress.rules_total,
        actions = progress.actions,
        when = common_ctime::utc_stamp(progress.updated_unix),
        stale = stale
    )
}

fn headline(n: &Narrative) -> String {
    let which = if n.prompt_version == "no model" { "the deterministic summary; the change gate kept the model out" } else { "the model's first line" };
    let mut s = format!("<span class=\"fail\">{}</span>", util::esc(&n.summary));
    if !n.error.is_empty() {
        s.push_str(&format!(" <span class=\"quiet\">({})</span>", util::esc(&n.error)));
    }
    s.push_str(&format!(" <span class=\"muted\">— {which}</span>"));
    s
}

fn findings_table(out: &mut String, title: &str, rows: &[store::Finding]) {
    out.push_str(&format!("<div class=\"panel\"><h2>{title}</h2>"));
    if rows.is_empty() {
        out.push_str("<p class=\"quiet\">nothing reported</p></div>");
        return;
    }
    out.push_str("<table><tr><th>rule</th><th>state</th><th>value</th><th>baseline</th><th>fact</th><th>source</th></tr>");
    for f in rows {
        out.push_str(&format!(
            "<tr><td><code>{}</code></td><td class=\"{}\">{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"muted\">{}</td></tr>",
            util::esc(&f.rule),
            class_for(&f.state),
            util::esc(&f.state),
            value_of(f.value),
            value_of(f.baseline),
            util::esc(&f.detail),
            util::esc(&f.source),
        ));
    }
    out.push_str("</table></div>");
}

fn serious_table(out: &mut String, title: &str, rows: &[store::Finding]) {
    let serious: Vec<&store::Finding> = rows.iter().filter(|f| matches!(f.severity.as_str(), "warn" | "error" | "critical")).collect();
    out.push_str(&format!("<div class=\"panel\"><h2>{title}</h2>"));
    if serious.is_empty() {
        out.push_str("<p class=\"quiet\">nothing above what this run is allowed to act on</p></div>");
        return;
    }
    out.push_str("<table><tr><th>rule</th><th>severity</th><th>fact</th><th>what was asked</th></tr>");
    for f in serious {
        out.push_str(&format!(
            "<tr><td><code>{}</code></td><td class=\"warn\">{}</td><td>{}</td><td>{}</td></tr>",
            util::esc(&f.rule),
            util::esc(&f.severity),
            util::esc(&f.detail),
            util::esc(&f.action),
        ));
    }
    out.push_str("</table></div>");
}

fn action_table(out: &mut String, title: &str, journal: &[Json], kind: &str) {
    let rows: Vec<&Json> = journal.iter().filter(|j| j.get("kind").and_then(|k| k.as_str()) == Some(kind)).collect();
    out.push_str(&format!("<div class=\"panel\"><h2>{title}</h2>"));
    if rows.is_empty() {
        out.push_str("<p class=\"quiet\">nothing was done, which is the normal shape of a night</p></div>");
        return;
    }
    out.push_str("<table><tr><th>action</th><th>tier</th><th>asked by</th><th>outcome</th><th>before</th><th>after</th><th>why</th></tr>");
    for a in rows {
        out.push_str(&format!(
            "<tr><td><code>{}</code></td><td>{}</td><td class=\"{}\">{}</td><td>{}</td><td class=\"muted\">{}</td><td class=\"muted\">{}</td><td class=\"muted\">{}</td></tr>",
            util::esc(a.get("id").and_then(|j| j.as_str()).unwrap_or("")),
            util::esc(a.get("tier").and_then(|j| j.as_str()).unwrap_or("")),
            if a.get("asked_by").and_then(|j| j.as_str()) == Some("model") { "warn" } else { "muted" }.to_string(),
            util::esc(a.get("asked_by").and_then(|j| j.as_str()).unwrap_or("")),
            util::esc(a.get("outcome").and_then(|j| j.as_str()).unwrap_or("")),
            util::esc(a.get("before").and_then(|j| j.as_str()).unwrap_or("")),
            util::esc(a.get("after").and_then(|j| j.as_str()).unwrap_or("")),
            util::esc(a.get("reason").and_then(|j| j.as_str()).unwrap_or("")),
        ));
    }
    out.push_str("</table></div>");
}

fn rows_ref(args: &Args) -> crate::rules::Rows {
    // The table is re-read for the page because the page must answer "would this have been
    // allowed?" against the same table the pass used, and not against a copy the page made up.
    crate::rules::load(&args.rows).unwrap_or_default()
}

fn proposal_table(out: &mut String, n: &Narrative, args: &Args, rows: crate::rules::Rows) {
    out.push_str("<div class=\"panel\"><h2>What it suggested</h2>");
    if n.findings.is_empty() && n.observations.is_empty() && n.proposals.is_empty() {
        out.push_str("<p class=\"quiet\">no model was dialled, so there is nothing to suggest</p></div>");
        return;
    }
    out.push_str("<table><tr><th>rule</th><th>what it said</th></tr>");
    for (rule, said) in &n.findings {
        out.push_str(&format!("<tr><td><code>{rule}</code><td>{said}</td></tr>"));
    }
    for (rule, said, sev) in &n.observations {
        out.push_str(&format!("<tr><td><code>{rule}</code><td class=\"{sev}\">{said}</td></tr>"));
    }
    out.push_str("</table>");
    if !n.proposals.is_empty() {
        out.push_str("<table><tr><th>proposal</th><th>why</th><th>allowed by the table?</th></tr>");
        for (rule, id, why) in &n.proposals {
            let allowed = crate::say::approve(&rows, &args.tiers, &(rule.clone(), id.clone(), why.clone()));
            out.push_str(&format!(
                "<tr><td><code>{id}</code></td><td>{why}</td><td class=\"{}\">{}</td></tr>",
                if allowed.is_some() { "ok" } else { "quiet" }.to_string(),
                if allowed.is_some() { "yes — the tier is allowed for this run" } else { "no: not in the table, or the tier is not allowed" }.to_string(),
            ));
        }
        out.push_str("</table>");
    }
}

fn provenance(out: &mut String, n: &Narrative, progress: &Progress, args: &Args) {
    out.push_str("<div class=\"panel\"><h2>Provenance</h2><table><tr><th>fact</th><th>value</th></tr>");
    for (k, v) in [
        ("model", n.model.clone()),
        ("route", n.route.clone()),
        ("prompt version", n.prompt_version.clone()),
        ("called", if n.called_unix == 0 { "not dialled".to_string() } else { common_ctime::utc_stamp(n.called_unix) }),
        ("elapsed", format!("{} ms", n.elapsed_ms)),
        ("this run's tiers", if args.tiers.is_empty() { "the table's list".to_string() } else { args.tiers.join(", ") }),
        ("dry run", if args.dry_run { "yes — nothing was posted".to_string() } else { "no".to_string() }),
        ("state file", args.state.clone()),
        ("rules", args.rows.clone()),
        ("last pass", common_ctime::utc_stamp(progress.updated_unix)),
    ] {
        out.push_str(&format!("<tr><td class=\"muted\">{k}</td><td>{v}</td></tr>"));
    }
    out.push_str("</table></div>");
}

fn class_for(state: &str) -> String {
    match state {
        "fail" => "fail",
        "quiet" => "quiet",
        "unknown" => "stale",
        "ok" => "ok",
        _ => "info",
    }
    .to_string()
}

/// A value that was never measured prints as itself, not as zero. This is the same rule the store
/// keeps: `None` is an answer, and a baseline of `0.0` for a rule that has never been answered is a
/// lie about a thing nobody measured.
fn value_of(v: Option<f64>) -> String {
    match v {
        None => "no baseline yet".to_string(),
        Some(v) => util::num(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_was_never_measured_is_not_printed_as_zero() {
        // `None` is "no baseline yet", and `Some(0.0)` is a measured zero — the two must not
        // collapse, which is the whole point of `value_of` taking `Option<f64>` and not a `Json`.
        assert_eq!(value_of(None), "no baseline yet");
        assert_eq!(value_of(Some(0.0)), "0");
        assert_eq!(value_of(Some(42.0)), "42");
    }

    #[test]
    fn quiet_unknown_and_stale_are_shown_as_themselves() {
        assert_eq!(class_for("quiet"), "quiet");
        assert_eq!(class_for("unknown"), "stale");
        assert_eq!(class_for("ok"), "ok");
        assert_eq!(class_for("fail"), "fail");
    }

    #[test]
    fn a_page_with_no_pass_says_so_rather_than_showing_an_empty_table() {
        let p = Progress::new("");
        let s = now_panel(&p, 1_796_472_000);
        assert!(s.contains("no pass has run yet"), "{s}");
    }

    #[test]
    fn an_old_pass_is_called_old() {
        let mut p = Progress::new("ask");
        p.updated_unix = 1_796_472_000;
        let s = now_panel(&p, 1_796_475_600);
        assert!(s.contains("stale"), "{s}");
        let fresh = now_panel(&p, 1_796_472_100);
        assert!(!fresh.contains("stale"), "a pass that is running is not stale");
    }
}
