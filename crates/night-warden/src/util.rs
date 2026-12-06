//! Small shared pieces for this crate: escaping, one-line text, the median, number shapes.
//!
//! The calendar half is in `crates/common-rs/ctime` (AGENTS.md rule 2): the day name a
//! journal file gets and the day a certificate expires on are the same arithmetic, and a
//! second copy of it is what rule 2 exists to prevent. What is here is only what this crate
//! needs for itself — HTML escaping for a page that prints text a device chose, and the
//! median, which is the baseline.

use std::collections::BTreeMap;

/// Escape for a page. The evidence this crate renders is text a device chose — a lease's
/// name, a unit's `detail`, a model's sentence — so it goes through `esc` before it reaches
/// a browser. Census's `page.rs` established the rule for the same reason.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// A detail on one line, capped. A finding is a table row and a journal line, and both are
/// unreadable when one of them holds a 4 KB unit log; the full text stays in the journal.
pub fn one_line(s: &str, max: usize) -> String {
    // A newline becomes a space, so `"a\nb"` is `"a b"` — but `"  a\nb  "` would then hold the
    // leading/trailing spaces *and* the one that replaced `\n`, giving `"a b  c"`. Join the
    // whitespace-separated words so an embedded break cannot leave a double space.
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    flat.chars().take(max).collect::<String>() + "…"
}

/// A comma list, as the flags and the rendered table both spell it. Empty entries drop, so
/// `--allow-tiers ,,observe,` is the same as `--allow-tiers observe`.
pub fn csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The middle of a set, which is the baseline. Median not mean: one night where a box was
/// rebooting and a build ran on it moves a mean and should not move a baseline.
pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = v.len() / 2;
    if v.len() % 2 == 1 {
        Some(v[mid])
    } else {
        Some((v[mid - 1] + v[mid]) / 2.0)
    }
}

/// A number the way the page prints it: an integer when it is one, two decimals otherwise.
pub fn num(v: f64) -> String {
    if v.is_nan() {
        return "nan".to_string();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        // Two decimals as a cap, not a fixed width: 87.914 is "87.91", but -2.5 must not
        // become "-2.50" — a table reads a trailing zero as false precision. Trim one
        // trailing zero from the fixed `.2` rendering (`.00` is already caught as an integer).
        let s = format!("{v:.2}");
        match s.strip_suffix('0') {
            Some(t) => t.to_string(),
            None => s,
        }
    }
}

/// The sorted set a `common_json::object` would build, for a comparison the table cannot
/// make at evaluation time (lease MACs against the declared set).
pub fn set_of(values: &[String]) -> BTreeMap<String, ()> {
    let mut set = BTreeMap::new();
    for v in values {
        set.insert(v.clone(), ());
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_what_a_device_chose() {
        assert_eq!(esc("a <b> & \"c\""), "a &lt;b&gt; &amp; &quot;c&quot;");
        // The point of the case is the apostrophe: a `'` is a quote, not markup, so it becomes
        // `&#39;`. A `&` already in the device's own text is *still* escaped to `&amp;` — the
        // first assertion pins that, so the `&` here cannot stay raw (`lease&amp;#39;name`).
        assert_eq!(esc("lease&#39;name"), "lease&amp;#39;name", "a quote is not markup");
    }

    #[test]
    fn a_detail_stays_on_one_line_and_stops_when_it_is_told_to() {
        assert_eq!(one_line("  a\nb\r\nc  ", 20), "a b c");
        let long = "x".repeat(30);
        let out = one_line(&long, 10);
        assert_eq!(out.chars().count(), 11, "10 plus the ellipsis");
        assert!(out.ends_with('…'));
    }

    #[test]
    fn a_csv_drops_what_is_empty() {
        assert_eq!(csv(" observe ,wake ,,restart "), vec!["observe", "wake", "restart"]);
        assert!(csv(",").is_empty());
    }

    #[test]
    fn a_median_is_not_a_mean() {
        // The one bad night is the point: the mean is dragged to 42.8 by the 200, while the
        // median of the sorted [2,3,4,5,200] is the middle value, 4, which the outlier does not
        // move. (An earlier comment claimed "mean 20.8, median 3", which is neither number for
        // this data — the assertion now states the arithmetic the function actually performs.)
        let v = [3.0, 4.0, 200.0, 5.0, 2.0];
        assert_eq!(median(&v), Some(4.0), "the outlier moves the mean, not the middle value");
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), Some(2.5), "an even set averages the middle pair");
        assert_eq!(median(&[]), None, "no nights is not a baseline of zero");
    }

    #[test]
    fn numbers_print_the_way_a_table_reads_them() {
        assert_eq!(num(3.0), "3");
        assert_eq!(num(-2.5), "-2.5");
        assert_eq!(num(87.914), "87.91");
        assert_eq!(num(f64::NAN), "nan");
    }
}
