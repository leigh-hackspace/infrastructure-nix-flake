//! The evidence reader: one question, one read, at the source that owns the fact.
//!
//! Four kinds of source, and the reader dispatches on the scheme (`config.rs` declares it per row):
//! a LAN socket via `common_http::get` (GET-only by construction, which refuses `https` by design),
//! a front-door `*.int` name via `common_llm::fetch` (the only TLS in this crate, in one place, with
//! the flag set that keeps a 502 body readable), a file this box's own module renders via
//! `std::fs::read_to_string`, and `self` — the one fact this crate can measure about itself, the age
//! of the pass that last wrote its state file.
//!
//! The comparison the row declares is **applied here**. A `cmp`/`threshold` pair that nothing
//! evaluates is decoration: the row would answer `ok` forever, and `common/check-warden-rules.nix`
//! refuses exactly that shape for the warden. So a row answers `ok` only when the value it read
//! satisfies the comparison it declared, and the state word says which of the four things happened:
//! answered and matched (`ok`), answered and not matched (`fail`), nobody answered (`quiet`), nothing
//! there to evaluate (`unknown`).

use crate::args::Args;
use crate::config::{Config, Question};
use crate::store::Finding;
use crate::util;
use common_http::Response;
use common_prom as prom;
// The TLS half goes through `common_llm::fetch`/`post`; no separate import needed here.

/// The resolver trait, so the test suite can run without dialling (`FakeHttp` below).
pub trait HttpResolver {
    fn get(&self, url: &str) -> Result<Response, String>;
}

/// The real resolver: `common_http::get`, GET-only, refusing `https` by design.
pub struct SystemHttp;

impl HttpResolver for SystemHttp {
    fn get(&self, url: &str) -> Result<Response, String> {
        common_http::get(url, &[])
    }
}

/// Fake resolvers for tests. `#[cfg(test)]` rather than production types: the binary must not carry a
/// resolver that answers canned numbers (`pass.rs`'s suite injects them through the trait).
#[cfg(test)]
pub struct FakeHttp;

#[cfg(test)]
impl HttpResolver for FakeHttp {
    fn get(&self, _url: &str) -> Result<Response, String> {
        Ok(Response {
            status: 200,
            body: "12.0".to_string(),
        })
    }
}

/// A fake exporter body: the shape a `/metrics` page actually is, with HELP/TYPE comments and a
/// series the row names.
#[cfg(test)]
pub struct ExportHttp;

#[cfg(test)]
impl HttpResolver for ExportHttp {
    fn get(&self, _url: &str) -> Result<Response, String> {
        Ok(Response {
            status: 200,
            body: "# HELP smartctl_device_temperature Temperature\n# TYPE smartctl_device_temperature gauge\nsmartctl_device_temperature{device=\"/dev/sda\",exp=\"150\"} 33\nnode_load1 4.2\n".to_string(),
        })
    }
}

#[cfg(test)]
pub struct QuietHttp;

#[cfg(test)]
impl HttpResolver for QuietHttp {
    fn get(&self, _url: &str) -> Result<Response, String> {
        Err("no answer within 3 s".to_string())
    }
}

/// Everything one question needs: the document, the previous pass, the resolver, and the clock.
/// No call counter here: the evidence half never dials the model, and the budget lives in `say.rs`.
pub struct Ctx<'a> {
    pub args: &'a Args,
    pub doc: &'a Config,
    pub prev: &'a crate::store::State,
    pub now: u64,
    pub resolver: &'a dyn HttpResolver,
}

/// The reader wrapper holding the timeouts the document declares.
pub struct Reader<'a> {
    pub ctx: &'a Ctx<'a>,
}

impl<'a> Reader<'a> {
    pub fn new(ctx: &'a Ctx<'a>) -> Reader<'a> {
        Reader { ctx }
    }

    /// What was asked and where from — the line a `quiet` finding needs, because a finding that
    /// names only a failure cannot be read as "this source, tonight".
    pub fn describe(&self, question: &Question) -> String {
        format!(
            "{} from {} ({} on {})",
            question.id, question.url, self.ctx.doc.hostname, self.ctx.args.http_timeout_s
        )
    }
}

/// The comparison the row declares, applied. `lt`/`eq`/`gt` against the row's own threshold: `ok`
/// when it holds, `fail` when it does not, and `unknown` when there is no value to compare — the
/// three are different facts and a page that prints one of them as another is the page lying.
pub fn judged(question: &Question, value: Option<f64>) -> String {
    match value {
        None => "unknown".to_string(),
        Some(v) => {
            let holds = match question.cmp.as_str() {
                "lt" => v < question.threshold,
                "eq" => v == question.threshold,
                "gt" => v > question.threshold,
                // `config.rs` refuses a `cmp` outside its three at load, so this arm is the loader's
                // answer, not a runtime guess.
                _ => false,
            };
            if holds {
                "ok".to_string()
            } else {
                "fail".to_string()
            }
        }
    }
}

/// One question, one answer, assembled from the read so the state word cannot disagree with the value.
pub fn ask(ctx: &Ctx, reader: &Reader, question: &Question) -> Finding {
    let (state, value, detail) = read(ctx, reader, question);
    Finding {
        question: question.id.clone(),
        severity: question.severity.clone(),
        model_severity: None, // kept apart from the severity the row declared
        state,
        value,
        baseline: None, // computed before tonight's line is appended (`pass.rs` owns the baseline)
        gate: question.gate,
        changed: false, // set by `pass.rs`, comparing against last night
        detail,
        source: question.url.clone(),
        unix: ctx.now,
    }
}

/// The read itself: (state word, value, detail).
fn read(ctx: &Ctx, reader: &Reader, question: &Question) -> (String, Option<f64>, String) {
    match question.scheme.as_str() {
        "http" => match ctx.resolver.get(&question.url) {
            Ok(r) if r.ok() => {
                if question.metric.is_empty() {
                    // No series named: the body is the fact itself, which is what a page that answers
                    // with one number gives you.
                    let value = r.body.trim().parse::<f64>().ok();
                    (judged(question, value), value, util::one_line(&r.body, 200))
                } else {
                    // A named series, matched by the labels the table declared (subset, not equality).
                    let samples = prom::parse(&r.body);
                    match prom::find(&samples, &question.metric, &question.labels) {
                        Some(s) => (
                            judged(question, Some(s.value)),
                            Some(s.value),
                            format!("{} = {}", question.metric, s.value),
                        ),
                        // Absent is not zero: a series the exporter never published is a different fact
                        // from a series that published 0, and the state word has to say which.
                        None => (
                            "quiet".to_string(),
                            None,
                            format!(
                                "{}: the exporter never published {}; absent is not zero",
                                question.id, question.metric
                            ),
                        ),
                    }
                }
            }
            // Answered, and answered badly: the status is the fact, and the body is the only thing
            // that says which upstream died.
            Ok(r) => ("fail".to_string(), None, format!("HTTP {}", r.status)),
            // Nobody answered. This is `quiet`, not `fail`: the difference is whether a device chose
            // not to speak or spoke and was wrong, and a page that collapses them cannot say which.
            Err(e) => (
                "quiet".to_string(),
                None,
                format!("{}: {}", reader.describe(question), e),
            ),
        },
        "file" => {
            // A file this box's own module renders. Not a network call, so a missing file is
            // `unknown`, not `quiet`: the failure is this box's, not a device that chose not to answer.
            let path = question
                .url
                .strip_prefix("file://")
                .unwrap_or(&question.url);
            match std::fs::read_to_string(path) {
                Ok(text) => {
                    // The fact a file row declares is its lines — a pin file with nine pinned hosts, a
                    // lease file with none — so the value is the count, not the byte length.
                    let value = text.lines().filter(|l| !l.trim().is_empty()).count() as f64;
                    (
                        judged(question, Some(value)),
                        Some(value),
                        util::one_line(path, 200),
                    )
                }
                Err(_) => ("unknown".to_string(), None, format!("{} missing", path)),
            }
        }
        "https" => {
            // A front-door `*.int` name: the only TLS in this crate, through curl via `common_llm`.
            // The fact is the answer code, so the value is the code and the row compares against it.
            let f = common_llm::fetch(
                ctx.args.curl.as_str(),
                &question.url,
                ctx.args.http_timeout_s,
            );
            let code = f.code.parse::<f64>().ok();
            (judged(question, code), code, util::one_line(&f.body, 200))
        }
        "self" => {
            // The one fact this crate can measure about itself: how long since the last pass wrote its
            // state. On a first night there is no previous pass, and that is `unknown` rather than an
            // age of "now" — an age computed from zero is a number the pass did not measure.
            if ctx.prev.generated_unix == 0 {
                ("unknown".to_string(), None, "no previous pass".to_string())
            } else {
                let age = ctx.now.saturating_sub(ctx.prev.generated_unix) as f64;
                (
                    judged(question, Some(age)),
                    Some(age),
                    format!("last pass {} s ago", ctx.prev.generated_unix),
                )
            }
        }
        _ => (
            "unknown".to_string(), // an arm with no case
            None,
            format!("scheme {} has no case", question.scheme),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Budget, Config};
    use crate::store::State;

    fn default_args() -> Args {
        Args {
            mode: crate::args::Mode::Ask,
            ask_question: "q".into(),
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
            http_timeout_s: 3,
            curl: "curl".into(),
        }
    }

    fn question(id: &str, scheme: &str, url: &str, cmp: &str, threshold: f64) -> Question {
        Question {
            id: id.to_string(),
            scheme: scheme.to_string(),
            url: url.to_string(),
            metric: String::new(),
            labels: std::collections::BTreeMap::new(),
            severity: "warn".to_string(),
            gate: true,
            cmp: cmp.to_string(),
            threshold,
            note: String::new(),
        }
    }

    fn doc(questions: Vec<Question>) -> Config {
        Config {
            version: 1,
            hostname: "services1".to_string(),
            agent_order: Vec::new(),
            bases: Vec::new(),
            model: String::new(),
            questions,
            budget: Budget {
                max_llm_calls: 1,
                max_tokens: 3000,
                prompt_version: String::new(),
                llm_timeout_s: 15,
                http_timeout_s: 3,
            },
        }
    }

    #[test]
    fn a_row_answers_ok_when_the_value_it_read_satisfies_the_comparison_it_declared() {
        // The comparison is not decoration. `FakeHttp` answers 12.0: below 24.0 for `lt`, so `ok`.
        let args = default_args();
        let d = doc(vec![question(
            "q",
            "http",
            "http://localhost:9100/metrics",
            "lt",
            24.0,
        )]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &FakeHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("q").unwrap());
        assert_eq!(f.state, "ok");
        assert_eq!(f.value, Some(12.0));
    }

    #[test]
    fn the_same_answer_above_its_threshold_is_fail_not_ok() {
        // One read, one comparison: the state word is the comparison's verdict, not the source's health.
        let args = default_args();
        let d = doc(vec![question(
            "q",
            "http",
            "http://localhost:9100/metrics",
            "lt",
            10.0,
        )]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &FakeHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("q").unwrap());
        assert_eq!(f.state, "fail", "12.0 is not below 10.0");
    }

    #[test]
    fn a_source_that_never_answers_is_quiet_not_fail() {
        // "Nobody answered" and "answered and was wrong" are different facts, and only the state word
        // can keep them apart. A connection failure is never stored as a measured zero.
        let args = default_args();
        let d = doc(vec![question(
            "q",
            "http",
            "http://localhost:9100/metrics",
            "lt",
            24.0,
        )]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &QuietHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("q").unwrap());
        assert_eq!(f.state, "quiet");
        assert_eq!(f.value, None, "a failure to answer is not a zero");
        assert!(
            f.detail.contains("q from"),
            "the finding names what it asked: {}",
            f.detail
        );
    }

    #[test]
    fn an_exporter_row_reads_the_series_the_table_named_not_the_whole_body() {
        // The body of a `/metrics` page is not one number, so a row names a series and the labels the
        // table declared. `node_load1` is 4.2 here; the row is about the disk.
        let args = default_args();
        let mut q = question(
            "disk/temp",
            "http",
            "http://localhost:9633/metrics",
            "lt",
            50.0,
        );
        q.metric = "smartctl_device_temperature".to_string();
        q.labels
            .insert("device".to_string(), "/dev/sda".to_string());
        let d = doc(vec![q]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &ExportHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("disk/temp").unwrap());
        assert_eq!(f.state, "ok");
        assert_eq!(f.value, Some(33.0));
        assert!(
            f.detail.contains("smartctl_device_temperature = 33"),
            "{f:?}"
        );
    }

    #[test]
    fn a_series_the_exporter_never_published_is_quiet_not_zero() {
        // Absent is not zero. A row that read a missing series as 0 would answer `ok` against a
        // `lt` threshold forever, on the one box whose disk stopped reporting.
        let args = default_args();
        let mut q = question(
            "disk/temp",
            "http",
            "http://localhost:9633/metrics",
            "lt",
            50.0,
        );
        q.metric = "smartctl_device_temperature".to_string();
        q.labels
            .insert("device".to_string(), "/dev/sdb".to_string());
        let d = doc(vec![q]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &ExportHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("disk/temp").unwrap());
        assert_eq!(f.state, "quiet");
        assert_eq!(f.value, None);
        assert!(f.detail.contains("absent is not zero"), "{f:?}");
    }

    #[test]
    fn a_missing_file_is_unknown_not_quiet() {
        // A missing file is this box's failure, not a device that chose not to answer.
        let args = default_args();
        let d = doc(vec![question(
            "pin",
            "file",
            "file:///etc/ssh/missing_known_hosts",
            "eq",
            9.0,
        )]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &FakeHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("pin").unwrap());
        assert_eq!(f.state, "unknown");
    }

    #[test]
    fn a_file_row_answers_with_the_lines_it_counted() {
        let args = default_args();
        let path = format!("/tmp/audit-file-{}", std::process::id());
        std::fs::write(&path, "a\nb\n\n").unwrap();
        // `read` takes the path out of the row's `url`, so the row names the file in the `file://` form.
        let d = doc(vec![question(
            "pin",
            "file",
            &format!("file://{path}"),
            "eq",
            2.0,
        )]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &FakeHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("pin").unwrap());
        assert_eq!(f.state, "ok", "three lines written, two of them counted");
        assert_eq!(f.value, Some(2.0));
    }

    #[test]
    fn an_unknown_scheme_is_an_arm_with_no_case() {
        let args = default_args();
        let d = doc(vec![question("odd", "gopher", "", "eq", 0.0)]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 0,
            resolver: &FakeHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("odd").unwrap());
        assert_eq!(f.state, "unknown");
        assert!(f.detail.contains("gopher"), "{f:?}");
    }

    #[test]
    fn the_self_row_says_there_was_no_previous_pass_rather_than_an_age_of_now() {
        // A first night has no previous pass, so the age is not a measurement: it is the absence of one,
        // and the pass prints `unknown` rather than the seconds since the epoch.
        let args = default_args();
        let d = doc(vec![question("self/passAgeS", "self", "", "lt", 90000.0)]);
        let prev = State::default();
        let ctx = Ctx {
            args: &args,
            doc: &d,
            prev: &prev,
            now: 1796472000,
            resolver: &FakeHttp,
        };
        let reader = Reader::new(&ctx);
        let f = ask(&ctx, &reader, d.find_question("self/passAgeS").unwrap());
        assert_eq!(f.state, "unknown");
        assert_eq!(f.detail, "no previous pass");

        // With a previous pass it is a measurement, and the comparison applies to it.
        let mut remembered = State::default();
        remembered.generated_unix = 1796472000 - 3600;
        let ctx2 = Ctx {
            args: &args,
            doc: &d,
            prev: &remembered,
            now: 1796472000,
            resolver: &FakeHttp,
        };
        let reader2 = Reader::new(&ctx2);
        let f2 = ask(&ctx2, &reader2, d.find_question("self/passAgeS").unwrap());
        assert_eq!(f2.state, "ok");
        assert_eq!(f2.value, Some(3600.0));
    }
}
