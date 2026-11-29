//! The Servers tab: what the router knows about the servers it runs, and the
//! honest answer to "which of them are up".
//!
//! The design is `docs/ups-and-fleet-shutdown.md` §8, and the verdicts are the
//! backend's (`servers.rs`) — this panel translates them and lays the evidence
//! out beside them, because §8's first rule is that a verdict alone gets this
//! wrong exactly when it matters: the 2026-11-28 outage left every lease in the
//! file live and every hop out of the router failing, so an "all servers down"
//! page would have been a lie told by a working dashboard. Hence the columns:
//! the dial it tried (named, per row), the contact age, the lease handout, and
//! the verdict beside them rather than in place of them.
//!
//! The second rule is a fact about the page rather than a nicety: **there is no
//! button here.** The UPS block is a statement about this box's own load, and
//! the one thing a restart control on this page could reach is the box serving
//! the page — the state side belongs to each box's own status dashboard, which
//! the row links to rather than re-invents. `ups.rs` stays a read-only panel for
//! the same reason.

use dioxus::prelude::*;

use crate::api::{ServerRow, ServersResponse};
use crate::format::fmt_dur;
use crate::state::Store;

/// The verdict's colour, from the same six names the backend renders.
///
/// The tones are this sheet's pill vocabulary (`pill good|bad|warn`, the same
/// four `app.rs` hands the header pill) and not a new one: `.pill` and its
/// variants already exist, and the suite's stylesheet guard fails a class the
/// sheet has no rule for.
///
/// `answered` is the only green: it is the only one that means *running*.
/// `seen` and `quiet` are amber — something is there, nothing has answered.
/// `unreachable` and `dark` are red, and they mean different reds: the first
/// says the router is the broken part. `unknown` gets the plain pill: no tone
/// is what "I have no evidence" looks like, and colouring it red would be a
/// guess.
fn verdict_tone(v: &str) -> &'static str {
    match v {
        "answered" => "good",
        "seen" | "quiet" => "warn",
        "unreachable" | "dark" => "bad",
        _ => "",
    }
}

/// What each verdict means in one sentence, as the cell's tooltip.
///
/// A cell that says `dark` must not leave the operator to guess whether it
/// means "off" or "nobody asked", and the distinction is the whole design.
fn verdict_why(v: &str) -> &'static str {
    match v {
        "answered" => "its own status dashboard replied — the one verdict that means running",
        "seen" => "traffic crossed in the window, but nothing answered the dial",
        "unreachable" => "this router has no route to it — not evidence about the box",
        "dark" => "abandoned lease, no traffic, no dial answered",
        "quiet" => "a lease inside its renewal window, nothing heard",
        "unknown" => "no lease, no traffic, no dial: not distinguishable from switched off",
        _ => "a verdict this page does not know — the backend is newer than the bundle",
    }
}

/// The lease as the router's file has it. `dim` is a separate answer from "no
/// lease": the address is leased, but outside every block the router was told
/// about, so its age is not knowable here (`leases.rs`'s `Blocks`).
fn lease_left(s: &ServerRow) -> String {
    match &s.lease {
        Some(l) if !l.known => "dim".to_string(),
        Some(l) if l.left < 0 => format!("lapsed {}", fmt_dur(Some(-l.left))),
        Some(l) => fmt_dur(Some(l.left)),
        None => "no lease".to_string(),
    }
}

/// The handout age, or why it is not knowable — a dash would read as zero and
/// "no lease", both of which are claims this row cannot make.
fn handout_str(s: &ServerRow, now: i64) -> String {
    match &s.lease {
        Some(l) => match l.handout {
            Some(h) => format!("{} ago", fmt_dur(Some(now.saturating_sub(h)))),
            None => "not in a block".to_string(),
        },
        None => "no lease".to_string(),
    }
}

fn contact_str(s: &ServerRow, _now: i64) -> String {
    match &s.traffic {
        Some(t) => format!("{} ago", fmt_dur(Some(t.age))),
        None => "never".to_string(),
    }
}

/// The dial cell: what was asked, and what came back.
///
/// Two lines, deliberately: the answer and the address it was answered at. The
/// URL is printed even when the dial failed, because the useful question during
/// an outage is *from where* the failure was measured. No URL at all means no
/// dial was made — the port is off, or the router has no route to ask for — and
/// showing one as though it had been tried is the lie §8 forbids.
fn dial_cell(s: &ServerRow) -> Element {
    // Computed outside the `rsx!`: a nested string literal inside a Dioxus text
    // node is a parse error, and the fallback sentence belongs in Rust anyway.
    let outcome = if !s.dial.attempted {
        "not dialed".to_string()
    } else if s.dial.ok {
        "200 OK".to_string()
    } else if let Some(c) = s.dial.http_status {
        format!("HTTP {c}")
    } else {
        s.dial.error.as_deref().unwrap_or("no answer").to_string()
    };
    let tone = match (s.dial.attempted, s.dial.ok) {
        (false, _) => "",
        (_, true) => "dial-good",
        (_, false) => "dial-bad",
    };
    rsx! {
        div {
            class: "dial",
            span { class: "dial-verb {tone}", "{outcome}" }
            if let Some(u) = &s.status_url {
                // A link, not a bare string: the dashboard on the other end has
                // the restart verb this page deliberately does not.
                a { class: "dial-url", href: "{u}", target: "_blank", "{u}" }
            }
        }
    }
}

#[component]
pub fn ServersPanel(store: Store) -> Element {
    let servers_ref = store.servers.read();
    let err_ref = store.servers_err.read();
    let err = err_ref.clone();
    let data = servers_ref.clone();
    let now = data.as_ref().map(|d| d.now).unwrap_or(0);

    let Some(d) = data else {
        return rsx! {
            section {
                class: "card wide",
                h2 { "Servers" }
                p {
                    class: "muted",
                    if let Some(e) = err {
                        "No answer from /api/servers yet: {e}"
                    } else {
                        "Waiting for the first answer from /api/servers…"
                    }
                }
            }
        };
    };

    rsx! {
        section {
            class: "card wide",
            h2 { "Servers" }
            if let Some(e) = err {
                div { class: "panel-error", "Last attempt failed: {e}" }
            }
            p {
                class: "muted",
                "Four channels, none of which is \"alive\": the lease this router holds, traffic it saw in the window, a bounded dial of each box's own status dashboard, and the UPS. The verdict is the summary; the columns are the reading."
            }
            table {
                class: "conn",
                thead {
                    tr {
                        th { "Server" }
                        th { "Address" }
                        th { "Verdict" }
                        th { "Dial" }
                        th { class: "num", "Lease left" }
                        th { class: "num", "Handout" }
                        th { class: "num", "Contact" }
                    }
                }
                tbody {
                    if d.servers.is_empty() {
                        tr {
                            td {
                                class: "muted empty",
                                colspan: "7",
                                "No servers are configured — the backend has no --servers list, which is a different fact from \"none of them are up\"."
                            }
                        }
                    }
                    for s in d.servers.iter() {
                        tr {
                            td {
                                div { "{s.name}" }
                                if let Some(l) = &s.lease {
                                    if !l.name.is_empty() && l.name != s.name {
                                        // The lease's own hostname, when it
                                        // disagrees with the flake's name for the
                                        // address. Two different claims, both on
                                        // the row: dnsmasq records what the client
                                        // called itself, `common/hosts.nix` is what
                                        // the flake calls it.
                                        div { class: "muted lease-name", "{l.name}" }
                                    }
                                }
                            }
                            td { class: "muted mono", "{s.ip}" }
                            td {
                                span {
                                    class: "pill {verdict_tone(&s.verdict)}",
                                    title: "{verdict_why(&s.verdict)}",
                                    "{s.verdict}"
                                }
                            }
                            td { {dial_cell(s)} }
                            td { class: "num muted", "{lease_left(s)}" }
                            td { class: "num muted", "{handout_str(s, now)}" }
                            td { class: "num muted", "{contact_str(s, now)}" }
                        }
                    }
                }
            }
            p {
                class: "muted",
                "`unreachable` is read before `dark`, so a router that lost its own route does not report every server dead; a box with no lease and no traffic is not distinguishable from switched off and says `unknown`."
            }
            p {
                class: "muted",
                "A refused dial is this router's own measurement, not a dead box: `common/status-dashboard.nix` binds `:8088` to loopback unless a machine opens it, so on those rows nothing is listening at that address whether or not the box is fine — which is why the verdict needs the lease and the window beside it. `docs/ups-and-fleet-shutdown.md` §8 names the two targets that answer today."
            }
        }

        section {
            class: "card wide",
            h2 { "UPS — this box, not any server" }
            {ups_block(&d)}
            p {
                class: "muted",
                "The UPS proves a fact about the router's own load and runtime; it is never a server's verdict. There is no power or fleet control here: the one box a button on this page could reach is the box serving it. Each box's own dashboard, linked from the row, is where a restart belongs."
            }
        }
    }
}

/// The UPS strip — one line, and not a column per server, because §8's second
/// rule is that the UPS is a fact about this box only.
fn ups_block(d: &ServersResponse) -> Element {
    let u = &d.ups;
    let timers = u.upssched_running.unwrap_or(0);
    // OB on the NUT status line means on-battery: the countdown is live. Every
    // other flag (`OL`, `LB`, …) is printed verbatim rather than interpreted —
    // this page is not the place to decide what NUT's grammar means, and
    // `machines/gw/ups.nix` already has the one flag that must never be
    // printed (`upFlag = 99`).
    let on_battery = u.status.as_deref().is_some_and(|s| s.contains("OB"));
    // Same reason as `dial_cell`: these are computed, not interpolated.
    let status = u.status.as_deref().unwrap_or("no answer").to_string();
    let status_tone = if on_battery { "bad" } else { "" };
    let timers_word = if timers == 1 { "timer" } else { "timers" };
    let kill_word = if u.killpower {
        "killpower armed"
    } else {
        "killpower not armed"
    };
    let kill_tone = if u.killpower { "killpower" } else { "muted" };
    rsx! {
        div {
            class: "ups-line",
            span { class: "ups-name", "{u.name}" }
            span {
                class: "pill {status_tone}",
                title: "the status line `upsc` gives, verbatim",
                "{status}"
            }
            if let Some(c) = u.charge_pct {
                span { class: "muted", "{c}% charge" }
            }
            span {
                class: "muted",
                title: "upssched timers alive: these are the countdowns that will force this box off",
                "{timers} {timers_word} running"
            }
            span {
                class: "ups-kill {kill_tone}",
                title: "/run/killpower — NUT has decided to drop the load",
                "{kill_word}"
            }
        }
        if let Some(e) = &u.error {
            div { class: "panel-error", "{e}" }
        }
    }
}
