//! The UPS block: what `upsc` says about *this* box, and the two numbers the
//! Servers tab prints from it.
//!
//! Split out of `servers.rs` because it is the one channel there that answers
//! about a different subject than every other row: `docs/ups-and-fleet-shutdown.md`
//! §8's second rule is that the UPS proves a fact about this box's own load and
//! never about another machine, which is why the page renders it as its own block
//! rather than a column.  The parsing rules that cost a measurement — the exact
//! keys and the `pgrep -c` exit status — are in the function comments and the
//! tests, and belong to this file rather than to the verdict order.

/// The two values the tab prints, pulled out of an `upsc` dump.
///
/// Exact keys, not prefixes. `upsc apc` on this router answers, in this order:
///
/// ```text
/// battery.charge: 100
/// battery.charge.low: 10
/// battery.charge.warning: 50
/// ```
///
/// so a prefix match lands on 50 and the page tells an operator with a full
/// battery that it is half empty — the one number on this tab that changes what
/// somebody decides to do during an outage. The test below is that real dump.
fn upsc_values(text: &str) -> (Option<String>, Option<u32>) {
    let mut status = None;
    let mut charge = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        match k.trim() {
            "ups.status" => status = Some(v.trim().to_string()),
            "battery.charge" => charge = parse_charge(v),
            _ => {}
        }
    }
    (status, charge)
}

/// The charge as a whole percent.
///
/// NUT prints `battery.charge` as `100` on some drivers and `100.0` on others
/// (and `upsc` itself has been seen with a trailing `%`), and the tab has one
/// use for the number: a line beside the runtime. So the leading integer is
/// what is kept, and a value that is not a number at all stays unknown rather
/// than becoming zero.
fn parse_charge(v: &str) -> Option<u32> {
    v.trim()
        .trim_end_matches('%')
        .split('.')
        .next()?
        .trim()
        .parse::<u32>()
        .ok()
}

/// The UPS block: a fact about this box's own load, not about any server.
#[derive(Clone, Debug)]
pub struct UpsBlock {
    pub name: String,
    pub status: Option<String>,
    pub charge_pct: Option<u32>,
    pub upssched_running: Option<usize>,
    pub killpower: bool,
    pub error: Option<String>,
}

impl UpsBlock {
    /// The block's own thread died.  There is no UPS verdict to fall back on —
    /// §8: the UPS proves a fact about this box, never about a server — so the
    /// row it belongs to is blank with the reason, not quietly `None`.
    pub(crate) fn crashed() -> Self {
        UpsBlock {
            name: String::new(),
            status: None,
            charge_pct: None,
            upssched_running: None,
            killpower: false,
            error: Some("the UPS block's own thread died".into()),
        }
    }
}

/// `upsc <name>`: reachable or not, and the two facts this tab prints — the
/// status line and the battery charge. Missing is a fact, not a crash.
pub fn ups_block(name: &str) -> UpsBlock {
    let mut out = UpsBlock {
        name: name.to_string(),
        status: None,
        charge_pct: None,
        upssched_running: None,
        killpower: std::path::Path::new("/run/killpower").exists(),
        error: None,
    };
    match std::process::Command::new("upsc").arg(name).output() {
        Ok(o) => {
            if o.status.success() {
                let text = String::from_utf8_lossy(&o.stdout);
                let (status, charge) = upsc_values(&text);
                out.status = status;
                out.charge_pct = charge;
            } else {
                out.error = Some(format!("upsc exited {}", o.status.code().unwrap_or(-1)));
            }
        }
        Err(e) => out.error = Some(format!("upsc: {e}")),
    }
    match std::process::Command::new("pgrep")
        .args(["-c", "upssched"])
        .output()
    {
        Ok(o) => {
            // `pgrep -c` prints the count *and* exits 1 when it is zero, which
            // is the healthy idle state — so the number is read first and the
            // exit status is only consulted when there is no number to read
            // (measured on the router 2026-11-29: `0`, rc 1).
            let text = String::from_utf8_lossy(&o.stdout);
            match text.trim().parse::<usize>() {
                Ok(n) => out.upssched_running = Some(n),
                Err(_) if o.status.code() == Some(1) => out.upssched_running = Some(0),
                Err(_) => {
                    if out.error.is_none() {
                        out.error = Some(format!(
                            "upssched: pgrep answered nothing usable (exit {})",
                            o.status.code().unwrap_or(-1)
                        ));
                    }
                }
            }
        }
        Err(e) => {
            if out.error.is_none() {
                out.error = Some(format!("pgrep: {e}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upsc_dump_is_read_by_exact_key() {
        // Copied from `upsc apc` on the router, 2026-11-29, in the order NUT
        // prints it: `battery.charge.low` and `.warning` follow the real value,
        // and reading keys by prefix lands on `.warning` and reports 50%.
        let dump = "battery.charge: 100\n\
                    battery.charge.low: 10\n\
                    battery.charge.warning: 50\n\
                    battery.runtime: 1012\n\
                    battery.voltage: 27.1\n\
                    ups.load: 24\n\
                    ups.status: OL\n";
        let (status, charge) = upsc_values(dump);
        assert_eq!(status.as_deref(), Some("OL"));
        assert_eq!(charge, Some(100), "the sibling keys are not the charge");
        // `ups.load` is a percentage too and is not the charge either; a dump
        // without a charge leaves it unknown rather than zero.
        let (status, charge) = upsc_values("ups.load: 24\nups.status: OL\n");
        assert_eq!(status.as_deref(), Some("OL"));
        assert_eq!(charge, None);
    }

    #[test]
    fn a_charge_survives_the_shapes_nut_prints() {
        assert_eq!(parse_charge("100"), Some(100));
        assert_eq!(parse_charge("100.0"), Some(100));
        assert_eq!(parse_charge(" 97.4 "), Some(97));
        assert_eq!(parse_charge("100%"), Some(100));
        assert_eq!(parse_charge("unknown"), None);
    }

}
