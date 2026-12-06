//! The flags, and what each mode is allowed to do.
//!
//! Six modes, and the difference between them is what they may touch:
//!
//!   * `--plan` — the rule table as JSON, nothing dialled. Safe on the router, because a
//!     plan is the same bytes the module rendered (`just warden-plan`), and it is the only
//!     mode that can answer "what would this pass do?" without doing it;
//!   * `--ask <rule>` — one rule, one answer, no state written. The debug verb;
//!   * `--pass` — the nightly pass: ask, judge, act, narrate, save. Writes only to its own
//!     state, journal and report directories;
//!   * `--serve` — the page and the JSON APIs. Reads the files `--pass` wrote and dials
//!     nothing, so a page cannot be the thing that hangs during the incident;
//!   * `--status` — the last pass's summary from the state file, without asking anyone;
//!   * `--mcp` — one JSON-RPC body on stdin, one answer on stdout, for the fleet's agents.
//!     No transport here: `common-rs/mcp` owns the protocol, and reading stdin is the half
//!     that does not duplicate it.
//!
//! `--allow-tiers` can only *narrow* what the table allows. That direction is the whole
//! safety argument: the tiers are a decision written in the flake and reviewed in a diff,
//! and a flag that could widen them would let a shell invocation decide what the agent is
//! allowed to do to the network.

use crate::util::csv;
use common_service::{arg, arg_opt};

pub const USAGE: &str = "night-warden — the nightly pass over the network, the smallest repair it is allowed to make, and what it cannot fix\n\
  \n\
  modes (one is required)\n\
    --plan            the rule table as JSON; dials nothing, so it runs on gw\n\
    --ask <rule-id>   ask one rule and print the answer; writes nothing\n\
    --pass            the nightly pass: ask, judge, act, narrate, save\n\
    --serve           the page, the JSON APIs and /metrics; dials nothing\n\
    --status          the last pass, read from the state file; dials nothing\n\
    --mcp             one JSON-RPC body on stdin, one answer on stdout\n\
  \n\
  paths (the module renders the table and owns the state directory)\n\
    --rows PATH        /etc/night-warden/rows.json\n\
    --state PATH       --history DIR --journal DIR --reports DIR --progress PATH\n\
    --token-file PATH  the runtime secret; read at start-up, never printed\n\
    --port 8094 --bind 0.0.0.0  the page, on the address the module hands it\n\
  \n\
  bounds\n\
    --allow-tiers a,b  narrows the table's tiers; it cannot widen them\n\
    --dry-run          every action is recorded, none is performed\n\
    --no-llm           the deterministic pass only: no model is dialled\n\
    --force-llm        narrate even when nothing changed (the change gate is the default)\n\
    --max-days N       how many nights a baseline is computed from\n\
    --curl PATH            the one tool this crate runs, and only for the model call\n";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Plan,
    Ask,
    Pass,
    Serve,
    Status,
    Mcp,
}

#[derive(Debug)]
pub struct Args {
    pub mode: Mode,
    pub ask_rule: String,
    pub rows: String,
    pub state: String,
    pub history: String,
    pub journal: String,
    pub reports: String,
    pub progress: String,
    pub token_file: String,
    pub token: String,
    pub bind: String,
    pub port: u16,
    pub tiers: Vec<String>,
    pub dry_run: bool,
    pub no_llm: bool,
    pub force_llm: bool,
    pub max_days: u64,
    pub max_llm_calls: u64,
    pub max_tokens: u64,
    pub llm_timeout_s: u64,
    pub http_timeout_s: u64,
    pub curl: String,
    pub help: bool,
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

pub fn parse(argv: &[String]) -> Result<Args, String> {
    // `--help`/`-h` are the one input that answers without a mode (the mode a person uses to
    // learn what the crate expects). An *empty* argv is not help — it is a missing mode, and
    // must fall through to the `one mode` error below, so `run(&[])` names the modes rather
    // than reaching `plan()` and reading an empty `rows` path (`cannot read :`).
    if flag(argv, "--help") || argv.first().map(|a| a == "-h").unwrap_or(false) {
        return Ok(Args {
            mode: Mode::Plan,
            ask_rule: String::new(),
            rows: String::new(),
            state: String::new(),
            history: String::new(),
            journal: String::new(),
            reports: String::new(),
            progress: String::new(),
            token_file: String::new(),
            token: String::new(),
            bind: String::new(),
            port: 0,
            tiers: Vec::new(),
            dry_run: false,
            no_llm: false,
            force_llm: false,
            max_days: 0,
            max_llm_calls: 0,
            max_tokens: 0,
            llm_timeout_s: 0,
            http_timeout_s: 0,
            curl: String::new(),
            help: true,
        });
    }
    let mode = if flag(argv, "--plan") {
        Mode::Plan
    } else if flag(argv, "--ask") {
        Mode::Ask
    } else if flag(argv, "--pass") {
        Mode::Pass
    } else if flag(argv, "--serve") {
        Mode::Serve
    } else if flag(argv, "--status") {
        Mode::Status
    } else if flag(argv, "--mcp") {
        Mode::Mcp
    } else {
        return Err("one mode is required: --plan, --ask, --pass, --serve, --status or --mcp".to_string());
    };

    let a = Args {
        mode,
        ask_rule: arg_opt(argv, "--ask").unwrap_or_default(),
        rows: arg(argv, "--rows", Some("/etc/night-warden/rows.json")),
        state: arg(argv, "--state", Some("/var/lib/night-warden/state.json")),
        history: arg(argv, "--history", Some("/var/lib/night-warden/history")),
        journal: arg(argv, "--journal", Some("/var/lib/night-warden/journal")),
        reports: arg(argv, "--reports", Some("/var/lib/night-warden/reports")),
        progress: arg(argv, "--progress", Some("/var/lib/night-warden/progress.json")),
        token_file: arg(argv, "--token-file", Some("/run/secrets/status_dashboard_lan_token")),
        token: String::new(),
        bind: arg(argv, "--bind", Some("0.0.0.0")),
        port: arg(argv, "--port", Some("8094")).parse().unwrap_or(8094),
        tiers: csv(&arg(argv, "--allow-tiers", Some(""))),
        dry_run: flag(argv, "--dry-run"),
        no_llm: flag(argv, "--no-llm"),
        force_llm: flag(argv, "--force-llm"),
        max_days: arg(argv, "--max-days", Some("14")).parse().unwrap_or(14),
        max_llm_calls: arg(argv, "--max-llm-calls", Some("1")).parse().unwrap_or(1),
        max_tokens: arg(argv, "--max-tokens", Some("3000")).parse().unwrap_or(3000),
        llm_timeout_s: arg(argv, "--llm-timeout", Some("15")).parse().unwrap_or(15),
        http_timeout_s: arg(argv, "--http-timeout", Some("3")).parse().unwrap_or(3),
        curl: arg(argv, "--curl", Some("curl")),
        help: false,
    };
    if mode == Mode::Ask && a.ask_rule.is_empty() {
        return Err("--ask needs a rule id (see --plan)".to_string());
    }
    Ok(a)
}

impl Args {
    /// The mode switch's entry point, spelled as an associated function so a caller writes
    /// `Args::parse(argv)`; the body is the free `parse`, the single definition.
    pub fn parse(argv: &[String]) -> Result<Args, String> {
        parse(argv)
    }

    /// Read the token once, at start-up. Nothing in this crate prints it: the value is
    /// needed to *send* it, and a crate that prints what it sends is a crate that puts a
    /// credential in a journal.
    pub fn read_token(&mut self) -> String {
        match std::fs::read_to_string(&self.token_file) {
            Ok(t) => {
                self.token = t.trim().to_string();
                self.token.clone()
            }
            Err(e) => {
                eprintln!("cannot read the token from {}: {e}", self.token_file);
                String::new()
            }
        }
    }

    /// The read-only half of `read_token`: the file's current value, cached on no field. A
    /// long-lived page holds `&Args` and cannot call `&mut self`, but must still see a rotated
    /// token on the next request, so it re-reads the path each time — the same source, never a
    /// second copy of the trim-or-empty rule.
    pub fn token_now(&self) -> String {
        std::fs::read_to_string(&self.token_file).map(|t| t.trim().to_string()).unwrap_or_default()
    }

    /// The tiers this run may use: the table's list, narrowed by the flag. An empty flag
    /// means the table's list; a flag naming a tier the table did not declare narrows to
    /// the intersection, which is usually nothing — and that is the answer, not an error,
    /// because a run that cannot do anything is a run that reports.
    pub fn allowed_tiers(&self, table: &[String]) -> Vec<String> {
        if self.tiers.is_empty() {
            return table.to_vec();
        }
        table.iter().filter(|t| self.tiers.contains(t)).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(|p| p.to_string()).collect()
    }

    #[test]
    fn a_mode_is_required() {
        let e = parse(&v("--rows /tmp/x")).unwrap_err();
        assert!(e.contains("one mode"), "{e}");
    }

    #[test]
    fn ask_needs_a_rule() {
        let e = parse(&v("--ask")).unwrap_err();
        assert!(e.contains("needs a rule id"), "{e}");
    }

    #[test]
    fn the_default_paths_are_the_ones_the_module_renders() {
        let a = parse(&v("--plan")).unwrap();
        assert_eq!(a.rows, "/etc/night-warden/rows.json");
        assert_eq!(a.state, "/var/lib/night-warden/state.json");
        assert_eq!(a.token_file, "/run/secrets/status_dashboard_lan_token");
        assert_eq!(a.port, 8094);
    }

    #[test]
    fn the_flag_can_only_narrow_the_table() {
        let table = vec!["observe".to_string(), "wake".to_string(), "restart".to_string()];
        let a = parse(&v("--plan --allow-tiers wake,restart")).unwrap();
        assert_eq!(a.allowed_tiers(&table), vec!["wake", "restart"]);
        // A tier the table never declared narrows to nothing: the run still reports, it just
        // cannot act, and that is the difference between a guard and a suggestion.
        let invented = parse(&v("--plan --allow-tiers reboot")).unwrap();
        assert!(invented.allowed_tiers(&table).is_empty());
        // Nothing named means the table's own list.
        assert_eq!(parse(&v("--plan")).unwrap().allowed_tiers(&table), table);
    }

    #[test]
    fn a_port_that_is_not_a_number_is_the_default_not_a_panic() {
        assert_eq!(parse(&v("--plan --port 99999999999")).unwrap().port, 8094);
    }

    #[test]
    fn the_page_listens_on_the_address_the_module_hands_it() {
        // A default of 127.0.0.1 is the trap: the front door is on another box, so a page that
        // binds loopback answers the health check and nothing else.
        let a = parse(&v("--serve")).unwrap();
        assert_eq!(a.bind, "0.0.0.0");
        assert_eq!(parse(&v("--serve --bind 10.3.1.51")).unwrap().bind, "10.3.1.51");
    }
}
