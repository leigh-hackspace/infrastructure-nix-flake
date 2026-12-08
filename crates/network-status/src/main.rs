//! network-status — real-time web dashboard for the router `gw` (10.3.1.1).
//!
//! It runs on gw itself (`--local`), where every few seconds it runs a small
//! `sh -s` script that reads the Linux interfaces the router's statistics
//! actually live in:
//!
//!   * per-interface byte/error counters (`/proc/net/dev`),
//!   * load / uptime / CPU (`/proc/loadavg`, `/proc/uptime`, `/proc/stat`),
//!   * memory (`/proc/meminfo`),
//!   * the nftables conntrack table size
//!     (`/proc/sys/net/netfilter/nf_conntrack_count`),
//!   * the conntrack table itself (`/proc/net/nf_conntrack`), which is what the
//!     per-connection view is built from and by far the largest thing this reads
//!     — a quiet gw prints 140 KB of it, which is why the probe's stdout is
//!     drained on its own thread (see `probe::run_probe`),
//!   * cumulative TCP retransmissions (`/proc/net/snmp`),
//!   * per-interface link status (`/sys/class/net/*/carrier`),
//!   * the router's own TCP socket count (`/proc/net/tcp`, `/proc/net/tcp6`),
//!   * the CPU count (`nproc`).
//!
//! It used to speak OPNsense (`netstat -ibn`, `pfctl`, `ifconfig`, `top -b` over
//! a tcsh root shell) and it can still probe another box over ssh (`--router
//! leigh-admin@host --ssh-key … --known-hosts …`, the mode services1 used until
//! 2026-10-21). The local mode is the production one: `machines/gw/network-status.nix`
//! runs it as its own system account on gw, so there is no login, key or host-key pin.
//!
//! Byte counters are differenced between samples to give up/down bandwidth
//! per interface; a rolling in-memory history (default 1 hour) powers the
//! realtime charts.  It also raises "potential issues": WAN link down,
//! new interface errors, high TCP retransmit rate, load above the CPU count,
//! low free memory, and router unreachable.
//!
//! Endpoints (served behind nginx at network-info.int.leighhack.org):
//!
//!   GET  /               SPA shell (the embedded index.html), or a minimal
//!                        "not built yet" page if there is no bundle
//!   GET  /assets/{name}  the embedded SPA bundle (index.html, the wasm, its glue
//!                        module), with SPA fallback to index.html for unknown
//!                        client-side routes
//!   GET  /api/config     the knobs the SPA reads: wan, title, sample interval,
//!                        and the connection view's defaults
//!   GET  /api/snapshot   latest snapshot as JSON
//!   GET  /api/history    full rolling history as JSON
//!   GET  /api/connections  the tracked connection table, filtered, sorted and
//!                        rolled up per host:
//!                        `?min_age=&min_bytes=&min_bps=&q=&kind=&sort=&limit=`
//!                        (see `flows::Query`)
//!   GET  /api/leases     the DHCP lease table (`?q=&vlan=&net=&max_left=&sort=&limit=`)
//!   GET  /api/wan        the WAN supervisor's status file, verbatim
//!   GET  /api/servers    which servers are up: one row per target with a verdict
//!                        (`answered` / `seen` / `unreachable` / `dark` / `quiet` /
//!                        `unknown`) plus the dial it tried, the lease, the traffic window,
//!                        the box's own exporter for load and RAM (`health.rs`), and the
//!                        UPS block — the design is `docs/ups-and-fleet-shutdown.md` §8
//!   POST /api/wake/<name>  send a Wake-on-LAN magic packet to one target — the
//!                        only write verb, and `wake.rs` owns who may ask
//!   GET  /metrics        latest snapshot plus the connection table in
//!                        Prometheus text format, scraped by services1's
//!                        Prometheus so Grafana can chart the same data as the
//!                        SPA (see the "router" dashboard in
//!                        machines/services1/services/monitoring-dashboards.nix)
//!
//! Zero external crates (house style, see status-dashboard/): ssh goes
//! through the `ssh` binary, JSON is hand-rolled, and the frontend is a Dioxus SPA
//! compiled to wasm and **embedded in this binary** by `build.rs`
//! (`common-rs/build-spa`, `common/frontend-build-spa.sh`) — served as bytes, so the
//! `.wasm` is not decoded as text. It used to be a prebuilt SolidJS SPA served from
//! `--static-dir`, which is why the response path here took a `String` body; that flag is
//! gone. The request/response plumbing is the shared in-repo `common-rs/web`.
//!
//! # Where things are
//!
//! One file per job, none of them 1000 lines (AGENTS.md, "no 1000+ line source
//! files"): the crate used to be one 1300-line `main.rs`, and the connection
//! table would have made it 2000.  `main.rs` then reached 996 — four lines under
//! the ceiling — and `docs/follow-ups.md` recorded that the next flag or endpoint
//! would break `just check-source-size` before it did anything else, so the split
//! it named is now the shape:
//!
//!   * `args` — the flag list, the defaults, and the `Args` everything reads
//!   * `http` — the routing table and the per-connection response path
//!   * `main` (here) — the startup line and the sampler loop
//!   * `model` — the snapshot's data, the "potential issues", and the counter
//!     differencing every rate in the program is made from
//!   * `probe` — the shell script, how it is run, and how its output is parsed
//!   * `conntrack` — `/proc/net/nf_conntrack`'s format, and nothing else
//!   * `flows` — the tracker built out of successive conntrack samples, which is
//!     what `/api/connections` serves
//!   * `nets` — the prefixes that count as "ours" (CIDR matching)
//!   * `names` — addresses → names, from the router's DNS records and leases,
//!     plus the port and ICMP-type labels
//!   * `leases` — the lease table, its freshness verdict, and its query contract
//!   * `render` — the snapshot/history/metrics text formats
//!   * `serve` — the embedded SPA bundle, its MIME types, and the page shown when
//!     nothing has been built
//!   * `servers` — the Servers tab: the target list, a bounded dial of each box's
//!     status dashboard, the per-server lease, the traffic window, the verdict,
//!     and the UPS block
//!   * `health` — the Servers tab's health channel: the bounded scrape of each
//!     box's node_exporter, its parse, the cache, and the closed tone list
//!   * `net` — the bounded HTTP GET both of the above dial with
//!   * `wake` — the magic packet, who may send it, and where it is sent to
//!   * `json` — the handful of JSON output primitives this crate hand-rolls

mod args;
mod conntrack;
mod flows;
mod health;
mod http;
mod json;
mod leases;
mod model;
mod names;
mod nets;
mod net;
mod probe;
mod render;
mod servers;
mod serve;
mod ups;
mod wake;

use model::{HistoryPoint, State};
use probe::sample_once;
use std::collections::BTreeMap;
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

const MAX_HISTORY: usize = 1440; // ~1 hour at the default 5s interval

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = args::parse(&argv);
    let state = Arc::new(State::new(&args.hosts_files, args.leases_file.clone()));

    let listener = match TcpListener::bind((args.bind.as_str(), args.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("network-status: failed to bind {}:{}", args.bind, args.port);
            eprintln!("  ({e})");
            std::process::exit(1);
        }
    };
    // The count the binary was built with, not a directory it will go and look at: 1 means
    // build.rs found no bundle, which is what a missed `just build-frontend` looks like from
    // the outside — so say it rather than let the page say it.
    let assets = format!("{} embedded", serve::embedded_count());
    eprintln!(
        "network-status listening on {}:{} (probe: {}, wan: {}, interval: {}s, assets: {}, conns: {})\n  local prefixes: {}\n  names from: {}{}",
        args.bind,
        args.port,
        if args.local {
            "local"
        } else {
            args.router.as_str()
        },
        args.wan,
        args.interval.as_secs(),
        assets,
        if args.conns {
            format!(
                "/proc/net/nf_conntrack, min age {}s, max {} rows, stale {}s",
                args.conn_min_age, args.conn_max_rows, args.conn_stale
            )
        } else {
            "disabled (--no-conns)".to_string()
        },
        args.local_nets.specs().join(" "),
        args.hosts_files.join(" "),
        args.leases_file
            .as_deref()
            .map(|p| format!(" + {p}"))
            .unwrap_or_default(),
    );
    eprintln!(
        "  lease table: {} (ttl {}s, max {} rows, vlans: {})",
        match (&args.leases, args.leases_file.as_deref()) {
            (false, _) => "disabled".to_string(),
            (true, Some(p)) => p.to_string(),
            (true, None) => "disabled (no --leases-file)".to_string(),
        },
        args.lease_ttl,
        args.lease_max_rows,
        match args.local_nets.vlan_labels().is_empty() {
            true => "none (--vlan vlan226=10.3.2.0/24)".to_string(),
            false => args.local_nets.vlan_labels().join(" "),
        },
    );
    // The one verb on this box that changes another box's state, said out loud at
    // startup because its two failure shapes are otherwise invisible: no `--wake`
    // and the button is absent from every row (a 404 the page reports), or a token
    // that came out empty from a missing sops key and an endpoint that is
    // reachable but never succeeds — which a browser shows as a failed button and
    // nothing else says why.
    eprintln!(
        "  wake: {} (port {}, min interval {}s, token: {})",
        if args.wake.is_empty() {
            "disabled (no --wake)".to_string()
        } else {
            args.wake
                .iter()
                .map(|t| format!("{}={}", t.name, t.mac))
                .collect::<Vec<_>>()
                .join(" ")
        },
        args.wake_port,
        args.wake_min_interval,
        if args.wake_token.is_empty() {
            "NOT SET — POST /api/wake always 403s"
        } else {
            "set"
        },
    );

    eprintln!(
        "  servers: {} (status port {}, health: {})",
        if args.servers.is_empty() {
            "disabled (no --servers)".to_string()
        } else {
            args.servers
                .iter()
                .map(|t| t.name.clone())
                .collect::<Vec<_>>()
                .join(" ")
        },
        args.status_port,
        if args.health_port == 0 {
            "disabled (no --health-port)".to_string()
        } else {
            format!(
                "node_exporter :{}, refresh {}s, load factor {}, mem {}%",
                args.health_port, args.health_refresh_secs, args.health_load_factor, args.health_mem_pct
            )
        },
    );

    // Sampler thread
    {
        let state = state.clone();
        let args = args.clone();
        thread::spawn(move || {
            let mut prev: Option<model::Snapshot> = None;
            let mut next = Instant::now();
            loop {
                let probe::Sample { snap, conns } = sample_once(&args, &prev);
                // The connection table is folded in before the snapshot is
                // published, so a client that reads /api/snapshot and then
                // /api/connections can never see a table from before the
                // snapshot it just read.
                if let Some(raw) = conns {
                    state.flows.lock().unwrap().update(
                        snap.ts,
                        &raw,
                        &args.local_nets,
                        args.conn_stale,
                    );
                }
                let mut h = state.history.lock().unwrap();
                let mut rates = BTreeMap::new();
                for i in &snap.ifaces {
                    rates.insert(i.name.clone(), (i.up_bps, i.down_bps));
                }
                h.push_back(HistoryPoint {
                    ts: snap.ts,
                    rates,
                    conntrack: snap.conntrack,
                    load1: snap.load.map(|l| l[0]),
                });
                while h.len() > MAX_HISTORY {
                    h.pop_front();
                }
                drop(h);
                state.last.lock().unwrap().replace(snap.clone());
                prev = Some(snap);

                next += args.interval;
                let now = Instant::now();
                if now < next {
                    thread::sleep(next - now);
                } else {
                    next = now;
                }
            }
        });
    }

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let state = state.clone();
                let args = args.clone();
                thread::spawn(move || http::handle_client(stream, &state, &args));
            }
            Err(_) => continue,
        }
    }
}
