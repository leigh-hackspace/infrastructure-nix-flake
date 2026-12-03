//! The page: one table per family, red first, every fact with its provenance under it.
//!
//! Plain HTML from `common-rs/web`, not a wasm bundle — the same argument `crates/llm-hub`
//! makes: every number here is already learned at run time, so a bundle would add a build
//! step between a person and the answer, and the layout follows `crates/network-status`'s
//! discipline of putting the *source* line under the number so a reader can distrust one
//! figure without leaving the page. `crates/status-dashboard` and `crates/switch-gui`
//! have SPAs because they have something for a client to compute; this has a table.
//!
//! Ages are rendered from the state file's own `generated_unix` rather than the wall
//! clock at request time, so the page and a poller reading the same file describe the
//! same pass (`llm-hub`'s `page.rs` states the reason: a snapshot read an hour later is
//! not describing the same fleet). `ago` is the crate's only age formatter, and
//! `main.rs`'s journal line uses it too — two formatters would be two ways to describe
//! one age.

use crate::check::Family;
use crate::check::Row;
use crate::check::State;
use crate::state::Store;
use std::collections::BTreeMap;

/// Escape what the network said. Hostnames, PTR names and curl's error strings come off
/// a socket, and this page is served to people.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// "just now", "12 min", "3 h 5 min" — as of `now`, which is the pass's own clock.
pub fn ago(unix: u64, now: u64) -> String {
    if unix == 0 {
        return "never".to_string();
    }
    if unix > now {
        return "just now".to_string();
    }
    let secs = now - unix;
    if secs < 60 {
        return "just now".to_string();
    }
    let m = secs / 60;
    if m < 60 {
        return format!("{m} min");
    }
    let h = m / 60;
    if h < 24 {
        return format!("{h} h {} min", m % 60);
    }
    format!("{} d {} h", h / 24, h % 24)
}

pub(crate) fn render(state: Option<&Store>, served: &crate::serve::Served) -> String {
    let mut out = String::with_capacity(64 * 1024);
    out.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>census — the tables vs the wire</title>\n");
    // A 60 s meta refresh rather than JS: the pass is minutes long, and a page that
    // needs a bundle to re-read a file is a build step away from the answer.
    out.push_str("<meta http-equiv=\"refresh\" content=\"60\">\n<style>\n");
    out.push_str(CSS);
    out.push_str("</style>\n</head>\n<body>\n");

    let Some(store) = state else {
        out.push_str("<h1>census</h1>\n<p class=\"bad\">No pass yet. <code>census-probe.service</code> has not written ");
        out.push_str(&esc(&served.state_path));
        out.push_str(" — check <code>systemctl status census-probe.timer</code>.</p>\n</body>\n</html>\n");
        return out;
    };

    let now = store.generated_unix;
    let counts = store.counts();
    let n = |k: &str| counts.get(k).and_then(|j| j.as_u64()).unwrap_or(0);
    let fail = n("fail");
    let carried = n("carried");
    let unknown = n("unknown");

    out.push_str(&format!(
        "<h1>census <span class=\"host\">{}</span></h1>\n",
        esc(&store.hostname)
    ));
    out.push_str(&format!(
        "<p class=\"head\">{} facts about the network, asked {} ago over {} ms ({} this pass). \
         <span class=\"{}\">{} red</span> · {} grey · {} carried · <a href=\"/api/state\">json</a> \
         · <a href=\"/api/report\">report</a> · <a href=\"/api/history\">history</a> · <a href=\"/metrics\">metrics</a></p>\n",
        n("total"),
        ago(now, now),
        store.pass.duration_ms,
        store.pass.jobs_run,
        if fail > 0 { "bad" } else { "ok" },
        fail,
        unknown,
        carried,
    ));
    out.push_str(&format!(
        "<p class=\"declared\">Declared from <code>{}</code> — the router's own \
         <code>recordsHosts</code>/<code>intVhostHosts</code> rendering of \
         <code>common/hosts.nix</code>, <code>common/dns-records.nix</code>, \
         <code>common/vlans.nix</code>, <code>common/int-dns.nix</code>, \
         <code>common/front-door.nix</code> and <code>common/ssh-known-hosts.nix</code>. \
         <a href=\"/api/rows\">the rows file</a></p>\n",
        esc(&store.rows_path)
    ));
    out.push_str(LEGEND);

    // Group by family, in the enum's order, and within a family red first: the question
    // a reader arrives with is "is anything wrong", and a green row above a red one
    // makes them read the whole table to find out.
    let mut by_family: BTreeMap<u8, Vec<&Row>> = BTreeMap::new();
    for r in store.rows.values() {
        by_family
            .entry(family_order(r.family))
            .or_default()
            .push(r);
    }
    for rows in by_family.values() {
        if let Some(first) = rows.first() {
            out.push_str(&format!("<h2>{}</h2>\n", family_title(first.family)));
        }
        let mut sorted: Vec<&Row> = rows.clone();
        sorted.sort_by(|a, b| b.state.rank().cmp(&a.state.rank()).then(a.id.cmp(&b.id)));
        out.push_str("<table>\n<thead><tr><th>fact</th><th>declared</th><th>measured</th><th>age</th><th>why</th></tr></thead>\n<tbody>\n");
        for r in sorted {
            let cls = match r.state {
                State::Ok => "ok",
                State::Fail => "bad",
                State::Unknown => "unknown",
            };
            // The value's age, not the ask's: a carried row has to *look* carried.
            let carried_row = r.value_since_unix != 0 && r.value_since_unix < r.asked_unix;
            let age = if r.value_since_unix == 0 {
                "—".to_string()
            } else if carried_row {
                format!("carried {}", ago(r.value_since_unix, now))
            } else {
                ago(r.value_since_unix, now)
            };
            out.push_str(&format!(
                "<tr class=\"{cls}\"><td><b>{}</b><div class=\"src\">{}</div></td>\
                 <td class=\"mono\">{}</td><td class=\"mono\">{}</td><td class=\"age\">{}</td>\
                 <td class=\"why\">{}</td></tr>\n",
                esc(&r.subject),
                esc(&r.source),
                esc(&r.declared),
                esc(if r.measured.is_empty() { "—" } else { &r.measured }),
                esc(&age),
                esc(&r.evidence),
            ));
        }
        out.push_str("</tbody>\n</table>\n");
    }

    out.push_str(FOOTER);
    out.push_str("</body>\n</html>\n");
    out
}

fn family_order(f: Family) -> u8 {
    match f {
        Family::Rows => 0,
        Family::Dns => 1,
        Family::Ptr => 2,
        Family::V6 => 3,
        Family::Socket => 4,
        Family::Vhost => 5,
        Family::Cert => 6,
        Family::HostKey => 7,
    }
}

fn family_title(f: Family) -> &'static str {
    match f {
        Family::Rows => "What the rows file says about itself",
        Family::Dns => "A and AAAA — does the name answer with the address the table gives it",
        Family::Ptr => "PTR — does the address point back at the name",
        Family::V6 => "IPv6 ownership — is anybody home on the v6 address",
        Family::Socket => "Sockets — the name whose client dials a port, not a browser",
        Family::Vhost => "Front door — does the name answer the way its row says",
        Family::Cert => "Certificate — the leaf the door presents",
        Family::HostKey => "Host keys — the pinned key vs the key on the wire",
    }
}

const CSS: &str = r#"
:root { color-scheme: light dark; }
body { font: 15px/1.45 system-ui, sans-serif; margin: 1.2rem auto; max-width: 1400px; padding: 0 1rem; }
h1 { font-size: 1.4rem; margin-bottom: .2rem; }
h1 .host { color: #777; font-weight: 400; font-size: 1.1rem; }
h2 { font-size: 1rem; margin: 1.4rem 0 .3rem; color: #555; }
p.head, p.declared { font-size: .86rem; color: #444; margin: .2rem 0; }
p.declared code, td .src { font-size: .78rem; }
table { border-collapse: collapse; width: 100%; font-size: .88rem; }
th, td { text-align: left; padding: .3rem .45rem; border-bottom: 1px solid #ddd; vertical-align: top; }
th { font-size: .76rem; text-transform: uppercase; letter-spacing: .03em; color: #666; }
.mono { font-family: ui-monospace, monospace; font-size: .84rem; word-break: break-all; }
.src { color: #777; }
.age { white-space: nowrap; font-size: .8rem; color: #555; }
.why { font-size: .82rem; color: #444; }
tr.bad td { background: #fbe9e9; }
tr.unknown td { background: #f2f2f2; }
tr.ok td { background: transparent; }
.ok { color: #176917; } .bad { color: #a11; } .unknown { color: #666; }
.legend { font-size: .8rem; color: #555; margin: .4rem 0 1rem; }
.legend b { font-weight: 600; }
footer { margin-top: 2rem; font-size: .8rem; color: #666; border-top: 1px solid #ddd; padding-top: .5rem; }
footer code { background: #f4f4f4; padding: 0 .2rem; }
@media (prefers-color-scheme: dark) {
  th, td { border-color: #333; } tr.bad td { background: #3a1d1d; } tr.unknown td { background: #242424; }
  p.head, p.declared, .why, .age, h2, .legend, footer { color: #aaa; } h1 .host, .src { color: #888; }
  .ok { color: #6c6; } .bad { color: #e66; } footer code, .legend code { background: #242424; }
}
"#;

const LEGEND: &str = r#"<p class="legend">
<b>green</b> the answer matches the declaration ·
<b>red</b> the answer <em>contradicts</em> it — something replied and disagreed ·
<b>grey</b> nothing to compare: no reply, a truncated answer, a key never offered.
Grey is never an outage claim and never a verdict; red always names the reply.
</p>
"#;

const FOOTER: &str = r#"<footer>
<p>The declared side is the router's own rendering of the flake's tables, so a red
<code>dns/a/…</code> row means the box answering DNS is not running the evaluation this
box was built from, or DNS disagrees with its own hosts file. What a red row does and
does not mean is <code>crates/census/README.md</code>.</p>
<p><code>just census-status</code> prints the same numbers without a browser.
History is <code>/api/history</code> and <code>/var/lib/census/history-&lt;date&gt;.jsonl</code>.</p>
</footer>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_uses_the_pass_clock_and_never_goes_negative() {
        assert_eq!(ago(1_000, 1_000), "just now");
        assert_eq!(ago(1_010, 1_000), "just now", "a clock skew cannot read as a negative age");
        assert_eq!(ago(0, 1_000), "never", "a value that has never been measured");
        assert_eq!(ago(40, 99), "just now", "under a minute");
        assert_eq!(ago(40, 100), "1 min", "60 s is a minute, not \"just now\"");
        assert_eq!(ago(100, 700), "10 min");
        assert_eq!(ago(100, 4_000), "1 h 5 min");
        assert_eq!(ago(0, 200_000), "never");
        assert_eq!(ago(100, 100 + 90_000), "1 d 1 h");
    }

    #[test]
    fn esc_defends_against_a_name_that_is_html() {
        assert_eq!(esc("<b>&\"x"), "&lt;b&gt;&amp;&quot;x");
    }

    #[test]
    fn a_missing_state_file_renders_the_reason_and_not_a_blank_page() {
        let served = crate::serve::Served {
            state_path: "/var/lib/census/state.json".into(),
            rows_path: "/nix/store/x-rows.json".into(),
            history_dir: "/var/lib/census".into(),
        };
        let html = render(None, &served);
        assert!(html.contains("No pass yet"), "{html}");
        assert!(html.contains("/var/lib/census/state.json"), "{html}");
        assert!(html.contains("census-probe.timer"), "{html}");
    }

    #[test]
    fn a_carried_row_says_it_is_carried() {
        let mut store = Store::empty(1_000, "services4".into(), "/nix/store/x-rows.json".into(), 300);
        store.rows.insert(
            "dns/a/x".into(),
            Row {
                id: "dns/a/x".into(),
                family: Family::Dns,
                subject: "x.int.leighhack.org".into(),
                declared: "10.3.1.23".into(),
                measured: "10.3.1.23".into(),
                state: State::Ok,
                evidence: "no reply from 10.3.1.1".into(),
                source: "dns 10.3.1.1 A x.int.leighhack.org".into(),
                asked_unix: 1_000,
                value_since_unix: 400,
                error: Some("no reply".into()),
            },
        );
        let served = crate::serve::Served {
            state_path: "/var/lib/census/state.json".into(),
            rows_path: "/nix/store/x-rows.json".into(),
            history_dir: "/var/lib/census".into(),
        };
        let html = render(Some(&store), &served);
        assert!(html.contains("carried 10 min"), "{html}");
        assert!(html.contains("x.int.leighhack.org"), "{html}");
        assert!(html.contains("dns 10.3.1.1 A"), "the source line is on the row");
        assert!(html.contains("1 red") || html.contains(">0 red<"), "the header counts states");
    }
}
