//! The Uplink tab: what the WAN supervisor discovered, ranked and chose.
//!
//! This is the daemon's own status file, not a re-computation. The page's job
//! is to make the *rejected* paths as legible as the selected one, because the
//! question an operator asks during an outage is "why did it not use the phone",
//! and the answer lives in each candidate's `reason`.

use dioxus::prelude::*;

use crate::format::fmt_rate;
use crate::state::Store;

fn ms(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.0} ms")).unwrap_or_else(|| "–".into())
}

/// How old a kept throughput sample is, in the page's own words. Bounded on
/// purpose: a sample from another era is not evidence, and the Uplink tab is read
/// during an outage to decide what to believe.
fn age(secs: i64) -> String {
    match secs {
        s if s < 3600 => format!("{}m old", s / 60),
        s => format!("{}h old", s / 3600),
    }
}


#[component]
pub fn WanPanel(store: Store) -> Element {
    let wan_ref = store.wan.read();
    let wan = &*wan_ref;
    let err_ref = store.wan_err.read();
    let err = &*err_ref;

    // A missing status file is the page's first ~40 s (the first tick scans every
    // radio and probes every path) and, on 2026-11-09, every watchdog restart of
    // the supervisor — so the *absence* of a status file is not the absence of a
    // network. With no data there is nothing to show but the reason; with data,
    // the last tick stays on the page and the error becomes a banner above it,
    // because "the router's last known uplink" is still the best answer to "what
    // is the router doing" while the supervisor restarts.
    let Some(w) = wan.as_ref() else {
        return rsx! {
            if err.is_some() {
                div { class: "panel-error", "WAN supervisor status unavailable — {err.as_ref().unwrap()}" }
            }
            if err.is_none() {
                div { class: "empty", "waiting for the WAN supervisor's first tick…" }
            }
            div { class: "empty", "The interface charts keep their last sample; this tab reads /run/wan-manager/status.json." }
        };
    };

    let selected = w.selected.as_ref();
    let tunnel = w.tunnel.as_ref();
    let selected_text = selected
        .map(|s| format!("{} ({})", s.interface, s.kind))
        .unwrap_or_else(|| "none — no path is carrying packets".into());
    let tunnel_text = tunnel
        .map(|s| format!("{} ({})", s.interface, s.kind))
        .unwrap_or_else(|| "down".into());
    let repairs = if w.repairs.is_empty() {
        "nothing this tick".to_string()
    } else {
        w.repairs.join("; ")
    };
    let usb_class = if w.usb.ok { "issue" } else { "issue warn" };

    rsx! {
        div { class: "cards",
            div { class: "card", div { class: "k", "state" } div { class: "v", "{w.state}" } }
            div { class: "card", div { class: "k", "selected egress" } div { class: "v", "{selected_text}" } }
            div { class: "card", div { class: "k", "AAISP tunnel" } div { class: "v", "{tunnel_text}" } }
            div { class: "card", div { class: "k", "ticks" } div { class: "v", "{w.ticks}" } }
            div { class: "card", div { class: "k", "uptime" } div { class: "v", "{w.uptime_secs}s" } }
            div { class: "card", div { class: "k", "SSID attempted" } div { class: "v", "{w.ssid}" } }
        }

        if let Some(e) = &w.last_error {
            div { class: "panel-error", "last tick error: {e}" }
        }

        if let Some(e) = err {
            div { class: "panel-error", "the supervisor's status file is unreadable right now, so this is the last tick it wrote — {e}" }
        }

        // Every table here joins the mobile stacking (`stack` + `data-col`, the sheet's
        // `@media` block): ten ranked columns are the widest row on the page, and the
        // question an outage asks — "why did it not use the phone" — is answered one
        // candidate at a time, which is exactly the shape a card gives.
        h2 { "Candidates, ranked" }
        div { class: "conn-scroll",
          table {
            class: "conn stack",
              thead {
                  tr {
                      th { "interface" }
                      th { "kind" }
                      th { "link" }
                      th { "address / gateway" }
                      th { "gateway" }
                      th { "internet" }
                      th { "latency" }
                      th { "throughput" }
                      th { "score" }
                      th { "verdict" }
                  }
              }
              tbody {
                  for c in w.candidates.iter() {
                      tr {
                          td { class: "mono", "data-col": "interface", "{c.interface}" }
                          td { "data-col": "kind", span { class: "kind", "{c.kind}" } }
                          td { "data-col": "link", if c.link { span { class: "up", "up" } } else { span { class: "muted", "down" } } }
                          td { class: "mono", "data-col": "address / gateway",
                              {c.addresses.join(", ")}
                              if let Some(g) = &c.gateway { span { class: "muted", " via {g}" } }
                          }
                          td { "data-col": "gateway", if c.gateway_ok { span { class: "up", "ok" } } else { span { class: "muted", "silent" } } }
                          td {
                              "data-col": "internet",
                              if c.internet_ok {
                                  span { class: "up", "ok" }
                                  // Which transport answered. A phone hotspot drops ICMP
                                  // under load and the data path is fine, so `ok (tcp)`
                                  // beside a measured rate is the normal reading — and a
                                  // bare `no` beside a rate is a contradiction, not a
                                  // verdict.
                                  if let Some(via) = &c.internet_via {
                                      span { class: "muted", " ({via})" }
                                  }
                              } else {
                                  span { class: "muted", "no" }
                              }
                          }
                          td { class: "num", "data-col": "latency", "{ms(c.latency_ms)}" }
                          td { class: "num", "data-col": "throughput",
                              "{fmt_rate(c.throughput_bps)}"
                              // The last good sample is kept across a failed probe
                              // on purpose, so it has to carry its own age or it
                              // reads as this tick's measurement.
                              if let Some(ts) = c.throughput_ts {
                                  if w.ts > ts && w.ts - ts > 90 {
                                      span { class: "muted", " · {age(w.ts - ts)}" }
                                  }
                              }
                          }
                          td { class: "num", "data-col": "score", {format!("{:.1}", c.score)} }
                          td {
                              "data-col": "verdict",
                              if c.eligible {
                                  span { class: "chip", "viable" }
                              } else {
                                  span { class: "warn-text", "{c.reason}" }
                              }
                          }
                      }
                  }
              }
          }
        }

        h2 { "Wi-Fi associations (one supplicant per adapter)" }
        if w.wifi.is_empty() {
            div { class: "empty", "no wireless adapter discovered" }
        } else {
            div { class: "conn-scroll",
              table {
                class: "conn stack",
                  thead {
                      tr {
                          th { "interface" }
                          th { "associated BSSID" }
                          th { "signal" }
                          th { "chosen BSSID" }
                          th { "error" }
                          th { "BSSes offering {w.ssid}" }
                      }
                  }
                  tbody {
                      for a in w.wifi.iter() {
                          tr {
                              td { class: "mono", "data-col": "interface", "{a.interface}" }
                              td { class: "mono", "data-col": "associated BSSID", {a.associated_bssid.clone().unwrap_or_else(|| "–".into())} }
                              td { class: "num", "data-col": "signal", {a.signal_dbm.map(|s| format!("{s} dBm")).unwrap_or_else(|| "–".into())} }
                              td { class: "mono", "data-col": "chosen BSSID", {a.chosen_bssid.clone().unwrap_or_else(|| "–".into())} }
                              td { class: "muted", "data-col": "error", {a.error.clone().unwrap_or_default()} }
                              td { class: "mono", "data-col": "BSSes offering {w.ssid}", {a.aps.iter().map(|b| format!("{} {}dBm", b.bssid, b.signal_dbm.unwrap_or(0))).collect::<Vec<_>>().join("; ")} }
                          }
                      }
                  }
              }
            }
        }

        h2 { "Android / USB tether" }
        div { class: "{usb_class}", "{w.usb.diagnosis}" }
        if !w.usb.devices.is_empty() {
            div { class: "conn-scroll",
              table {
                class: "conn stack",
                  thead {
                      tr {
                          th { "usb path" }
                          th { "vendor:product" }
                          th { "name" }
                          th { "driver" }
                          th { "netdev" }
                      }
                  }
                  tbody {
                      for d in w.usb.devices.iter() {
                          tr {
                              td { class: "mono", "data-col": "usb path", "{d.path}" }
                              td { class: "mono", "data-col": "vendor:product", "{d.vendor}:{d.product}" }
                              td { "data-col": "name", "{d.name}" }
                              td { class: "mono", "data-col": "driver", {d.driver.clone().unwrap_or_else(|| "–".into())} }
                              td { class: "mono", "data-col": "netdev", {d.netdev.clone().unwrap_or_else(|| "–".into())} }
                          }
                      }
                  }
              }
            }
        }
        if !w.usb.kernel_failures.is_empty() {
            h2 { "Kernel USB failures (last 15 min)" }
            for line in w.usb.kernel_failures.iter() {
                div { class: "issue warn mono", "{line}" }
            }
        }

        h2 { "Repairs this tick" }
        div { class: "note", "{repairs}" }
        div { class: "note", "The supervisor re-measures every path every {w.interval_secs}s. Failover is immediate; return to a previous path needs a clear margin, because every switch rewrites the NAT source address of every open connection." }
    }
}
