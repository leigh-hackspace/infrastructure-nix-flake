//! argv and its defaults, and the refusals that belong at parse time.
//!
//! Knows nothing about `/proc`, MongoDB or systemd — it turns strings into a
//! [`Config`] or a complaint, which is what makes every default below
//! unit-testable without a JVM in the room.
//!
//! The defaults are the calibrated numbers from the measured incident
//! (`docs/unifi-os-server.md` §the 27117 wedge), not round numbers: 90 % and 16
//! sit far from both the wedged reading (97.9 %, 236) and the healthy one
//! (1.6 %, 1), so the unit does not need flags to be right on the box it ships to.

use std::path::PathBuf;

pub const USAGE: &str = "\
unifi-watchdog <check|heal|status> [flags]        (flags: --help)

  check    sample the JVM's threads and exit 0 healthy / 10 wedged / 20 unknown
  heal     check, and if wedged restart the in-container unit (rate-limited)
  status   print what one window sees, never a verdict, always exit 0

flags:
  --java-pid N          the JVM to watch (default: the box's only `java`)
  --thread-name NAME    the thread class whose wedge is recognised (mongo-db)
  --thread-pct PCT      a thread is spinning above this share of a core (90)
  --max-threads N       the pool is piled at this many live threads (16)
  --samples N           snapshots per window; sustained means N-1 intervals (3)
  --interval SEC        seconds between snapshots (5)
  --restart-command P   program `heal` runs (no shell, so no quoting trap)
  --restart-arg A       argument to it, repeatable, in order
  --state-file PATH     where `heal` records its last attempt
  --min-interval SEC    seconds between allowed heals (3600)
  --restart-timeout SEC  give up on the restart command after this (900)
  --dry-run             decide and print, run nothing, touch nothing
";

#[derive(Debug, Clone)]
pub struct Config {
    pub mode: Mode,
    pub java_pid: Option<u64>,
    pub thread_name: String,
    pub thread_pct: f64,
    pub max_threads: usize,
    pub samples: usize,
    pub interval_secs: u64,
    pub restart_command: Option<String>,
    pub restart_args: Vec<String>,
    pub state_file: PathBuf,
    pub min_interval: u64,
    pub restart_timeout: u64,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Check,
    Heal,
    Status,
}

/// Parse argv. `Err` is the message to print on stderr with exit 2.
pub fn parse(args: &[String]) -> Result<Config, String> {
    let mut c = Config {
        mode: Mode::Status, // replaced below; `status` is never a silent default
        java_pid: None,
        thread_name: "mongo-db".into(),
        thread_pct: 90.0,
        max_threads: 16,
        samples: 3,
        interval_secs: 5,
        restart_command: None,
        restart_args: Vec::new(),
        state_file: PathBuf::from("/var/lib/unifi-watchdog/last-heal"),
        min_interval: 3600,
        restart_timeout: 900,
        dry_run: false,
    };

    let mut mode: Option<Mode> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        // A value-taking flag consumes the next argument; running off the end is a
        // bad flag, never a silent empty value. The closure owns the only mutation
        // of `i` beyond the loop's own step, so a flag and its value are always
        // consumed together and a value is never re-read as a flag.
        let mut next = || -> Result<String, String> {
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("{a} needs a value"))
        };
        match a {
            "check" => mode = Some(Mode::Check),
            "heal" => mode = Some(Mode::Heal),
            "status" => mode = Some(Mode::Status),
            "--help" | "-h" => return Err(USAGE.into()),
            "--java-pid" => {
                c.java_pid = Some(
                    next()?
                        .parse()
                        .map_err(|_| "--java-pid needs a number")?,
                )
            }
            "--thread-name" => c.thread_name = next()?,
            "--thread-pct" => {
                c.thread_pct = next()?
                    .parse()
                    .map_err(|_| "--thread-pct needs a number")?
            }
            "--max-threads" => {
                c.max_threads = next()?
                    .parse()
                    .map_err(|_| "--max-threads needs a number")?
            }
            "--samples" => c.samples = next()?.parse().map_err(|_| "--samples needs a number")?,
            "--interval" => {
                c.interval_secs = next()?.parse().map_err(|_| "--interval needs a number")?
            }
            "--restart-command" => c.restart_command = Some(next()?),
            "--restart-arg" => c.restart_args.push(next()?),
            "--state-file" => c.state_file = PathBuf::from(next()?),
            "--min-interval" => {
                c.min_interval = next()?.parse().map_err(|_| "--min-interval needs a number")?
            }
            "--restart-timeout" => {
                c.restart_timeout =
                    next()?.parse().map_err(|_| "--restart-timeout needs a number")?
            }
            "--dry-run" => c.dry_run = true,
            other => return Err(format!("unknown argument {other}")),
        }
        i += 1;
    }

    let Some(mode) = mode else {
        return Err(format!("no mode given\n{USAGE}"));
    };
    c.mode = mode;

    // Refusals that are cheaper at parse time than at the moment of need.
    if c.samples < 2 {
        return Err("--samples must be >= 2: one snapshot measures nothing".into());
    }
    if c.interval_secs == 0 {
        return Err("--interval must be > 0".into());
    }
    if !(c.thread_pct > 0.0 && c.thread_pct <= 800.0) {
        // >100 % is legitimate on a multi-core box (one thread cannot exceed 100,
        // but the ceiling is not this program's business); a zero or negative
        // line would call every thread on the box a wedge.
        return Err("--thread-pct must be in (0, 800]".into());
    }
    if c.max_threads == 0 {
        return Err("--max-threads must be > 0 (0 would make any pool 'piled')".into());
    }
    if mode == Mode::Heal && c.restart_command.is_none() {
        // A heal with nothing to run would exit 0 and claim it fixed something.
        return Err("heal needs --restart-command".into());
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_defaults_are_the_calibrated_incident_numbers() {
        let c = parse(&a(&["check"])).unwrap();
        assert_eq!(c.thread_name, "mongo-db");
        assert!((c.thread_pct - 90.0).abs() < f64::EPSILON);
        assert_eq!(c.max_threads, 16);
        assert_eq!(c.samples, 3);
        assert_eq!(c.min_interval, 3600);
        assert!(c.java_pid.is_none(), "auto-discovery is the default");
    }

    #[test]
    fn heal_without_a_command_is_refused() {
        let e = parse(&a(&["heal"])).unwrap_err();
        assert!(e.contains("--restart-command"), "{e}");
    }

    #[test]
    fn a_lone_value_flag_is_a_bad_flag() {
        assert_eq!(parse(&a(&["check", "--interval"])).unwrap_err(), "--interval needs a value");
    }

    #[test]
    fn one_snapshot_cannot_measure_a_sustained_spin() {
        assert!(parse(&a(&["check", "--samples", "1"])).is_err());
    }

    #[test]
    fn a_zero_pile_line_is_refused_because_it_would_always_fire() {
        assert!(parse(&a(&["check", "--max-threads", "0"])).is_err());
        assert!(parse(&a(&["check", "--thread-pct", "0"])).is_err());
    }

    #[test]
    fn restart_args_keep_their_order() {
        let c = parse(&a(&[
            "heal",
            "--restart-command",
            "podman",
            "--restart-arg",
            "exec",
            "--restart-arg",
            "unifi",
        ]))
        .unwrap();
        assert_eq!(c.restart_args, vec!["exec", "unifi"]);
    }

    #[test]
    fn an_unknown_mode_is_a_finding_not_a_status() {
        assert!(parse(&a(&["watch"])).is_err());
    }
}
