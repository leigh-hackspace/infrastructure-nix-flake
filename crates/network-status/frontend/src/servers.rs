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
//! The second rule is a fact about the page rather than a nicety: **no power,
//! restart or fleet control lives here.** The UPS block is a statement about this
//! box's own load, and the one thing a restart control on this page could reach is
//! the box serving the page — the state side belongs to each box's own status
//! dashboard, which the row links to rather than re-invents. `ups.rs` stays a
//! read-only panel for the same reason.
//!
//! The one button a row does carry is `Wake`, and §8's reasoning is what separates
//! the two: `load`/`poweroff` are NUT's VITAL instant commands and the UPS carries
//! this box's own load, so a power verb here can take the router down — while a
//! magic packet is one unprivileged UDP datagram that cannot touch this box's
//! power, or a running box's state at all. `src/wake.rs` owns who may send it,
//! from which MAC and to which address; this panel only offers the press and
//! prints the answer, including the reason a row has no button at all.

use dioxus::prelude::*;

use crate::api::{post_wake, HealthBlock, ServerRow, ServersResponse};
use crate::chart::{canvas, sparkline_h, Plot};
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

/// The health tone's colour. The list is the backend's and closed
/// (ok/warn/unreadable/no-route/off/pending), and this column is **amber-only**:
/// `warn` is the sheet's `--warn`, `ok` is the only other colour it borrows, and
/// red never appears here — red in this table belongs to the reachability
/// verdict, which answers a different question.
fn health_tone(t: &str) -> &'static str {
    match t {
        "ok" => "good",
        "warn" => "warn",
        _ => "",
    }
}

/// What each health tone means in one sentence, as the cell's tooltip — the same
/// habit as the verdict cell: a cell that says `unreadable` must not leave the
/// operator to guess whether it means "off" or "not scraped".
fn health_why(h: &HealthBlock) -> String {
    let base = match h.tone.as_str() {
        "ok" => "load and RAM both within the fleet's thresholds",
        "warn" => "load over the factor, or RAM available under the floor",
        "unreadable" => "the exporter gave no usable answer — not evidence about the box",
        "pending" => "no reading from this box yet",
        "no-route" => "this router has no route to it — not evidence about the box",
        "off" => "the health channel is switched off on the backend",
        _ => "a tone this page does not know — the backend is newer than the bundle",
    };
    match &h.error {
        Some(e) => format!("{base}: {e}"),
        None => base.to_string(),
    }
}

/// The two numbers, or dashes. A dash here is "no reading", never zero:
/// absence is never a measured zero, and the two read very differently in a
/// table an operator scans for the bad row.
fn health_numbers(h: &HealthBlock) -> String {
    let load = match h.load5 {
        Some(l) => format!("load {l:.2}"),
        None => "load –".to_string(),
    };
    let cpus = match h.ncpu {
        Some(n) => format!(" / {n} CPUs"),
        None => String::new(),
    };
    let mem = match h.avail_pct {
        Some(p) => format!("· {}% RAM free", p.round() as i64),
        None => "· RAM –".to_string(),
    };
    format!("{load}{cpus} {mem}")
}

/// One row's health sparkline: the load5 series or the RAM-available series,
/// drawn from the store's change-only history (`state.rs`'s `poll_servers` —
/// a point is pushed only when the number moved, so the window shows movement
/// and not the backend cache's refresh cadence).
#[component]
fn HealthSpark(store: Store, name: String, field: &'static str) -> Element {
    let mut mounted = use_signal(|| false);
    let id = format!("health-spark-{name}-{field}");
    let id_for_effect = id.clone();

    use_effect(move || {
        if !*mounted.read() {
            return;
        }
        // The same two reads every draw effect makes: a resize invalidates the
        // picture, and a canvas in a hidden tabpanel has no width.
        store.redraw.read();
        store.tab.read();
        let hist = store.health_hist.read();
        let Some(series) = hist.get(&name) else {
            return;
        };
        let data: &[Option<f64>] = if field == "load" { &series.load } else { &series.mem };
        let Some(el) = canvas(&id_for_effect) else {
            return;
        };
        // Amber for load (the sheet's `--warn`, the tone this column judges
        // with), teal for memory (the sheet's `--up`): two questions, two
        // colours, no charting library — the same hand-rolled polyline as the
        // rest of the page.
        let color = if field == "load" { "#f1c40f" } else { "#2dd4bf" };
        sparkline_h(&el, &[Plot::new(data, color)], crate::state::HEALTH_PTS, 20.0);
    });

    rsx! {
        canvas {
            id: "{id}",
            class: "health-spark",
            style: "height:20px",
            onmounted: move |_| mounted.set(true),
        }
    }
}

/// The health cell: the tone, the two numbers, the kept-reading age when the
/// page is serving an earlier window (rule 31), and the two sparklines.
fn health_cell(s: &ServerRow, store: Store) -> Element {
    let Some(h) = &s.health else {
        // The channel is off: "not asked", printed as such.
        return rsx! { span { class: "health-off muted", "off" } };
    };
    let why = health_why(h);
    let numbers = health_numbers(h);
    let name = s.name.clone();
    let kept = if h.kept {
        Some(format!("kept, {} ago", fmt_dur(Some(h.age))))
    } else {
        None
    };
    rsx! {
        div {
            class: "health",
            span {
                class: "pill {health_tone(&h.tone)}",
                title: "{why}",
                "{h.tone}"
            }
            div { class: "health-num", "{numbers}" }
            if let Some(text) = kept {
                div { class: "health-kept muted", "{text}" }
            }
            HealthSpark { store: store, name: name.clone(), field: "load" }
            HealthSpark { store: store, name: name, field: "mem" }
        }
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

/// The wake cell: the button, or the reason there is not one.
///
/// Three states, and the third is the one that matters most, because it is the
/// only way an operator learns the flake has no reservation for a box: a row
/// whose `--wake` pair is missing, or whose address no `--vlan` prefix covers,
/// prints the backend's own sentence rather than a blank cell or a dead button.
/// The `mac`/`dest` under the button are the packet's receipt in advance — the
/// same two strings the journal prints when it is pressed.
///
/// The button is disabled while a press is in flight and for as long as the row
/// is the one being sent, so a double-click cannot queue two POSTs; the backend's
/// own `--wake-min-interval` is the second brake, and its 429 text is what shows
/// up in the cell, not a page-side countdown the two could disagree with.
fn wake_cell(
    s: &ServerRow,
    mut pending: Signal<Option<String>>,
    mut msg: Signal<Option<(String, String)>>,
) -> Element {
    let name = s.name.clone();
    let is_pending = pending.read().as_deref() == Some(name.as_str());
    let shown = msg
        .read()
        .as_ref()
        .filter(|(m_name, _)| *m_name == name)
        .map(|(_, text)| text.clone());
    let button = if s.wake.offered {
        let label = if is_pending { "Waking…" } else { "Wake" };
        let mac = s.wake.mac.clone().unwrap_or_default();
        let dest = s.wake.dest.clone().unwrap_or_default();
        let title = format!("send a Wake-on-LAN magic packet to {mac} on the broadcast of {dest}");
        let onclick = {
            let name = name.clone();
            move |_| {
                let name = name.clone();
                spawn(async move {
                    pending.set(Some(name.clone()));
                    let text = match post_wake(&name).await {
                        Ok(ack) => format!("sent to {}", ack.dest),
                        Err(e) => e,
                    };
                    msg.set(Some((name.clone(), text)));
                    pending.set(None);
                });
            }
        };
        rsx! {
            div {
                class: "wake-row",
                button { class: "wake-btn", disabled: is_pending, title, onclick, "{label}" }
                span { class: "wake-target muted", "{mac}" }
            }
        }
    } else {
        // No button, and the reason in words: which fact is missing, and where it
        // would be added.
        let why = s
            .wake
            .reason
            .clone()
            .unwrap_or_else(|| "no wake row".to_string());
        rsx! {
            span { class: "wake-none muted", title: "{why}", "{why}" }
        }
    };
    rsx! {
        div {
            class: "wake",
            {button}
            if let Some(text) = shown {
                div { class: "wake-msg", "{text}" }
            }
        }
    }
}

#[component]
pub fn ServersPanel(store: Store) -> Element {
    // Which row has a POST in flight, and the last answer each row got.  Both are
    // local to the panel: the poll replaces the data every 5 s, and a wake's receipt
    // is not something the backend re-reports, so it lives here for as long as the
    // tab is mounted.  Declared before the reads below because a hook must run on
    // every render, including the `None` one — and `use_signal` is already a hook,
    // so it is called at the top, never inside another hook (trap 1 of
    // `docs/component-library.md`).
    let pending = use_signal(|| Option::<String>::None);
    let msg = use_signal(|| Option::<(String, String)>::None);

    // The borrow the other panels use, not a clone: `ServersResponse` holds a row per
    // server and copying all of it on every render is work the render never reads.
    // The borrow lives for this render only; the poll's `set` runs between renders.
    let data_ref = store.servers.read();
    let data = &*data_ref;
    let err_ref = store.servers_err.read();
    let err = &*err_ref;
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
                "Five channels, none of which is \"alive\": the lease this router holds, traffic it saw in the window, a bounded dial of each box's own status dashboard, the box's own exporter for load and RAM, and the UPS. The verdict is the summary; the columns are the reading."
            }
            p {
                class: "muted",
                "Health is each box's own node_exporter on :9100 — the same socket the alert board scrapes and the same thresholds it judges by (common/health-thresholds.nix) — cached for --health-refresh seconds and re-read behind the page. A reading from an earlier window is kept and says so (rule 31); `unreadable` and `no-route` are this router's measurements, not evidence about the box; and the column is amber-only, because red here belongs to the verdict beside it."
            }
            // The scroll wrapper the other tabs use (`.conn-scroll`): between the
            // stacking breakpoint and full width nine columns get tight, and the
            // table should scroll in its own container rather than push the page.
            div {
                class: "conn-scroll",
                table {
                    class: "conn stack",
                    thead {
                        tr {
                            th { "Server" }
                            th { "Address" }
                            th { "Verdict" }
                            th { "Health" }
                            th { "Dial" }
                            th { class: "num", "Lease left" }
                            th { class: "num", "Handout" }
                            th { class: "num", "Contact" }
                            th { "Wake" }
                        }
                    }
                    tbody {
                        if d.servers.is_empty() {
                            tr {
                                td {
                                    class: "muted empty",
                                    colspan: "9",
                                    "No servers are configured — the backend has no --servers list, which is a different fact from \"none of them are up\"."
                                }
                            }
                        }
                        for s in d.servers.iter() {
                            // Keyed on the server's name: the row carries the wake state's
                            // canvas and pending flag, so its identity has to survive a
                            // reorder rather than be re-bound by position.
                            tr {
                                key: "{s.name}",
                                // `data-col` is the mobile stacking's label (the sheet's
                                // `@media` block restacks each row into a card and names
                                // every cell from this attribute, rather than an
                                // `nth-child` a column reorder would silently break).
                                td {
                                    "data-col": "Server",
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
                                td { class: "muted mono", "data-col": "Address", "{s.ip}" }
                                td {
                                    "data-col": "Verdict",
                                    span {
                                        class: "pill {verdict_tone(&s.verdict)}",
                                        title: "{verdict_why(&s.verdict)}",
                                        "{s.verdict}"
                                    }
                                }
                                td { "data-col": "Health", {health_cell(s, store)} }
                                td { "data-col": "Dial", {dial_cell(s)} }
                                td { class: "num muted", "data-col": "Lease left", "{lease_left(s)}" }
                                td { class: "num muted", "data-col": "Handout", "{handout_str(s, now)}" }
                                td { class: "num muted", "data-col": "Contact", "{contact_str(s, now)}" }
                                td { "data-col": "Wake", {wake_cell(s, pending, msg)} }
                            }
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
                "`Wake` sends a magic packet from this router to the MAC its reservation gives it, on the directed broadcast of the `--vlan` block the address falls in — the flake's `common/dns-records.nix`, not the lease file, because a box switched off for a day has no lease row left to read a MAC out of and that is the box the button is for. There is no power, restart or fleet control here: the UPS carries this box's own load, and each box's own dashboard, linked from the row, is where a restart belongs."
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
                "The UPS proves a fact about the router's own load and runtime; it is never a server's verdict. There is no power or fleet control here: the one box a *power* button on this page could reach is the box serving it. Each box's own dashboard, linked from the row, is where a restart belongs."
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
