//! `/metrics`: the pass, the row states, and the two ages — nothing else.
//!
//! The prefix is `census_` and the series are few, because the failure mode
//! `crates/llm-hub` documents applies here too: two series answering nearly the same
//! question with different units on one dashboard is a finding nobody notices. So this
//! file publishes *this crate's* facts only — the verdicts it derived and the ages of
//! the answers they rest on. Box load, memory, disk and network are `node_exporter`'s
//! on :9100 (`common/exporters.nix`), already scraped; re-publishing them here would be
//! a second answer to one question.
//!
//! What the metrics **do not** carry: the certificate's days remaining as a number.
//! `verdict::verdict` puts it in the row's `measured` ("40 d") and its `evidence`, and the
//! state gauge is what a Prometheus rule needs (the threshold is `CERT_WARN_DAYS` in the
//! code, so the rule that fires is the rule the code fired). A metric re-parsed out of a
//! rendered string would be a second copy of one number, able to disagree with the row.
//!
//! There is no scrape row for this box yet: `services4` is not in
//! `common/monitoring-endpoints.nix`, and adding one is a change to another machine.
//! The endpoint is here so the row is a one-line follow-up rather than a rebuild — see
//! `docs/follow-ups.md`.

use crate::check::State;
use crate::state::Store;

/// Render the whole exposition. `now` is the wall clock at scrape time, because an
/// *age* has to be relative to when it was read — the pass clock is on the page and in
/// the JSON, where "the pass that produced this file" is the right reference.
pub fn render(state: Option<&Store>, now: u64) -> String {
    let mut out = String::with_capacity(16 * 1024);
    let Some(store) = state else {
        // A readable "no data" that is still valid exposition: a poller sees the gauge
        // at 0 rather than a scrape error, which is the difference between "the box is
        // down" and "the box has not probed yet".
        out.push_str("# HELP census_up Whether a pass has written the state file.\n");
        out.push_str("# TYPE census_up gauge\n");
        out.push_str("census_up 0\n");
        return out;
    };

    out.push_str("# HELP census_up Whether a pass has written the state file.\n");
    out.push_str("# TYPE census_up gauge\n");
    out.push_str("census_up 1\n");

    out.push_str("# HELP census_pass_age_seconds Seconds since the last pass this file records.\n");
    out.push_str("# TYPE census_pass_age_seconds gauge\n");
    out.push_str(&format!(
        "census_pass_age_seconds {}\n",
        now.saturating_sub(store.generated_unix)
    ));

    out.push_str("# HELP census_pass_duration_ms Wall time of the last pass.\n");
    out.push_str("# TYPE census_pass_duration_ms gauge\n");
    out.push_str(&format!("census_pass_duration_ms {}\n", store.pass.duration_ms));

    out.push_str("# HELP census_pass_jobs_run Jobs asked in the last pass.\n");
    out.push_str("# TYPE census_pass_jobs_run gauge\n");
    out.push_str(&format!("census_pass_jobs_run {}\n", store.pass.jobs_run));

    out.push_str("# HELP census_pass_interval_seconds The probe timer's interval.\n");
    out.push_str("# TYPE census_pass_interval_seconds gauge\n");
    out.push_str(&format!(
        "census_pass_interval_seconds {}\n",
        store.pass.interval_s
    ));

    let counts = store.counts();
    out.push_str("# HELP census_rows_total Facts known, by state and by carry.\n");
    out.push_str("# TYPE census_rows_total gauge\n");
    for key in ["total", "ok", "fail", "unknown", "carried"] {
        let n = counts.get(key).and_then(|j| j.as_u64()).unwrap_or(0);
        out.push_str(&format!("census_rows_total{{state=\"{key}\"}} {n}\n"));
    }

    out.push_str("# HELP census_check_state Verdict for one fact: 0 ok, 1 unknown, 2 fail.\n");
    out.push_str("# TYPE census_check_state gauge\n");
    for r in store.rows.values() {
        out.push_str(&format!(
            "census_check_state{{id=\"{}\",family=\"{}\",subject=\"{}\"}} {}\n",
            escape_label(&r.id),
            r.family.id(),
            escape_label(&r.subject),
            state_code(r.state)
        ));
    }

    out.push_str("# HELP census_check_value_age_seconds Seconds since the value a row is showing was measured — larger than the last ask on a carried row.\n");
    out.push_str("# TYPE census_check_value_age_seconds gauge\n");
    for r in store.rows.values() {
        out.push_str(&format!(
            "census_check_value_age_seconds{{id=\"{}\"}} {}\n",
            escape_label(&r.id),
            now.saturating_sub(r.value_since_unix)
        ));
    }

    out
}

fn state_code(s: State) -> u8 {
    match s {
        State::Ok => 0,
        State::Unknown => 1,
        State::Fail => 2,
    }
}

/// Prometheus label escaping: `\\`, `\"` and newlines. A subject is a hostname, an
/// address or a vhost name, so this is belt-and-braces — but a label with a raw quote in
/// it makes the whole exposition unparseable, which is a failure of the endpoint rather
/// than of one row.
fn escape_label(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Family;
    use crate::check::Row;

    fn store() -> Store {
        let mut s = Store::empty(1_000, "services4".into(), "/x.json".into(), 300);
        s.rows.insert(
            "dns/a/x".into(),
            Row {
                id: "dns/a/x".into(),
                family: Family::Dns,
                subject: "x.int.leighhack.org".into(),
                declared: "10.3.1.23".into(),
                measured: "10.3.1.23".into(),
                state: State::Ok,
                evidence: String::new(),
                source: "test".into(),
                asked_unix: 1_000,
                value_since_unix: 1_000,
                error: None,
            },
        );
        s
    }

    #[test]
    fn no_state_file_is_a_valid_exposition_saying_so() {
        let text = render(None, 1_000);
        assert!(text.contains("census_up 0"), "{text}");
        assert!(text.contains("# TYPE census_up gauge"), "{text}");
    }

    #[test]
    fn a_pass_renders_the_gauges_it_claims() {
        let text = render(Some(&store()), 1_300);
        assert!(text.contains("census_up 1\n"), "{text}");
        assert!(text.contains("census_pass_interval_seconds 300"), "{text}");
        assert!(text.contains("census_pass_age_seconds 300"), "the age is the scrape's clock: {text}");
        assert!(text.contains("census_rows_total{state=\"ok\"} 1"), "{text}");
        assert!(
            text.contains("census_check_state{id=\"dns/a/x\",family=\"dns\",subject=\"x.int.leighhack.org\"} 0"),
            "{text}"
        );
        assert!(text.contains("census_check_value_age_seconds{id=\"dns/a/x\"} 300"), "{text}");
    }

    #[test]
    fn a_row_never_measured_has_no_age_to_report() {
        let mut s = store();
        s.rows.get_mut("dns/a/x").unwrap().value_since_unix = 0;
        let text = render(Some(&s), 1_300);
        assert!(text.contains("census_check_value_age_seconds{id=\"dns/a/x\"} 1300"), "{text}");
    }

    #[test]
    fn state_codes_are_the_documented_order() {
        assert_eq!(state_code(State::Ok), 0);
        assert_eq!(state_code(State::Unknown), 1);
        assert_eq!(state_code(State::Fail), 2);
    }

    #[test]
    fn every_help_line_has_a_matching_type_line() {
        let text = render(Some(&store()), 1_000);
        let helps: Vec<&str> = text.lines().filter(|l| l.starts_with("# HELP ")).map(|l| l.split_whitespace().nth(2).unwrap()).collect();
        let types: Vec<&str> = text.lines().filter(|l| l.starts_with("# TYPE ")).map(|l| l.split_whitespace().nth(2).unwrap().split('{').next().unwrap()).collect();
        assert_eq!(helps, types, "a HELP without a TYPE (or the reverse) is a scrape error");
    }

    #[test]
    fn labels_cannot_break_the_exposition() {
        // `r"…"` cannot hold a `"` at all — a `\"` inside it *ends* the raw string and the
        // `d")` after it is a stray token, which is the error this line used to be.  An
        // ordinary literal spells the same bytes.
        assert_eq!(escape_label("a\\b\"c\nd"), "a\\\\b\\\"c\\nd");
        assert_eq!(escape_label("plain.int"), "plain.int");
    }
}
