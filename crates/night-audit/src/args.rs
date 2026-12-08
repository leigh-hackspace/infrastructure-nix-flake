//! The flags, and what each mode is allowed to do.
//!
//! Five modes, and the difference between them is what they may touch:
//!
//!   * `--config` — the config document as JSON, nothing dialled. Safe on any box, because a
//!     document is the same bytes the module rendered (`just audit-plan`), and it is the only
//!     mode that can answer "what would this pass do?" without doing it;
//!   * `--ask <question>` — one question, one answer, no state written. The debug verb;
//!   * `--pass` — the nightly pass: gather, judge, narrate, save. Writes only to its own
//!     state, journal and report directories;
//!   * `--serve` — the page and the JSON APIs. Reads the files `--pass` wrote and dials
//!     nothing, so a page cannot be the thing that hangs during an incident;
//!   * `--status` — the last pass's summary from the state file, without asking anyone.
//!
//! `--no-llm` is the deterministic half only: no model is dialled, and its summary is a different
//! claim labelled `no model`. `--force-llm` overrides the change gate when you want to see the
//! prompt. There is no action half here: this crate investigates, it does not act.

use common_service::{arg, arg_opt};

pub const USAGE: &str = "night-audit — the nightly investigation of this box's evidence, and what a model said about it\n\
  \n\
  modes (one is required)\n\
    --config          the config document as JSON; dials nothing, so it runs anywhere\n\
    --ask <question>  ask one question and print the answer; writes nothing\n\
    --pass            the nightly pass: gather, judge, narrate, save\n\
    --serve           the page and the JSON APIs; dials nothing\n\
    --status          the last pass, read from the state file; dials nothing\n\
  \n\
  paths (the module renders the document and owns the state directory)\n\
    --config PATH     /etc/night-audit/config.json\n\
    --state PATH      --history DIR --journal DIR --reports DIR --progress PATH\n\
    --token-file PATH the runtime secret; read at start-up, never printed\n\
    --port 8099 --bind 0.0.0.0  the page, on the address the module hands it\n\
  \n\
  bounds\n\
    --no-llm          the deterministic pass only: no model is dialled\n\
    --force-llm       narrate even when nothing changed (the change gate is the default)\n\
    --max-days N      how many nights a baseline is computed from\n\
    --max-llm-calls N the bound on the model call, one per pass by default\n\
    --curl PATH       the one tool this crate runs, and only for the model call\n";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Config,
    Ask,
    Pass,
    Serve,
    Status,
}

/// Everything a mode needs, parsed once from argv.
#[derive(Debug)]
pub struct Args {
    pub mode: Mode,
    pub ask_question: String,
    pub config: String,
    pub state: String,
    pub history: String,
    pub journal: String,
    pub reports: String,
    pub progress: String,
    pub token_file: String,
    pub bind: String,
    pub port: u16,
    pub no_llm: bool,
    pub force_llm: bool,
    pub max_days: u64,
    pub max_llm_calls: u64,
    pub max_tokens: u64,
    pub llm_timeout_s: u64,
    pub http_timeout_s: u64,
    pub curl: String,
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

impl Args {
    /// Parse argv into one mode plus its paths and bounds. `--help`/`-h` answers without a mode;
    /// an *empty* argv is a missing mode, not help, and falls through to the error below.
    pub fn parse(argv: &[String]) -> Result<Args, String> {
        if flag(argv, "--help") || argv.first().map(|a| a == "-h").unwrap_or(false) {
            return Ok(Args {
                mode: Mode::Config,
                ask_question: String::new(),
                config: String::new(),
                state: String::new(),
                history: String::new(),
                journal: String::new(),
                reports: String::new(),
                progress: String::new(),
                token_file: String::new(),
                bind: String::new(),
                port: 0,
                no_llm: false,
                force_llm: false,
                max_days: 0,
                max_llm_calls: 0,
                max_tokens: 0,
                llm_timeout_s: 0,
                http_timeout_s: 0,
                curl: String::new(),
            });
        }

        // One mode is required; help answers without one, and an empty argv is not help.
        //
        // The *mode* flags are checked before `--config`, because `--config` is a path argument
        // every mode except `--ask` shares: a unit's ExecStart carries both its mode flag and the
        // rendered document path, so checking `--config` first would classify `--pass`/`--serve`
        // as `--config` — the page printed the document and exited with success instead of binding
        // :8099 (the restart loop this fix ends), and the pass wrote no state file at all.
        let mode: Mode = if flag(argv, "--pass") {
            Mode::Pass
        } else if flag(argv, "--ask") {
            Mode::Ask
        } else if flag(argv, "--serve") {
            Mode::Serve
        } else if flag(argv, "--status") {
            Mode::Status
        } else if flag(argv, "--config") {
            Mode::Config
        } else {
            return Err(
                "one mode is required: --config, --ask, --pass, --serve or --status".to_string(),
            );
        }; // the if/else chain closes here; `let` follows it

        let a = Args {
            mode,
            ask_question: arg_opt(argv, "--ask").unwrap_or_default(),
            config: arg(argv, "--config", Some("/etc/night-audit/config.json")),
            state: arg(argv, "--state", Some("/var/lib/night-audit/state.json")),
            history: arg(argv, "--history", Some("/var/lib/night-audit/history")),
            journal: arg(argv, "--journal", Some("/var/lib/night-audit/journal")),
            reports: arg(argv, "--reports", Some("/var/lib/night-audit/reports")),
            progress: arg(
                argv,
                "--progress",
                Some("/var/lib/night-audit/progress.json"),
            ),
            token_file: arg(
                argv,
                "--token-file",
                Some("/run/secrets/status_dashboard_lan_token"),
            ),
            bind: arg(argv, "--bind", Some("0.0.0.0")),
            port: arg(argv, "--port", Some("8099")).parse().unwrap_or(8099),
            no_llm: flag(argv, "--no-llm"),
            force_llm: flag(argv, "--force-llm"),
            max_days: arg(argv, "--max-days", Some("14")).parse().unwrap_or(14),
            max_llm_calls: arg(argv, "--max-llm-calls", Some("1")).parse().unwrap_or(1),
            max_tokens: arg(argv, "--max-tokens", Some("3000"))
                .parse()
                .unwrap_or(3000),
            llm_timeout_s: arg(argv, "--llm-timeout", Some("15")).parse().unwrap_or(15),
            http_timeout_s: arg(argv, "--http-timeout", Some("3")).parse().unwrap_or(3),
            curl: arg(argv, "--curl", Some("curl")),
        };
        if mode == Mode::Ask && a.ask_question.is_empty() {
            return Err("--ask needs a question id (see --config)".to_string());
        }
        Ok(a)
    }

    /// Read the token file at start-up, and never print it (`AGENTS.md` rule 13). A missing file
    /// is an empty string, which authorises nothing — `common_service::token_matches` refuses an
    /// unset token rather than accepting one.
    pub fn token_now(&self) -> String {
        std::fs::read_to_string(&self.token_file).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_argv_is_a_missing_mode_not_help() {
        let err = Args::parse(&[]).unwrap_err();
        assert!(err.contains("one mode is required"), "{err}");
    }

    #[test]
    fn help_answers_without_a_mode() {
        let a = Args::parse(&["--help".to_string()]).unwrap();
        assert_eq!(a.mode, Mode::Config);
        // `--help` answers without a mode, so it has no port to report:
        assert_eq!(a.port, 0);
    }

    #[test]
    fn ask_needs_a_question_id() {
        let argv = vec!["--ask".to_string()];
        let err = Args::parse(&argv).unwrap_err();
        assert!(err.contains("question id"), "{err}");
    }

    #[test]
    fn no_llm_and_force_llm_are_flags_not_defaults() {
        let a = Args::parse(&["--pass".to_string(), "--no-llm".to_string()]).unwrap();
        assert!(a.no_llm);
        assert!(!a.force_llm);
    }
}
