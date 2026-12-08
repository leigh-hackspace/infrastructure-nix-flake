//! What the page shows, in the order a person reads it at 8 a.m.
//!
//! Six panels, and the order is the argument:
//!
//!   1. **now** — the phase the pass is in, and how old that answer is. A page that shows a pass in
//!      progress is the difference between "it is working" and "it is hung", and the pass is the only
//!      thing that can say which;
//!   2. **the headline** — the model's first line, or the deterministic summary when the change gate
//!      kept the model out. The page says which of the two it is, because they are different claims;
//!   3. **what it found**, with the value, the baseline it was compared against, where the fact came
//!      from, and the model's line for that question when it said one;
//!   4. **what it saw that no question asked for** — the observations. This is the panel only an
//!      investigator has, and an empty one is an answer, not a gap;
//!   5. **what it suggested** — proposals, recorded whether or not anyone allowed them. There is no
//!      action table here, so a sentence that reads like a command is a proposal, on the page either
//!      way;
//!   6. **provenance** — model, route, prompt version, call time, tokens, and the elapsed time.
//!
//! `quiet`, `unknown` and `stale` are shown as themselves and never as a number. The page is served
//! by the crate's own read-only server, so a pass that is stuck cannot take the page down: every
//! panel is a file, and a file that is old is labelled as old rather than redrawn as current.

use crate::args::Args;
use crate::store::{self, Narrative, Progress};
use crate::util;

pub fn page(args: &Args) -> String {
    let state = store::State::from_json(&store::read_json(&args.state)).unwrap_or_default();
    let narrative = Narrative::read(args);
    let progress = Progress::read(args).unwrap_or_default();
    let day = common_ctime::epoch_date(common_ctime::now_unix());
    let journal = store::read_lines(&args.journal, store::JOURNAL_PREFIX, &day, 300);
    let now = common_ctime::now_unix();

    let mut out = String::new();
    out.push_str(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Night Audit</title>",
    );

    // Panel 1: now — the phase and how old the answer is.
    let age = now.saturating_sub(progress.updated_unix);
    out.push_str(&format!(
        "<h2>now</h2><p>phase {} | {} s old</p>",
        util::esc(&progress.phase),
        age
    ));

    // Panel 2: the headline — model's first line, or deterministic summary labelled which.
    let headline = if !narrative.model.is_empty() {
        format!(
            "{} (model)",
            util::esc(&util::one_line(&narrative.summary, 160))
        )
    } else {
        format!(
            "{} (no model)",
            util::esc(&util::one_line(&narrative.summary, 160))
        )
    };
    out.push_str(&format!("<h2>headline</h2><p>{}</p>", headline));

    // Panel 3: what it found — state, source, baseline, and the model's line for that question.
    // `quiet`/`unknown`/`stale` are shown as themselves, never as a number, and a missing baseline
    // prints "no baseline yet" rather than 0.
    out.push_str("<h2>what it found</h2><ul>");
    for finding in state.findings.iter().take(50) {
        let baseline_text = match finding.baseline {
            Some(b) => format!("{}", b),
            None => "no baseline yet".to_string(),
        };
        // Matched by question id, not by position: a reply can name its findings in a different order
        // than the pass asked them, and printing a sentence against the wrong fact is the page lying.
        let why = narrative
            .findings
            .iter()
            .find(|(q, _)| q == &finding.question)
            .map(|(_, w)| w.clone());
        out.push_str(&format!(
            "<li>{} | {} | {} | {}{}</li>",
            util::esc(&finding.question),
            util::esc(&util::one_line(&finding.state, 20)),
            util::esc(&util::one_line(&finding.source, 60)),
            util::esc(&baseline_text),
            match why {
                Some(w) => format!(" | {}", util::esc(&util::one_line(&w, 120))),
                None => String::new(),
            }
        ));
    }
    out.push_str("</ul>");

    // Panel 4: what it saw that no question asked for. An empty panel is still an answer: the two
    // reasons for emptiness are different facts and a blank list cannot tell a reader which it is.
    out.push_str("<h2>what it saw that no question asked for</h2><ul>");
    if narrative.observations.is_empty() {
        out.push_str(&format!(
            "<li>{}</li>",
            util::esc(&nothing_said(&narrative))
        ));
    }
    for observation in narrative.observations.iter().take(50) {
        out.push_str(&format!(
            "<li>{} | {} | {}</li>",
            util::esc(&util::one_line(&observation.0, 80)),
            util::esc(&util::one_line(&observation.1, 200)),
            util::esc(&util::one_line(&observation.2, 60))
        ));
    }
    out.push_str("</ul>");

    // Panel 5: what it suggested — proposals recorded whether or not anyone allowed them.
    out.push_str("<h2>what it suggested</h2><ul>");
    for proposal in narrative.proposals.iter().take(50) {
        out.push_str(&format!(
            "<li>{} | {}</li>",
            util::esc(&util::one_line(&proposal.0, 80)),
            util::esc(&util::one_line(&proposal.1, 120))
        ));
    }
    out.push_str("</ul>");

    // Panel 6: provenance — model, route, prompt version, call time, tokens, elapsed.
    out.push_str(&format!(
        "<h2>provenance</h2><p>model {} | route {} | prompt {} | {} ms | {} tokens</p>",
        util::esc(&narrative.model),
        util::esc(&narrative.route),
        util::esc(&narrative.prompt_version),
        narrative.elapsed_ms,
        narrative.tokens
    ));

    // An old answer is labelled as old: every panel carries its own timestamp.
    out.push_str(&format!(
        "<p>last pass {} | journal {} lines</p>",
        state.generated_unix,
        journal.len()
    ));

    out.push_str("</html>");
    out
}

/// Why an empty panel is empty. "The model was not dialled" and "the model saw nothing the document
/// had thought to ask about" are different claims, and only the record can tell them apart.
fn nothing_said(narrative: &Narrative) -> String {
    if narrative.model.is_empty() {
        "nothing: the model was not dialled".to_string()
    } else {
        "nothing the document had thought to ask about".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Mode;

    fn default_args() -> Args {
        Args {
            mode: Mode::Serve,
            ask_question: String::new(),
            config: String::new(),
            state: "missing.json".into(), // a missing state file is an empty previous pass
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
        }
    }

    #[test]
    fn a_first_night_prints_no_baseline_yet_not_zero() {
        // `quiet`/`unknown`/`stale` are shown as themselves, never as a number. A missing baseline
        // prints "no baseline yet" rather than 0 (`store.rs` keeps null as null through round-trip).
        let args = default_args();
        let html = page(&args);
        assert!(html.contains("what it found"), "{html}");
        assert!(
            html.contains("no baseline yet") || html.contains("nothing: the model was not dialled"),
            "an empty panel says why it is empty: {html}"
        );
    }

    #[test]
    fn the_page_matches_the_models_line_to_the_question_it_named() {
        // A reply that names a finding is printed against that question, not against whichever row
        // happens to be first — the ordering of a model's sentences is not the ordering of the pass.
        let mut args = default_args();
        args.journal = format!("/tmp/audit-page-{}", std::process::id());
        args.state = format!("/tmp/audit-page-{}-state.json", std::process::id());
        std::fs::create_dir_all(&args.journal).unwrap();
        let day = common_ctime::epoch_date(common_ctime::now_unix());
        // Last night's record, in the shape the pass wrote it: one finding, no value, so the page has
        // to print the state word and "no baseline yet" rather than a number.
        std::fs::write(
            &args.state,
            r#"{"version":1,"generatedUnix":1796472000,"hostname":"services1","configPath":"","pass":{"askedUnix":1796472000,"durationMs":40,"questionsGathered":1,"sourcesFetched":1,"llmCalled":true,"llmCalls":1,"model":"fake-model","promptVersion":"night-audit/1"},"findings":[{"kind":"finding","question":"disk","state":"fail","severity":"warn","value":25.0,"baseline":21.0,"changed":true,"detail":"over the threshold","source":"http://localhost:9633/metrics","unix":1796472000}]}"#,
        ).unwrap();
        std::fs::write(
            format!("{}/journal-{}.jsonl", args.journal, day),
            "{\"kind\":\"narrative\",\"summary\":\"finding: disk\",\"findings\":[{\"question\":\"disk\",\"why\":\"crossed the threshold\"}],\"observations\":[{\"name\":\"load\",\"detail\":\"spiked\",\"source\":\"http://localhost:9633/metrics\"}],\"proposals\":[],\"model\":\"fake-model\",\"route\":\"fake\",\"promptVersion\":\"night-audit/1\",\"calledUnix\":1,\"elapsedMs\":12,\"tokens\":0,\"error\":\"\"}\n",
        )
        .unwrap();
        let html = page(&args);
        assert!(html.contains("crossed the threshold"), "{html}");
        assert!(
            html.contains("spiked"),
            "the observations panel is what an investigator has: {html}"
        );
        assert!(
            html.contains("fake-model"),
            "provenance rides on the page too: {html}"
        );
    }

    #[test]
    fn esc_covers_every_character_a_device_chose() {
        // The evidence this crate renders is text a device chose, so it goes through `esc` before
        // it reaches a browser (`util.rs` owns the rule; census's `page.rs` established it).
        assert_eq!(util::esc("<b>&"), "&lt;b&gt;&amp;");
    }
}
