//! Shared crate — the calendar arithmetic, in one place.
//!
//! This was `crates/census/src/dial.rs`'s. It moves here because a second crate needs it:
//! `crates/night-warden` names its day files `journal-YYYY-MM-DD.jsonl` and a baseline
//! window by day, and AGENTS.md rule 2 will not allow a second copy of the same civil-date
//! maths. `dial.rs` re-exports these names so census's call sites and its tests did not
//! move — the tests moved here, with the functions, because a test of a shared function
//! belongs with the function.
//!
//! Two clocks are kept apart on purpose, and that is the whole crate:
//!
//!   * [`now_unix`] is *this second* — a measurement, and the thing a provenance field
//!     records;
//!   * [`epoch_date`] is the *day name* — a label for a file, and the thing a baseline
//!     window is counted in. They are not the same quantity and a page that shows one as
//!     the other is lying about which is stale.
//!
//! `days_from_civil` is Howard Hinnant's algorithm (the same one `gmtime` implements):
//! integer-only, no timezone database, correct across 1970..9999. GMT is assumed because
//! that is what `openssl x509 -enddate` prints — measured 2026-12-06 against the front
//! door, which answers `notAfter=Jan 22 16:30:53 2027 GMT`.

use std::time::{SystemTime, UNIX_EPOCH};

/// Whole seconds since the epoch, right now.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Days between 1970-01-01 and `y-m-d`, for `y` in 1..9999 (Hinnant, `civil_from_days`' inverse).
pub fn days_from_civil(y: i64, m: u32, d: u64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Whole seconds since the epoch → `YYYY-MM-DD`, UTC.
///
/// `epoch_date` is `days_from_civil`'s inverse, so the two agree by construction and
/// `epoch_date(parse_gmt(x)) == x`'s date half is a testable pair. Used for a certificate's
/// evidence line, where "valid until 2027-01-15" is actionable and "valid for 40 d" is not.
pub fn epoch_date(unix: u64) -> String {
    let z = (unix as i64) / 86_400 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    // The inverse of `days_from_civil`'s `doy`, term for term: `days_from_civil` builds
    // `doe = yoe*365 + yoe/4 - yoe/100 + doy`, so `doy` is `doe` minus that year part.
    // (Hinnant's `civil_from_days` writes the same quantity as `doe - (153*yoe+2)/5`
    // under a different era decomposition; spelling out the inverse of *this* file's
    // forward function is what makes `epoch_date(parse(x)) == x`'s date half true.)
    let doy = doe - (yoe * 365 + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// `Nov 30 12:00:00 2026 GMT` → whole seconds since the epoch.
pub fn parse_gmt(value: &str) -> Option<u64> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() != 5 || parts[4] != "GMT" {
        return None;
    }
    let month = month_name(parts[0])?;
    let day: u64 = parts[1].parse().ok()?;
    let clock: Vec<u64> = parts[2].split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let year: i64 = parts[3].parse().ok()?;
    if clock.len() != 3 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((days as u64) * 86_400 + clock[0] * 3600 + clock[1] * 60 + clock[2])
}

fn month_name(name: &str) -> Option<u32> {
    Some(match name {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    })
}

/// `YYYY-MM-DD HH:MM:SS`, UTC. A timestamp is rendered the same way by the page, the
/// `--status` line and the journal, so a finding quoted from one can be found in the other.
pub fn utc_stamp(unix: u64) -> String {
    let day = (unix as i64) / 86_400;
    let clock = unix % 86_400;
    let (y, m, d) = civil_from_days(day);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        clock / 3600,
        (clock % 3600) / 60,
        clock % 60
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_from_civil_matches_known_epochs() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        assert_eq!(days_from_civil(2024, 2, 29), 19_782, "a leap day");
        assert_eq!(days_from_civil(2023, 3, 1), 19_417, "the day after a non-leap Feb");
        assert_eq!(days_from_civil(2026, 12, 3), 20_790);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017, "the century leap-year rule");
        assert_eq!(days_from_civil(1900, 3, 1), -25_508, "and the exception to it");
    }

    #[test]
    fn parses_an_openssl_enddate() {
        assert_eq!(parse_gmt("Jan  1 00:00:00 1970 GMT"), Some(0));
        assert_eq!(parse_gmt("Dec 31 23:59:59 2099 GMT"), Some(4_102_444_799));
        // `Dec  5` (two spaces, a right-aligned day) splits the same way.
        assert_eq!(parse_gmt("Dec  5 12:00:00 2026 GMT"), Some(1_796_472_000));
        assert_eq!(parse_gmt("Nov 30 12:00:00 2026 GMT"), Some(1_796_040_000));
        assert_eq!(parse_gmt("Jan 22 16:30:53 2027 GMT"), Some(1_800_635_453), "the front door's own leaf, measured 2026-12-06");
        assert_eq!(parse_gmt("30 Nov 2026"), None, "not the openssl form");
        assert_eq!(parse_gmt("Nov 30 12:00:00 2026 UTC"), None, "not GMT");
    }

    #[test]
    fn epoch_date_round_trips_the_civil_functions() {
        assert_eq!(epoch_date(0), "1970-01-01");
        assert_eq!(epoch_date(10_957 * 86_400), "2000-01-01");
        assert_eq!(epoch_date(20_790 * 86_400), "2026-12-03");
        assert_eq!(epoch_date(1_796_040_000), "2026-11-30");
        assert_eq!(epoch_date(4_102_444_799), "2099-12-31");
        for secs in [0u64, 1_000_000_000, 1_796_040_000, 4_102_444_799] {
            let day = (secs as i64) / 86_400;
            assert_eq!(
                days_from_civil(
                    epoch_date(secs)[0..4].parse().unwrap(),
                    epoch_date(secs)[5..7].parse().unwrap(),
                    epoch_date(secs)[8..10].parse().unwrap(),
                ),
                day,
                "{secs}"
            );
        }
    }

    #[test]
    fn a_stamp_and_a_day_name_agree_about_which_day_it_is() {
        // The two are different quantities — a second and a label — and the pair is the
        // test that they are the same day.
        let secs = 1_796_472_000; // 2026-12-05 12:00:00 GMT
        assert_eq!(utc_stamp(secs), "2026-12-05 12:00:00");
        assert_eq!(epoch_date(secs), "2026-12-05");
        assert_eq!(epoch_date(1_796_515_199), "2026-12-05", "the last second of the day");
        assert_eq!(epoch_date(1_796_515_200), "2026-12-06", "and the first of the next");
        assert_eq!(utc_stamp(4_102_444_799), "2099-12-31 23:59:59");
    }

    #[test]
    fn now_unix_is_a_measurement_not_a_day() {
        let t = now_unix();
        assert!(t > 1_700_000_000, "the clock is not the epoch");
        assert_eq!(epoch_date(t).len(), 10);
    }
}
