//! The mode switch. Everything else in this crate is a job with its own file; this one only
//! decides which job was asked for, so that `main.rs` cannot become the place where five jobs
//! live (`AGENTS.md` rule 26).
//!
//! Five modes, and the split between them is the split between the two halves of the crate:
//! `--config` prints the document the module rendered, `--ask` reads one question without
//! writing, `--pass` is the only mode that dials or writes, and `--serve`/`--status` read files.
//! That separation is what lets a page answer during an incident, and what lets the test suite
//! run without a network.

// The crate's jobs, one file each. The list is the crate's shape: a config document, an evidence
// reader that asks the facts, a baseline, the change gate, the model's half, the store, the page,
// the server, and the pass that ties them together in the order it must happen.
mod args;
mod config;
mod evidence;
mod page;
mod pass;
mod say;
mod serve;
mod store;
mod util;

use crate::args::{Args, Mode};
use common_json as json;
// No `std::io::Read` import here: this file only switches modes, it does not read streams.

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match run(&argv) {
        Ok(_) => {}
        Err(e) => {
            eprintln!("night-audit: {}", e);
            std::process::exit(1);
        }
    }
}

pub fn run(argv: &[String]) -> Result<(), String> {
    if argv.iter().any(|a| a == "--help") {
        println!("{}", crate::args::USAGE);
        return Ok(());
    }
    let args = Args::parse(argv)?;
    match args.mode {
        Mode::Config => config_doc(&args),
        Mode::Ask => ask_one(&args),
        Mode::Pass => {
            // The config document comes from `config::Config`'s impl block:
            let doc = config::Config::load(&args)?;
            // Production passes the concrete types implementing the traits, not trait objects:
            // `SystemHttp`/`SystemLlm` dial for real; the suite injects fakes elsewhere.
            pass::run::<evidence::SystemHttp, say::SystemLlm>(
                &args,
                &doc,
                &evidence::SystemHttp,
                &say::SystemLlm,
            )
        }
        Mode::Serve => serve::serve(&args),
        Mode::Status => status(&args),
    }
}

fn config_doc(args: &Args) -> Result<(), String> {
    // The config document comes from `config::Config`'s impl block, not a separate import here:
    let doc = config::Config::load(args)?;
    println!("{}", json::emit(&doc.to_json(), 0));
    Ok(())
}

fn ask_one(args: &Args) -> Result<(), String> {
    // The config document and the question lookup both come from `config::Config`'s impl block:
    let doc = config::Config::load(args)?;
    let question = doc
        .find_question(&args.ask_question)
        .ok_or_else(|| format!("no question {} in the document", args.ask_question))?;
    // A single ask has no previous pass to compare with, so it cannot say whether tonight is
    // normal — and it says that rather than inventing a baseline of zero.
    let prev = store::State::default();
    let resolver = evidence::SystemHttp;
    // The context holds references, not owned copies, so `args`/`doc`/`prev`/`resolver` are
    // borrowed rather than moved:
    let ctx = evidence::Ctx {
        args,
        doc: &doc,
        prev: &prev,
        now: common_ctime::now_unix(),
        resolver: &resolver,
    };
    let reader = evidence::Reader::new(&ctx);
    let finding = evidence::ask(&ctx, &reader, question);
    println!("{}", json::emit(&finding.to_json(), 0));
    Ok(())
}

fn status(args: &Args) -> Result<(), String> {
    let state = store::State::load(args);
    println!("{}", json::emit(&state.to_json(), 0));
    Ok(())
}
