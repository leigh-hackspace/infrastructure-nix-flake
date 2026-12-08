//! The argument contract: every flag, its default, and what lands in `Args`.
//!
//! This file is the seam `docs/follow-ups.md` named: `main.rs` had grown to hold the
//! flag list, the routing table and the sampler loop in one 996-line file, four lines
//! under AGENTS.md rule 26, so the next flag or endpoint would have broken
//! `just check-source-size` before it did anything else.  The split is by job:
//!
//!   * `args` (here) — argv, the defaults, and the `Args` every other module reads
//!   * `http` — the routing table and the per-connection response path
//!   * `main` — the startup line and the sampler loop
//!
//! `Args` is `Clone` because the server hands a copy to every connection thread, and
//! every field is `pub` because the modules that read it are its only callers: the
//! struct is the crate's own configuration, not an API.
//!
//! A malformed numeric value is named on stderr and the default kept (`arg_num`),
//! because the symptom of a silently-defaulted knob is a dashboard that filters wrong
//! and looks healthy.  The older flags predate that rule and still use
//! `parse().unwrap_or(..)`; they are listed as they are rather than quietly changed
//! here, since their defaults are what `machines/gw/network-status.nix` passes anyway.

use crate::nets::Localness;
use crate::servers;
use crate::wake;
use std::time::Duration;

#[derive(Clone)]
pub struct Args {
    pub bind: String,
    pub port: u16,
    /// ssh target for the remote probe (`--router`); unused with `--local`.
    pub router: String,
    pub ssh_key: String,
    /// Pinned router host keys (`UserKnownHostsFile`). See fetch_router.
    pub known_hosts: String,
    /// Read the statistics on this machine instead of over ssh.  This is how gw
    /// hosts the dashboard.
    pub local: bool,
    /// What the JSON calls the router: the ssh target's host, or this box's
    /// hostname in local mode.
    pub hostname: String,
    pub interval: Duration,
    pub wan: String,
    pub title: String,
    /// Read `/proc/net/nf_conntrack` as well as the rest, and serve
    /// `/api/connections`.  Off with `--no-conns` for a probe target whose
    /// conntrack table is not this box's (or not there at all).
    pub conns: bool,
    /// The `--local-prefix` list, parsed: an address outside every one of these
    /// is not one of ours, which is what decides the direction of a flow.
    /// (`local`, beside it, is the *probe* mode — read this box's /proc rather
    /// than ssh'ing to another — and the two are unrelated.)
    pub local_nets: Localness,
    /// The age filter `/api/connections` defaults to — the page's "show me
    /// things that have lasted more than N seconds", and the knob the SPA can
    /// move without a redeploy.
    pub conn_min_age: u64,
    /// Hide connections that have moved less than this in total.
    pub conn_min_bytes: u64,
    /// Most rows `/api/connections` will return, and most it will serialise.
    pub conn_max_rows: usize,
    /// How long a connection may be absent from the kernel's table and still be
    /// remembered with its original age.
    pub conn_stale: i64,
    /// Files of `<ip> <name>` pairs, for labelling the addresses.
    pub hosts_files: Vec<String>,
    /// dnsmasq's lease file, read if this process may open it (on gw it may
    /// not: it is `0640 root:root`), which is what names the DHCP clients that
    /// have no record of their own.
    pub leases_file: Option<String>,
    /// Serve `/api/leases` at all.  Off when there is no `--leases-file`, and
    /// with `--no-leases` for a probe target whose lease file is not this
    /// dashboard's to read — the same switch `--no-conns` is, and for the same
    /// reason: an endpoint that answers an unreadable source with an empty table
    /// looks like a network with no DHCP clients, which is a conclusion an
    /// operator would act on.
    pub leases: bool,
    /// How long a lease this router hands out: `leaseTtl` in
    /// `machines/gw/lib/network-tables.nix`.  dnsmasq's lease file records an
    /// expiry and no length, so this is what turns one into "how much is left" —
    /// and a lease in a block we were not told about is marked `known: false`
    /// rather than divided by a number that does not describe it.
    pub lease_ttl: i64,
    /// Most rows `/api/leases` will return.
    pub lease_max_rows: usize,
    /// `/run/wan-manager/status.json`, written by the WAN supervisor, served
    /// verbatim at `/api/wan`. `None` means this build/probe has no WAN
    /// manager and the endpoint answers 404 rather than an empty object.
    pub wan_status_file: Option<String>,
    /// `/run/wan-manager/metrics.prom`, appended to `/metrics` so the same
    /// scrape that charts interfaces charts the WAN ranking.
    pub wan_metrics_file: Option<String>,
    /// The servers the Servers tab covers, as `name=ip` pairs.  Empty means
    /// the tab is off and `/api/servers` answers 404.
    pub servers: Vec<servers::ServerTarget>,
    /// The status dashboards' port.  0 disables the dial entirely.
    pub status_port: u16,
    /// Bounded dial, in seconds.
    pub status_timeout_secs: u64,
    /// The NUT UPS to read the block for.
    pub ups_name: String,
    /// The Servers tab's health channel: each box's own node_exporter port
    /// (`common/exporters.nix`, LAN-bound on the flake machines).  0 disables
    /// the channel and nulls the row's `health` cell — "not asked", never an
    /// empty object.
    pub health_port: u16,
    /// How long a cached reading is served before the next scrape (`--health-
    /// refresh`).  The refresh exists because five boxes' ~200 KB of metrics
    /// every 5 s is ~200 KB/s across the LAN for a number that moves on the
    /// minute; between refreshes the row serves the last reading and says it
    /// is kept (rule 31).
    pub health_refresh_secs: u64,
    /// Load above `load_factor ×` the box's own idle-CPU count is `warn` — a
    /// multiple of the CPU count, not an absolute, from
    /// `common/health-thresholds.nix`, the one table the Prometheus alert rules
    /// read too.
    pub health_load_factor: f64,
    /// Below this share of RAM *still available* the row is `warn` —
    /// `MemAvailable`, not `MemFree`, again from the same table as the alert's
    /// `LowMemory` expr.
    pub health_mem_pct: f64,
    /// Which servers may be woken, as `name=mac` pairs, and the only source of a
    /// MAC for `POST /api/wake/<name>`.  Empty means the wake endpoint is off and
    /// answers 404 — the tab then has no button on any row, which is the state
    /// `docs/ups-and-fleet-shutdown.md` §8 decided on and still argues for.
    ///
    /// The MAC is `common/dns-records.nix`'s `wake` field — the board's own NIC
    /// address — and **not** its reservation's first MAC: on 2026-12-08 that first
    /// entry was a VLAN child's synthetic address on two of six rows, and the packets
    /// were addressed at an address no NIC owns (`wake.rs`'s header owns the reason,
    /// §8 the measurement).
    pub wake: Vec<wake::Target>,
    /// The UDP port the magic packet is sent to (`--wake-port`).  9 is the
    /// conventional WOL port; 7 is the other one.
    pub wake_port: u16,
    /// The shared secret `POST /api/wake/<name>` requires in `X-Status-Token`,
    /// which the front door injects on the vhost (`lanToken = true`).  Empty
    /// authorises nothing, so the endpoint is reachable and never succeeds —
    /// which the startup line says out loud rather than leaving an operator to
    /// discover it by pressing a button.
    pub wake_token: String,
    /// Seconds a target must wait between two magic packets (`--wake-min-interval`),
    /// so a double-click or a stuck page cannot flood a broadcast domain.
    pub wake_min_interval: u64,
}

/// Which prefixes count as "ours" when the operator named none.  Private
/// addressing is the best available guess, and the only reason it is not simply
/// empty is that empty means every connection is classified as neither-end-
/// internal, which looks like a router with no LAN rather than as a misconfigured
/// dashboard.
pub const DEFAULT_LOCAL_PREFIXES: [&str; 4] =
    ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7"];

/// A numeric flag value, or the current default with a word on stderr.
///
/// The older flags use `str::parse().unwrap_or(default)`, which is silent; for
/// the connection view's knobs a typo is worth a line in the journal, because
/// their symptom is a dashboard that looks healthy and filters wrong.
pub fn arg_num<T: std::str::FromStr + std::fmt::Display>(name: &str, raw: &str, cur: T) -> T {
    match raw.trim().parse::<T>() {
        Ok(v) => v,
        Err(_) => {
            eprintln!("network-status: ignoring {name} {raw:?}, keeping {cur}");
            cur
        }
    }
}

/// The parsed flag list, as `main` hands it to the sampler and the router.
///
/// Every default here is the value the deployed unit does *not* pass, so it is the
/// contract a hand-run binary gets: loopback bind, 5 s, `ppp0`, `/etc/hosts` for
/// names, and every write verb off.
pub fn parse(argv: &[String]) -> Args {
    let mut bind = "127.0.0.1".to_string();
    let mut port: u16 = 8091;
    let mut router = "leigh-admin@10.3.1.1".to_string();
    let mut ssh_key = "/home/leigh-admin/.ssh/agent-hop-key".to_string();
    let mut known_hosts = "/etc/network-status/known_hosts".to_string();
    let mut local = false;
    let mut interval_secs: u64 = 5;
    let mut wan = "ppp0".to_string();
    let mut title = "network-info".to_string();
    let mut conns = true;
    let mut local_prefixes: Vec<String> = Vec::new();
    let mut conn_min_age: u64 = 5;
    let mut conn_min_bytes: u64 = 0;
    let mut conn_max_rows: usize = 200;
    let mut conn_stale: i64 = 15;
    let mut hosts_files: Vec<String> = Vec::new();
    let mut leases_file: Option<String> = None;
    let mut no_leases = false;
    let mut lease_ttl: i64 = 86_400;
    let mut lease_max_rows: usize = 500;
    let mut wan_status_file: Option<String> = None;
    let mut wan_metrics_file: Option<String> = None;
    let mut servers: Vec<servers::ServerTarget> = Vec::new();
    let mut status_port: u16 = 8088;
    let mut status_timeout_secs: u64 = 2;
    let mut ups_name = "apc".to_string();
    let mut health_port: u16 = 9100;
    let mut health_refresh_secs: u64 = 30;
    let mut health_load_factor: f64 = 2.0;
    let mut health_mem_pct: f64 = 10.0;
    let mut wake_pairs: Vec<String> = Vec::new();
    let mut wake_port: u16 = 9;
    let mut wake_token = String::new();
    let mut wake_min_interval: u64 = 10;
    let mut vlans: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--local" => local = true,
            "--bind" => {
                if let Some(v) = argv.get(i + 1) {
                    bind = v.clone();
                    i += 1;
                }
            }
            "--port" => {
                if let Some(v) = argv.get(i + 1) {
                    port = v.parse().unwrap_or(port);
                    i += 1;
                }
            }
            "--router" => {
                if let Some(v) = argv.get(i + 1) {
                    router = v.clone();
                    i += 1;
                }
            }
            "--ssh-key" => {
                if let Some(v) = argv.get(i + 1) {
                    ssh_key = v.clone();
                    i += 1;
                }
            }
            "--known-hosts" => {
                if let Some(v) = argv.get(i + 1) {
                    known_hosts = v.clone();
                    i += 1;
                }
            }
            "--interval" => {
                if let Some(v) = argv.get(i + 1) {
                    interval_secs = v.parse().unwrap_or(interval_secs);
                    i += 1;
                }
            }
            "--wan" => {
                if let Some(v) = argv.get(i + 1) {
                    wan = v.clone();
                    i += 1;
                }
            }
            "--title" => {
                if let Some(v) = argv.get(i + 1) {
                    title = v.clone();
                    i += 1;
                }
            }
            "--no-conns" => conns = false,
            "--local-prefix" => {
                if let Some(v) = argv.get(i + 1) {
                    local_prefixes.push(v.clone());
                    i += 1;
                }
            }
            "--hosts-file" => {
                if let Some(v) = argv.get(i + 1) {
                    hosts_files.push(v.clone());
                    i += 1;
                }
            }
            "--leases-file" => {
                if let Some(v) = argv.get(i + 1) {
                    leases_file = Some(v.clone());
                    i += 1;
                }
            }
            "--no-leases" => no_leases = true,
            "--wan-status" => {
                if let Some(v) = argv.get(i + 1) {
                    wan_status_file = Some(v.clone());
                    i += 1;
                }
            }
            "--wan-metrics" => {
                if let Some(v) = argv.get(i + 1) {
                    wan_metrics_file = Some(v.clone());
                    i += 1;
                }
            }
            "--servers" | "--status-port" | "--status-timeout" | "--ups-name" => {
                // Four flags, one parser, in `servers.rs` beside the thing they
                // configure — and a malformed value is named out loud rather
                // than silently defaulted (`numeric_flags_say_when_they_are_ignored`).
                i = servers::parse_flags(
                    argv,
                    i,
                    &mut servers,
                    &mut status_port,
                    &mut status_timeout_secs,
                    &mut ups_name,
                );
            }
            // `--wake services1=c8:d3:ff:a5:b2:25`: the MAC this router will
            // always hand that address to, so the tab can offer to wake a box
            // that has had no lease for a week.  Parsed in `wake.rs` beside the
            // packet it builds, for the same reason `--servers` is parsed in
            // `servers.rs` — and a malformed pair is named, never guessed at.
            "--wake" => {
                if let Some(v) = argv.get(i + 1) {
                    wake_pairs.push(v.clone());
                    i += 1;
                }
            }
            "--wake-port" | "--wake-min-interval" | "--wake-token" => {
                i = wake::parse_flags(argv, i, &mut wake_port, &mut wake_token, &mut wake_min_interval);
            }
            // `--vlan vlan226=10.3.2.0/24`: the same block a `--local-prefix`
            // would give, plus the VLAN's name so the lease table can group by
            // it.  Kept in its own list because it is parsed by the same
            // `Localness` and must land in the *same* list, not a second one.
            "--vlan" => {
                if let Some(v) = argv.get(i + 1) {
                    vlans.push(v.clone());
                    i += 1;
                }
            }
            "--lease-ttl" => {
                if let Some(v) = argv.get(i + 1) {
                    lease_ttl = arg_num("--lease-ttl", v, lease_ttl as u64) as i64;
                    i += 1;
                }
            }
            "--lease-max-rows" => {
                if let Some(v) = argv.get(i + 1) {
                    lease_max_rows = arg_num("--lease-max-rows", v, lease_max_rows as u64) as usize;
                    i += 1;
                }
            }
            "--conn-min-age" => {
                if let Some(v) = argv.get(i + 1) {
                    conn_min_age = arg_num("--conn-min-age", v, conn_min_age);
                    i += 1;
                }
            }
            "--conn-min-bytes" => {
                if let Some(v) = argv.get(i + 1) {
                    conn_min_bytes = arg_num("--conn-min-bytes", v, conn_min_bytes);
                    i += 1;
                }
            }
            "--conn-max-rows" => {
                if let Some(v) = argv.get(i + 1) {
                    conn_max_rows = arg_num("--conn-max-rows", v, conn_max_rows as u64) as usize;
                    i += 1;
                }
            }
            "--conn-stale" => {
                if let Some(v) = argv.get(i + 1) {
                    conn_stale = arg_num("--conn-stale", v, conn_stale as u64) as i64;
                    i += 1;
                }
            }
            // The health channel's four knobs.  Parsed here rather than in
            // `servers.rs` beside `parse_flags` because they are floats and
            // seconds, and `arg_num` is the honest parser: a typo is named on
            // stderr and the default kept, because the symptom of a silently-
            // defaulted threshold is a page that colours every row the wrong
            // colour and looks healthy doing it.
            "--health-port" => {
                if let Some(v) = argv.get(i + 1) {
                    health_port = arg_num("--health-port", v, health_port);
                    i += 1;
                }
            }
            "--health-refresh" => {
                if let Some(v) = argv.get(i + 1) {
                    health_refresh_secs = arg_num("--health-refresh", v, health_refresh_secs);
                    i += 1;
                }
            }
            "--health-load-factor" => {
                if let Some(v) = argv.get(i + 1) {
                    health_load_factor = arg_num("--health-load-factor", v, health_load_factor);
                    i += 1;
                }
            }
            "--health-mem-pct" => {
                if let Some(v) = argv.get(i + 1) {
                    health_mem_pct = arg_num("--health-mem-pct", v, health_mem_pct);
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    // The JSON's `router.hostname`: the box being charted.  In remote mode it
    // is the ssh target without its user; in local mode it is this machine.
    let hostname = if local {
        crate::probe::local_hostname()
    } else {
        crate::probe::router_host(&router).to_string()
    };

    // Which addresses count as ours.  With no `--local-prefix` the connection
    // table would classify every flow as neither-end-internal, which is a quiet
    // way to be wrong, so the fallback is the private address space and the
    // startup line says which of the two is in force.
    let local_nets = if local_prefixes.is_empty() && vlans.is_empty() {
        eprintln!(
            "network-status: no --local-prefix given, guessing with the private ranges ({DEFAULT_LOCAL_PREFIXES:?})"
        );
        let guess: Vec<String> = DEFAULT_LOCAL_PREFIXES
            .iter()
            .map(|s| s.to_string())
            .collect();
        Localness::new(&guess)
    } else {
        Localness::new(&local_prefixes)
    };
    // The `--vlan` blocks land in the *same* prefix list as `--local-prefix`: a
    // VLAN is inside the network by definition, so the connection table's
    // direction rules do not change, and `vlan_of` has one list to search
    // rather than a second one that could disagree with it.
    let local_nets = {
        let mut nets = local_nets;
        nets.add_named(&vlans);
        nets
    };
    // `/etc/hosts` is the default name source because every Linux box has one;
    // the router adds its own DNS records file (see machines/gw/network-status.nix).
    if hosts_files.is_empty() {
        hosts_files.push("/etc/hosts".to_string());
    }

    let mut wake_targets: Vec<wake::Target> = Vec::new();
    for raw in &wake_pairs {
        let (parsed, skipped) = wake::parse_targets(raw);
        for j in &skipped {
            eprintln!("network-status: ignoring wake pair {j:?} (malformed)");
        }
        wake_targets.extend(parsed);
    }

    Args {
        bind,
        port,
        router,
        ssh_key,
        known_hosts,
        local,
        hostname,
        interval: Duration::from_secs(interval_secs),
        wan,
        title,
        conns,
        local_nets,
        conn_min_age,
        conn_min_bytes,
        conn_max_rows,
        conn_stale,
        hosts_files,
        leases: !no_leases && leases_file.is_some(),
        lease_ttl,
        lease_max_rows,
        leases_file,
        wan_status_file,
        wan_metrics_file,
        servers,
        status_port,
        status_timeout_secs,
        ups_name,
        health_port,
        health_refresh_secs,
        health_load_factor,
        health_mem_pct,
        wake: wake_targets,
        wake_port,
        wake_token,
        wake_min_interval,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_defaults_are_the_hand_run_binary() {
        // Every one of these is what `machines/gw/network-status.nix` overrides, so
        // it is the contract a hand-run `network-status --local` gets — and a write
        // verb defaulting to *on* is the failure this file exists to prevent.
        let a = parse(&argv(&[]));
        assert_eq!(a.bind, "127.0.0.1");
        assert_eq!(a.port, 8091);
        assert_eq!(a.interval, Duration::from_secs(5));
        assert_eq!(a.wan, "ppp0");
        assert!(a.conns);
        assert_eq!(a.wake_port, 9);
        assert_eq!(a.wake_min_interval, 10);
        assert!(a.wake_token.is_empty(), "no token by default");
        assert!(a.wake.is_empty(), "no wake list by default");
        // The health channel defaults to the fleet's numbers: port 9100, a
        // 30 s cache window, and the `common/health-thresholds.nix` pair.
        assert_eq!(a.health_port, 9100);
        assert_eq!(a.health_refresh_secs, 30);
        assert_eq!(a.health_load_factor, 2.0);
        assert_eq!(a.health_mem_pct, 10.0);
        // And `/etc/hosts`, because every Linux box has one.
        assert_eq!(a.hosts_files, vec!["/etc/hosts".to_string()]);
    }

    #[test]
    fn the_wake_flags_land_on_their_own_fields() {
        let a = parse(&argv(&[
            "--wake",
            "services1=c8:d3:ff:a5:b2:25",
            "--wake-port",
            "7",
            "--wake-token",
            "s3cret",
            "--wake-min-interval",
            "30",
        ]));
        assert_eq!(a.wake.len(), 1);
        assert_eq!(a.wake[0].name, "services1");
        assert_eq!(a.wake[0].mac.to_string(), "c8:d3:ff:a5:b2:25");
        assert_eq!(a.wake_port, 7);
        assert_eq!(a.wake_token, "s3cret");
        assert_eq!(a.wake_min_interval, 30);
    }

    #[test]
    fn two_wake_flags_add_to_the_list_and_a_bad_pair_is_named() {
        // `--wake` is a list flag like `--vlan` and `--hosts-file`, so a second
        // occurrence extends it; a malformed pair is reported and dropped rather
        // than becoming a target with an invented MAC.
        let a = parse(&argv(&[
            "--wake",
            "services1=c8:d3:ff:a5:b2:25,nas=3c:a8:2a:a0:23:45",
            "--wake",
            "aibox=84:47:09:40:d2:25,bogus=",
        ]));
        assert_eq!(a.wake.len(), 3);
        assert_eq!(a.wake[2].name, "aibox");
    }
}
