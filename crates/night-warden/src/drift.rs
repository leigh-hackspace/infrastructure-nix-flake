//! What is normal for this box, computed from the nights that made it normal.
//!
//! A finding on its own says "the disk has 1 GB free". A finding with a baseline says "this
//! box has had 950 GB free every night for three weeks and tonight it has 1 GB", which is a
//! different finding and a different severity. The baseline is the median of the values this
//! crate recorded for the same rule on the nights it kept, so the history is not a log: it is
//! the input to the judgement.
//!
//! Order matters and is the whole trick:
//!
//!   * the pass reads the history, judges, and *then* appends tonight's line. A baseline that
//!     included tonight would compare tonight with itself;
//!   * a rule that has never been answered has no baseline, and `None` is printed as `first
//!     night`, not as `0`. `drift` is false for it, because "the only night we have is this
//!     one" is not evidence of change — it is evidence of one night;
//!   * the median, not the mean, because a single night where somebody ran a build on a box
//!     would move a mean and make every following night look normal by comparison.
//!
//! The tolerance is 25% of the baseline plus an absolute floor (`DRIFT_FLOOR`), so a rule whose
//! values are `0` and `0.0001` is not a drift. That is a choice, not a measurement, and it is the choice
//! that decides how many rows a report has: too tight and every night is a wall of drift, too
//! loose and a disk fills quietly for a month.

use crate::args::Args;
use crate::store;
use crate::store::Finding;
use crate::util;

/// The tolerance, as a fraction of the baseline. Named rather than inlined because it is the
/// number a person arguing about this crate will argue about.
pub const DRIFT_FRACTION: f64 = 0.25;

/// The absolute floor a change must clear, so a baseline of `0` (a load of 0.0, a disk with
/// 0 bytes written, an up-counter at 0) does not turn the `f64::EPSILON` tiebreaker (2.2e-16)
/// into "any nonzero is drift". `0.0001` against `0` is the same answer; a 0.25 *relative*
/// window is meaningless at a baseline of zero, so the floor is what the ratio cannot express.
pub const DRIFT_FLOOR: f64 = 0.001;

pub fn apply(args: &Args, findings: &mut [Finding]) {
    for f in findings.iter_mut() {
        let values = store::history_values(args, &f.rule, args.max_days);
        f.baseline = util::median(&values);
        f.drift = match (f.value, f.baseline) {
            (Some(v), Some(b)) => (v - b).abs() > b.abs() * DRIFT_FRACTION + DRIFT_FLOOR,
            _ => false,
        };
    }
}

/// How many nights a rule has been asked, which is what the page prints next to a baseline:
/// a median of one night and a median of fourteen are different claims.
pub fn nights(args: &Args, rule: &str) -> usize {
    store::history_values(args, rule, args.max_days).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> String {
        // `std::process::id()` alone is identical for every test in the binary, and cargo runs
        // them in parallel, so one test's `remove_dir_all` deletes another's history dir mid-read
        // (the same collision `rules::write_tmp` hit). An atomic counter gives each test its own.
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let d = format!("/tmp/warden-drift-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_history(d: &str, lines: &[&str]) {
        let day = common_ctime::epoch_date(common_ctime::now_unix());
        std::fs::write(format!("{d}/history-{day}.jsonl"), lines.join("\n")).unwrap();
    }

    #[test]
    fn one_bad_night_does_not_become_the_baseline() {
        let d = dir();
        write_history(&d, &[
            r#"{"kind":"finding","rule":"disk/root","value":950000000000}"#,
            r#"{"kind":"finding","rule":"disk/root","value":940000000000}"#,
            r#"{"kind":"finding","rule":"disk/root","value":955000000000}"#,
            r#"{"kind":"finding","rule":"disk/root","value":1000000000}"#,
            r#"{"kind":"finding","rule":"disk/root","value":951000000000}"#,
        ]);
        let mut args = Args::parse(&vec!["--plan".to_string()]).unwrap();
        args.history = d.clone();
        let mut f = Finding {
            rule: "disk/root".into(),
            family: "disk".into(),
            subject: "/".into(),
            state: "fail".into(),
            severity: "warn".into(),
            model_severity: None,
            gate: true,
            value: Some(1_000_000_000.0),
            baseline: None,
            drift: false,
            changed: true,
            detail: String::new(),
            source: "test".into(),
            action: "observe".into(),
            unix: common_ctime::now_unix(),
        };
        apply(&args, std::slice::from_mut(&mut f));
        // The median is the good nights, so tonight reads as a change of three orders of
        // magnitude rather than as "close to the mean".
        assert_eq!(f.baseline, Some(950_000_000_000.0));
        assert!(f.drift);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_rule_with_no_history_has_no_baseline_and_no_drift() {
        let d = dir();
        let mut args = Args::parse(&vec!["--plan".to_string()]).unwrap();
        args.history = d.clone();
        let mut f = Finding { rule: "clock/llm-hub".into(), value: Some(12.0), ..empty() };
        apply(&args, std::slice::from_mut(&mut f));
        assert_eq!(f.baseline, None, "first night is not a baseline of zero");
        assert!(!f.drift);
        assert_eq!(nights(&args, "clock/llm-hub"), 0);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_number_that_moved_by_nothing_is_not_a_drift() {
        let d = dir();
        write_history(&d, &[r#"{"kind":"finding","rule":"clock/x","value":0}"#]);
        let mut args = Args::parse(&vec!["--plan".to_string()]).unwrap();
        args.history = d.clone();
        let mut f = Finding { rule: "clock/x".into(), value: Some(0.0001), baseline: None, drift: false, ..empty() };
        apply(&args, std::slice::from_mut(&mut f));
        assert!(!f.drift, "0.0001 against a baseline of 0 is the same answer");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn a_baseline_only_reads_the_lines_that_are_measurements() {
        let d = dir();
        write_history(&d, &[
            r#"{"kind":"action","rule":"wake/services1","value":1}"#,
            r#"{"kind":"narrative","value":5}"#,
            r#"not json at all"#,
            r#"{"kind":"finding","rule":"disk/root","value":7}"#,
        ]);
        let mut args = Args::parse(&vec!["--plan".to_string()]).unwrap();
        args.history = d.clone();
        assert_eq!(nights(&args, "disk/root"), 1, "an action line is not a measurement of a rule");
        std::fs::remove_dir_all(&d).ok();
    }

    fn empty() -> Finding {
        Finding {
            rule: String::new(),
            family: String::new(),
            subject: String::new(),
            state: "ok".into(),
            severity: "info".into(),
            model_severity: None,
            gate: true,
            value: None,
            baseline: None,
            drift: false,
            changed: false,
            detail: String::new(),
            source: String::new(),
            action: "observe".into(),
            unix: 0,
        }
    }
}
