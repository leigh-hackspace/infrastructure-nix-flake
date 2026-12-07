//! Prometheus text, read as facts.
//!
//! A `/metrics` page is a fact a running process can answer, so a rule reads it instead of
//! copying it (AGENTS.md rule 31): `node_filesystem_avail_bytes` is what a box says about
//! itself tonight, and a `health-thresholds.nix` row is the expectation the flake declared.
//! Both halves are needed, and this file only knows how to read the first.
//!
//! The parser is deliberately small and does the two things a hand-written one usually gets
//! wrong:
//!
//!   * `# HELP` and `# TYPE` are comments, not samples, and a rule that read them as samples
//!     would report a value of `NaN` for every series it was looking for;
//!   * label matching is a *subset* test, not an equality test, because the same series
//!     arrives with labels the table does not name (`device`, `mountpoint`, `mode`) and a
//!     rule that demanded a full match would find nothing on a box whose mount is named
//!     differently from the one the table guessed.
//!
//! It moved out of `crates/night-warden/src/prom.rs` when `crates/night-audit` became the second
//! caller (`AGENTS.md` rule 2: shared code goes in `crates/common-rs/`, never a second copy — three
//! of those crates exist because the code had already drifted). The one thing that did not move is
//! `value_for`'s old mountpoint assumption: a mountpoint is the warden's power-rule shape, so that
//! half went back to the caller that assumed it, and this file takes the label it is given.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Sample<'a> {
    pub name: &'a str,
    pub labels: BTreeMap<String, String>,
    pub value: f64,
}

pub fn parse(text: &str) -> Vec<Sample<'_>> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (head, rest) = match line.split_once(' ') {
            Some((h, r)) => (h, r),
            None => continue,
        };
        let value = match parse_number(rest.trim()) {
            Some(v) => v,
            None => continue,
        };
        let (name, labels) = match head.split_once('{') {
            Some((n, tail)) => (n, parse_labels(tail.trim_end_matches('}'))),
            None => (head, BTreeMap::new()),
        };
        out.push(Sample { name, labels, value });
    }
    out
}

fn parse_labels(body: &str) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    let mut rest = body;
    while !rest.is_empty() {
        let (key, tail) = match rest.split_once('=') {
            Some((k, t)) => (k, t),
            None => break,
        };
        let mut value = String::new();
        let mut chars = tail.chars();
        if chars.next() != Some('"') {
            break;
        }
        // `while let Some(c) = chars.next()` (not `for c in chars`, which moves `chars`, nor
        // `for c in &mut chars`, whose loop-body borrow is still live when the escape arm calls
        // `chars.next()` — E0499). `next()` yields `c` and releases the borrow before the body
        // runs, so the escape arm can call `chars.next()` again and the tail can read `as_str()`.
        while let Some(c) = chars.next() {
            if c == '\\' {
                // An escaped quote inside a label value is two characters here and one in
                // the fact; a parser that stopped at the first `"` would name a label after
                // half of it.
                if let Some(next) = chars.next() {
                    value.push(next);
                    continue;
                }
            }
            if c == '"' {
                break;
            }
            value.push(c);
        }
        labels.insert(key.to_string(), value);
        // `chars` borrows `tail`, which borrows `rest`, so `rest` cannot be reassigned from
        // `chars.as_str()` while that borrow is live. `chars.as_str()`'s length gives the byte
        // offset past the separator; `rest` is then sliced from the *original* `rest`, after the
        // borrow of `chars` has ended at the close of this block.
        let consumed = tail.len() - chars.as_str().len();
        if chars.next().is_none() {
            break;
        }
        rest = &tail[consumed + 1..];
    }
    labels
}

/// Prometheus writes `NaN`, `+Inf` and `-Inf` in its text format, and Rust's `parse::<f64>`
/// accepts `NaN` but not the signed infinities. A series that is `+Inf` is a fact, not a
/// parse failure: it is what a counter looks like when the exporter has been up forever.
fn parse_number(s: &str) -> Option<f64> {
    match s {
        "NaN" => Some(f64::NAN),
        "+Inf" => Some(f64::INFINITY),
        "-Inf" => Some(f64::NEG_INFINITY),
        _ => s.parse::<f64>().ok(),
    }
}

/// The first sample of `name` whose labels contain all of `want`.
pub fn find<'a>(samples: &'a [Sample<'a>], name: &str, want: &BTreeMap<String, String>) -> Option<&'a Sample<'a>> {
    samples.iter().filter(|s| s.name == name).find(|s| want.iter().all(|(k, v)| s.labels.get(k) == Some(v)))
}

/// How many series carry `name`, the count an `absent`/`present` rule could ask as its fact.
pub fn count(samples: &[Sample<'_>], name: &str) -> usize {
    samples.iter().filter(|s| s.name == name).count()
}

/// The first sample of `name` whose `label` equals `value`. The two callers name their own
/// label: night-warden's power rules key on `mountpoint`, night-audit's rows carry the labels
/// the table declared. A shared parser that hardcoded one of them would be one caller's shape
/// wearing the other's name, so this is the general form and `value_for` went back to the
/// caller that assumed a mountpoint.
pub fn value_for<'a>(samples: &'a [Sample<'a>], name: &str, label: &str, value: &str) -> Option<&'a Sample<'a>> {
    let mut want = BTreeMap::new();
    if !label.is_empty() {
        want.insert(label.to_string(), value.to_string());
    }
    find(samples, name, &want)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# HELP node_filesystem_avail_bytes Available bytes
# TYPE node_filesystem_avail_bytes gauge\nnode_filesystem_avail_bytes{mountpoint=\"/\",device=\"tmpfs\"} 412889825280\nnode_filesystem_avail_bytes{mountpoint=\"/boot\"} 955985920\nnode_load1 0.1\nsmartctl_device_temperature{device=\"/dev/sda\",exp=\"150\"} 33\nsmartctl_device_temperature{device=\"/dev/sdb\",exp=\"150\"} +Inf\nnode_memory_MemAvailable_bytes NaN\n";

    #[test]
    fn comments_are_not_samples() {
        let s = parse(TEXT);
        assert_eq!(s.len(), 6, "the HELP and TYPE lines are not facts");
    }

    #[test]
    fn a_label_is_a_fact_of_its_own() {
        let s = parse(TEXT);
        let root = value_for(&s, "node_filesystem_avail_bytes", "mountpoint", "/").unwrap();
        assert_eq!(root.value, 412_889_825_280.0);
        assert_eq!(root.labels.get("device").unwrap(), "tmpfs", "the labels the table did not name are still there");
    }

    #[test]
    fn an_infinity_is_a_number_not_a_parse_failure() {
        let s = parse(TEXT);
        let hot = s.iter().find(|x| x.labels.get("device") == Some(&"/dev/sdb".to_string())).unwrap();
        assert_eq!(hot.value, f64::INFINITY);
        let nan = s.iter().find(|x| x.name == "node_memory_MemAvailable_bytes").unwrap();
        assert!(nan.value.is_nan(), "NaN stays NaN rather than becoming 0");
    }

    #[test]
    fn a_mount_the_exporter_never_reported_is_absent_not_zero() {
        let s = parse(TEXT);
        assert!(value_for(&s, "node_filesystem_avail_bytes", "mountpoint", "/nas").is_none(), "absent is not zero");
    }

    #[test]
    fn an_escaped_quote_inside_a_label_does_not_end_the_label() {
        let s = parse(r#"up{instance="a\"b",job="x"} 1"#);
        assert_eq!(s[0].labels.get("instance").unwrap(), "a\"b");
        assert_eq!(s[0].labels.get("job").unwrap(), "x");
    }

    #[test]
    fn counting_a_series_is_the_fact_a_rule_can_check() {
        let s = parse(TEXT);
        assert_eq!(count(&s, "smartctl_device_temperature"), 2);
        assert_eq!(count(&s, "smartctl_devices"), 0, "a series nobody publishes is not a series that published zero");
    }
}
