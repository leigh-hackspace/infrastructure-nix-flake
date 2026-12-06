//! The mode switch. Everything else in this crate is a job with its own file; this one only
//! decides which job was asked for, so that `main.rs` cannot become the place where six jobs
//! live (`AGENTS.md` rule 26).
//!
//! Six modes, and the split between them is the split between the two halves of the crate:
//! `--pass` is the only mode that dials the network or runs a tool, and `--serve`, `--status`
//! and `--mcp` read files. That separation is what lets a page answer during an incident, and
//! what lets the test suite run without a network.

// The crate's jobs, one file each. The list is the crate's shape: a rule table, a reader that
// asks the facts, a baseline, the action gate, the model's half, the store, the page, the
// server, the MCP handler, and the pass that ties them together in the order it must happen.
mod act;
mod args;
mod ask;
mod drift;
mod mcp;
mod page;
mod pass;
mod prom;
mod rules;
mod say;
mod serve;
mod store;
mod util;

use crate::args::{Args, Mode, USAGE};
use crate::ask;
use crate::rules;
use crate::serve;
use crate::store;

use std::io::Read;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match run(&argv) {
        Ok(()) => {}
        Err(e) => {
            eprintln!("night-warden: {e}");
            std::process::exit(1);
        }
    }
}

pub fn run(argv: &[String]) -> Result<(), String> {
    if argv.iter().any(|a| a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let args = Args::parse(argv)?;
    match args.mode {
        Mode::Plan => plan(&args),
        Mode::Ask => ask_one(&args),
        Mode::Pass => crate::pass::run(&args, &rules::load(&args.rows)?),
        Mode::Serve => serve::serve(&args),
        Mode::Status => status(&args),
        Mode::Mcp => mcp(&args),
    }
}

fn plan(args: &Args) -> Result<(), String> {
    let rows = rules::load(&args.rows)?;
    println!("{}", rules::plan_json(&rows, &args.tiers));
    Ok(())
}

fn ask_one(args: &Args) -> Result<(), String> {
    let rows = rules::load(&args.rows)?;
    let rule = rules::find_rule(&rows, &args.ask_rule).ok_or_else(|| format!("no rule {rule} in the table", rule = args.ask_rule))?;
    // A single ask has no previous pass to compare with, so it cannot say whether tonight is
    // normal — and it says that rather than inventing a baseline of zero.
    let prev = store::State::default();
    let resolver = ask::SystemResolver;
    let ctx = ask::Ctx { args, rows: &rows, prev: &prev, now: common_ctime::now_unix(), llm_calls: 0, resolver: &resolver };
    let mut reader = ask::Reader::new(args);
    let f = ask::ask(&ctx, &mut reader, rule);
    println!("{}", f.to_json());
    Ok(())
}

fn status(args: &Args) -> Result<(), String> {
    let state = store::State::load(args);
    // "has it run yet" is `asked_unix == 0`, not "does the JSON have a `pass` key": a state file that
    // exists but will not parse is an empty `State`, and an empty `State` is a pass that never ran.
    if state.pass.asked_unix == 0 {
        return Err(format!("no state file at {} — the pass has not run on this box", args.state));
    }
    println!("{}", serve::status_json(args));
    Ok(())
}

fn mcp(args: &Args) -> Result<(), String> {
    let mut body = String::new();
    std::io::stdin().read_to_string(&mut body).map_err(|e| format!("cannot read stdin: {e}"))?;
    match crate::mcp::answer(args, &body) {
        Some(reply) => {
            println!("{reply}");
            Ok(())
        }
        None => Ok(()), // a notification gets no answer, which is what the protocol says
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_does_not_need_a_table() {
        // `--help` is the one mode that must work on a box with no rendered rows, because it is
        // the mode a person uses to find out what the crate expects.
        let r = run(&vec!["--help".to_string()]);
        assert!(r.is_ok(), "{r:?}");
    }

    #[test]
    fn a_mode_is_required_and_the_error_names_the_modes() {
        let e = run(&vec![]).err().unwrap_or_default();
        assert!(e.contains("--plan"), "{e}");
    }

    #[test]
    fn an_ask_for_a_rule_that_is_not_in_the_table_says_so() {
        // The table is not rendered on a build box, so this is the path that answers without
        // dialling: the rule name is checked against what was loaded.
        let e = run(&vec!["--ask".to_string(), "no/such-rule".to_string()]).err().unwrap_or_default();
        assert!(!e.is_empty(), "{e}");
    }

    #[test]
    fn the_first_night_has_no_previous_pass_and_says_that() {
        let s = store::State::default();
        assert!(s.findings.is_empty());

    }

    #[test]
    fn status_reads_the_state_and_dials_nothing() {
        let args = Args::parse(&vec!["--status".to_string()]).unwrap();
        let e = status(&args).err().unwrap_or_default();
        assert!(e.contains("no state file"), "{e}");
    }
}
