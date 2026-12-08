//! Small shared pieces for this crate: escaping, one-line text, the median, number shapes.
//!
//! The calendar half is in `crates/common-rs/ctime` (`AGENTS.md` rule 2): the day name a journal
//! file gets and the day a certificate expires on are the same arithmetic, and a second copy of it
//! is what rule 2 exists to prevent. What is here is only what this crate needs for itself — HTML
//! escaping for a page that prints text a device chose, and the median, which is the baseline.

/// Escape for a page. The evidence this crate renders is text a device chose — an exporter metric,
/// a unit's `detail`, a model's sentence — so it goes through `esc` before it reaches a browser.
/// Census's `page.rs` established the rule for the same reason.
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

/// The median of a list of measured values, or `None` when there is nothing to measure. A first
/// night has no baseline, and `None` is the answer rather than a guessed zero (`store.rs` keeps
/// `null` as `null` through a JSON round-trip; this function feeds it).
pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = sorted.len();
    Some(sorted[(n - 1) / 2])
}

/// Split a comma-separated list into its parts. Deleted rather than kept: this crate has no
/// `--allow-tiers`-shaped flag to split, and a function whose only caller is its own test is a copy
/// of `night-warden`'s `util.rs` with nothing to do (`AGENTS.md` rule 2, and rule 23: dead config is
/// deleted, not parked).

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esc_covers_every_character_a_device_chose() {
        assert_eq!(esc("<b>&"), "&lt;b&gt;&amp;");
        assert_eq!(esc("\"q\""), "&quot;q&quot;");
    }

    #[test]
    fn one_line_caps_and_flattens_an_embedded_break() {
        assert_eq!(one_line("a\n  b", 50), "a b");
        let long = "x".repeat(200);
        let capped = one_line(&long, 10);
        assert_eq!(capped.chars().count(), 11); // ten chars plus the ellipsis
    }

    #[test]
    fn median_of_nothing_is_none_not_zero() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[1.0]), Some(1.0));
        assert_eq!(median(&[1.0, 2.0, 3.0]), Some(2.0));
    }
}
