//! Wake-on-LAN: the one *write* verb this router's dashboard has, and the packet it sends.
//!
//! The design decision is `docs/ups-and-fleet-shutdown.md` §8, which on 2026-11-28
//! refused buttons on the Servers tab and held that rule for 2026-12-08.  What it
//! refused were **power** controls: NUT calls `load` and `poweroff` VITAL instant
//! commands, the UPS carries this box's own load, and `shutdown.reboot` was measured
//! in §7b dropping the router that answers the page.  A magic packet is none of
//! those — one 102-byte UDP datagram, sent unprivileged, that cannot touch this
//! box's power or any box's running state.  The operator decided on 2026-12-08 that
//! the wake half of "start them" is the router's to offer; §8 owns the reasoning and
//! what still may not live here (no `poweroff`, no `load`, no unit restart — the row
//! links to each box's own dashboard for those).
//!
//! # Why the router, and why the flake's MAC
//!
//! The router is the only box with an interface in every VLAN, so it is the only one
//! that can put a directed broadcast on the block a sleeping NIC listens to.  The
//! MAC comes from `--wake name=mac`, which `machines/gw/network-status.nix` derives
//! from `common/dns-records.nix`'s **`wake` field** through
//! `machines/gw/lib/wake-targets.nix` — and that field is deliberately not the
//! reservation's first MAC.  A magic packet's L2 destination is broadcast, so what
//! decides whether a NIC wakes is the comparison its filter makes against the address
//! in the payload, and that address is the board's own: never a VLAN child's synthetic
//! one (`systemd.network.netdevs`' `MACAddress =`).  Measured 2026-12-08 across all six
//! rows, `macs[0]` was a virtual address on services1 and on aibox, so both buttons
//! reported success and woke nothing; `docs/ups-and-fleet-shutdown.md` §8's "Amended
//! 2026-12-08" holds that measurement, and `common/dns-records.nix`'s `wake` field
//! header holds how to read a correct one off a box nobody has looked at.
//!
//! The lease file is *not* the MAC source, and that is the whole point of the flag:
//! dnsmasq drops a reservation's row once its lease lapses, so a box switched off
//! for a day has no row to read a MAC out of — which is exactly the box a wake
//! button is for, and two of the six (services1 and the NAS) hold no lease at all
//! because they answer statically.  The reservation outlives the lease.
//!
//! A correct MAC is only half of it: the target's NIC has to be armed, which is
//! `common/wake-on-lan.nix` on each box, because `ethtool -s … wol g` is a runtime
//! driver setting no reboot keeps.  aibox measured `Wake-on: d` — off — on that day, so
//! a packet to it died at the NIC whatever address it carried.
//!
//! # The packet, and where it is sent
//!
//! The canonical "MagicPacket": six `0xFF` bytes then the target MAC repeated
//! sixteen times — 102 bytes, no payload format to negotiate, no dependency.
//!
//! The destination is the **directed broadcast** of the prefix the target's address
//! falls in (`10.3.1.255`), never `255.255.255.255`: as a gateway this box has no
//! route to a limited broadcast out of a VLAN interface, and the point of the packet
//! is that a switch with no entry for a sleeping MAC floods it to every port.  The
//! prefix is the one the router was already told about (`--vlan`, via
//! `Localness::prefix_of`), so the broadcast address is derived rather than
//! hand-written.  An IPv6 target has no broadcast address to derive, so it gets no
//! packet and a sentence saying why.
//!
//! # Who may press it
//!
//! The read API is unauthenticated by design and the vhost ACL is the access
//! control (§8).  A verb that changes a box's state is not: `POST /api/wake/<name>`
//! requires `X-Status-Token` to match `--wake-token`, which `common/nginx/front-door.nix`
//! injects on the vhost (`lanToken = true`) and no browser can put on a cross-origin
//! request — so the same secret that gates `status-dashboard`'s `POST /api/restart`
//! gates this, and the check is the shared `common_service::token_matches` (an empty
//! token authorises nothing).  Every accepted wake is logged to the journal: name,
//! MAC, destination, port.  `--wake-min-interval` refuses a second packet to the
//! same target inside its window, so a double-click cannot flood a broadcast domain.

use crate::args::Args;
use crate::model::State;
use crate::nets::Localness;
use crate::probe::now_ts;
use common_json::quoted;
use common_service::token_matches;
use std::collections::HashMap;
use std::fmt::{self, Display};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

/// One target: the flake's name for it, and the MAC its reservation gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub mac: Mac,
}

/// A 48-bit hardware address, as it goes on the wire.
///
/// Parsed strictly: six hyphen-separated hex pairs, lower- or upper-case.  A MAC
/// is what the packet is made of, so a value that does not parse is refused at
/// startup and named (`parse_targets`) rather than becoming zeros that wake
/// nothing while reporting success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mac(pub [u8; 6]);

impl Mac {
    pub fn parse(raw: &str) -> Option<Mac> {
        let mut octets = [0u8; 6];
        let mut n = 0;
        for part in raw.trim().split(':') {
            if n >= 6 {
                return None; // a seventh group
            }
            octets[n] = u8::from_str_radix(part, 16).ok()?;
            n += 1;
        }
        if n != 6 {
            return None; // fewer than six groups
        }
        Some(Mac(octets))
    }
}

impl Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = [0u8; 17];
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for (i, o) in self.0.iter().enumerate() {
            out[i * 3] = HEX[(o >> 4) as usize];
            out[i * 3 + 1] = HEX[(o & 0x0f) as usize];
            if i < 5 {
                out[i * 3 + 2] = b':';
            }
        }
        f.write_str(std::str::from_utf8(&out).unwrap_or_default())
    }
}

/// The MagicPacket: six broadcast bytes, then the MAC sixteen times.
///
/// 102 bytes, and the layout is the published one — there is no version, no
/// options field and nothing to negotiate, which is why this needs no crate.
pub fn magic_packet(mac: Mac) -> Vec<u8> {
    let mut out = Vec::with_capacity(102);
    out.resize(6, 0xff);
    for _ in 0..16 {
        out.extend_from_slice(&mac.0);
    }
    out
}

/// The directed broadcast of the prefix `ip` falls in — `10.3.1.255` for
/// `10.3.1.20` inside `10.3.1.0/24`.
///
/// The prefix is `Localness::prefix_of`, i.e. the **narrowest** one the router was
/// told about, which is the same rule the lease table's network column uses, so the
/// packet cannot go to a different block than the page names.  `None` when no
/// prefix describes the address (so its mask is not knowable here) or when the
/// address is IPv6, which has no broadcast address at all: the caller says which.
pub fn broadcast_of(local: &Localness, ip: IpAddr) -> Option<Ipv4Addr> {
    let prefix = local.prefix_of(ip)?;
    let (net, mask_bits) = prefix.split_once('/')?;
    let bits: u32 = mask_bits.parse().ok()?;
    if bits > 32 {
        return None;
    }
    let net: Ipv4Addr = net.parse().ok()?;
    let n = u32::from(net);
    // The host part of a network address is zero, so the broadcast is the network
    // address with every host bit set.  A `/32` has no host bits, and a directed
    // broadcast to the address itself is not a broadcast — refuse rather than send
    // a unicast and call it a wake.
    if bits >= 32 {
        return None;
    }
    let host_mask = !0u32 >> bits;
    Some(Ipv4Addr::from(n | host_mask))
}

/// Send the packet.  `Err` carries the operating system's own words.
///
/// `set_broadcast` is what permits `sendto` on a broadcast destination, and the
/// socket is bound to `0.0.0.0:0` so the kernel chooses the outgoing interface by
/// route — the same route `servers.rs` asks `ip route get` about before dialling.
fn send(mac: Mac, dest: Ipv4Addr, port: u16) -> Result<(), String> {
    let sock = UdpSocket::bind(("0.0.0.0", 0)).map_err(|e| format!("bind: {e}"))?;
    sock.set_broadcast(true)
        .map_err(|e| format!("SO_BROADCAST: {e}"))?;
    let addr = SocketAddr::new(IpAddr::V4(dest), port);
    let packet = magic_packet(mac);
    sock.send_to(&packet, addr)
        .map(|_| ())
        .map_err(|e| format!("sendto {addr}: {e}"))
}

/// The destination the endpoint would use, and the reason it would not.
///
/// Split out so the row and the handler ask the same question and cannot disagree
/// about the answer: `servers.rs` renders "no button" from this, and the handler
/// refuses with the same sentence rather than inventing a second one.
pub enum Destination {
    Broadcast(Ipv4Addr),
    /// No prefix the router was told about contains the address, so its mask —
    /// and so its broadcast address — is not knowable here.
    NoPrefix,
    /// IPv6 has no broadcast address.  (A Wake-on-LAN *magic packet* is an
    /// IPv4-layer-2 idea; a v6 target would need MagicLink/`WoL over IPv6`
    /// forwarding, which nothing here does, so saying so beats sending nothing.)
    NotIPv4,
}

pub fn destination(local: &Localness, ip: IpAddr) -> Destination {
    match ip {
        IpAddr::V6(_) => Destination::NotIPv4,
        IpAddr::V4(_) => match broadcast_of(local, ip) {
            Some(b) => Destination::Broadcast(b),
            None => Destination::NoPrefix,
        },
    }
}

/// Parse `name=mac,name=mac` — the same comma shape `--servers` uses.  Any pair
/// that does not parse is skipped and named by the caller rather than trusted
/// silently, so a typo costs a missing button and a journal line, never a packet
/// to an invented address.
pub fn parse_targets(raw: &str) -> (Vec<Target>, Vec<String>) {
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    for pair in raw.split(',') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let mut parts = pair.splitn(2, '=');
        let (name, mac) = (parts.next(), parts.next());
        match (name.map(str::trim), mac.map(str::trim)) {
            (Some(name), Some(mac)) if !name.is_empty() => {
                match Mac::parse(mac) {
                    Some(m) => out.push(Target {
                        name: name.to_string(),
                        mac: m,
                    }),
                    None => skipped.push(pair.to_string()),
                }
            }
            _ => skipped.push(pair.to_string()),
        }
    }
    (out, skipped)
}

/// The three flags, from wherever the argv loop is standing.  Returns the index of
/// the last argument consumed, as `servers::parse_flags` does.
pub fn parse_flags(
    argv: &[String],
    i: usize,
    port: &mut u16,
    token: &mut String,
    min_interval: &mut u64,
) -> usize {
    let Some(v) = argv.get(i + 1) else { return i };
    match argv[i].as_str() {
        "--wake-port" => {
            if let Ok(p) = v.trim().parse::<u16>() {
                *port = p;
            } else {
                eprintln!("network-status: ignoring --wake-port {v:?}, keeping {port}");
            }
        }
        "--wake-min-interval" => {
            if let Ok(s) = v.trim().parse::<u64>() {
                *min_interval = s;
            } else {
                eprintln!(
                    "network-status: ignoring --wake-min-interval {v:?}, keeping {min_interval}"
                );
            }
        }
        // Whitespace is trimmed and nothing else: the token comes from a sops key
        // read at build time, and a trailing newline there would silently never
        // match the header the door sends.
        "--wake-token" => *token = v.trim().to_string(),
        _ => {}
    }
    i + 1
}

/// Why a target cannot be woken, as one sentence — shared by the row and the
/// endpoint so the two can never explain the same absence differently.
pub fn refusal_reason(local: &Localness, ip: IpAddr) -> Option<String> {
    match destination(local, ip) {
        Destination::Broadcast(_) => None,
        Destination::NoPrefix => Some("no --vlan prefix the router was told about contains it".into()),
        Destination::NotIPv4 => Some("IPv6 has no broadcast address to send a magic packet to".into()),
    }
}

/// `POST /api/wake/<name>`.
///
/// The order is the contract, and each refusal is its own status so an operator
/// can tell which half failed:
///
///   * `404` — the verb is off (`no --wake`).  An endpoint that answers 200 with
///     nothing sent would read as a wake that worked; this is the same rule as
///     `/api/servers`' empty-list 404.
///   * `403` — no `X-Status-Token`, or one that does not match `--wake-token`.
///     An empty configured token authorises nothing (`token_matches`), so a unit
///     started with a missing secret is reachable and never succeeds, and the
///     startup line says so.
///   * `400` — the name is in no `--servers` row.  The wake list gives the MAC and
///     the server list gives the address whose prefix gives the destination, so a
///     name on one list and not the other has no destination to name — the two
///     lists are checked against each other at request time rather than silently
///     diverging.
///   * `429` — inside `--wake-min-interval` of the last packet to this name.
///   * `200` — sent, with the MAC, destination and port printed so the journal and
///     the page agree about what left the box.
pub fn handler(
    args: &Args,
    state: &State,
    name: &str,
    headers: &HashMap<String, String>,
) -> common_web::Reply {
    send_handler(args, state, name, headers, &send)
}

/// `handler` with the socket behind a seam, so the suite and `cargo test` can
/// drive every refusal and the rate limit without a broadcast leaving the box —
/// and without a sandboxed nix build failing on `sendto`.
pub fn send_handler(
    args: &Args,
    state: &State,
    name: &str,
    headers: &HashMap<String, String>,
    send: &dyn Fn(Mac, Ipv4Addr, u16) -> Result<(), String>,
) -> common_web::Reply {
    let err = |s: &str| common_web::Reply::json(400, &format!(r#"{{"error":{}}}"#, quoted(s)));

    if args.wake.is_empty() {
        return common_web::Reply::json(404, r#"{"error":"wake disabled (no --wake)"}"#);
    }
    let token = headers
        .get("x-status-token")
        .map(|s| s.trim())
        .unwrap_or_default();
    if !token_matches(&args.wake_token, token) {
        return common_web::Reply::json(
            403,
            r#"{"error":"not authorised (X-Status-Token required)"}"#,
        );
    }
    let Some(target) = args.wake.iter().find(|t| t.name == name) else {
        return err(&format!("no --wake row for {name:?}"));
    };
    let Some(server) = args.servers.iter().find(|s| s.name == name) else {
        return err(&format!("{name} is in --wake but not in --servers, so it has no address to broadcast to"));
    };
    let dest = match destination(&args.local_nets, server.ip) {
        Destination::Broadcast(b) => b,
        other => {
            // The same sentence the row's tooltip gives, so the button and the
            // table never disagree about why there is no button.
            let why = match other {
                Destination::NotIPv4 => "IPv6 has no broadcast address to send a magic packet to",
                _ => "no --vlan prefix the router was told about contains it",
            };
            return err(&format!("{name}: {why}"));
        }
    };

    let now = now_ts();
    {
        let seen = state.wake_last.lock().unwrap();
        if let Some(prev) = seen.get(name) {
            let wait = (now - prev).max(0) as u64;
            if wait < args.wake_min_interval {
                let left = args.wake_min_interval - wait;
                return common_web::Reply::json(
                    429,
                    &format!(
                        r#"{{"error":{},"retry_after":{}}}"#,
                        quoted(&format!("{name} was woken {wait}s ago; try again in {left}s")),
                        left
                    ),
                );
            }
        }
    }

    match send(target.mac, dest, args.wake_port) {        Ok(()) => {
            state
                .wake_last
                .lock()
                .unwrap()
                .insert(name.to_string(), now);
            // The audit line. This verb's only record is the journal, so it names
            // who was woken, with what, and to where — the one thing an operator
            // asks afterwards when the box did not come up.
            eprintln!(
                "network-status: wake {name} mac={} dest={}:{} (magic packet sent)",
                target.mac, dest, args.wake_port
            );
            common_web::Reply::json(
                200,
                &format!(
                    r#"{{"ok":true,"name":{},"mac":{},"dest":{},"port":{},"sent":{}}}"#,
                    quoted(name),
                    quoted(&target.mac.to_string()),
                    quoted(&dest.to_string()),
                    args.wake_port,
                    now
                ),
            )
        }
        // The OS's own words, verbatim — the same rule as a refused dial: the
        // failure is this box's measurement, and an operator needs its text.
        Err(e) => {
            eprintln!("network-status: wake {name} failed: {e}");
            common_web::Reply::json(
                500,
                &format!(r#"{{"ok":false,"error":{}}}"#, quoted(&e)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac(s: &str) -> Mac {
        Mac::parse(s).expect("test mac")
    }

    /// The `--vlan` list as the binary builds it: `Localness::new` takes bare
    /// CIDRs (`--local-prefix`) and refuses a `name=cidr` pair, so the labelled
    /// form goes through `add_named` — the same two steps `args::parse` runs.
    fn local(specs: &[&str]) -> Localness {
        let mut l = Localness::new(&[]);
        l.add_named(&specs.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        l
    }

    #[test]
    fn a_mac_is_six_hex_pairs_or_nothing() {
        assert_eq!(Mac::parse("c8:d3:ff:a5:b2:25").map(|m| m.to_string()), Some("c8:d3:ff:a5:b2:25".into()));
        // Upper case parses and renders lower, because that is how the lease file
        // and the packet both spell it.
        assert_eq!(Mac::parse("C8:D3:FF:A5:B2:25").map(|m| m.to_string()), Some("c8:d3:ff:a5:b2:25".into()));
        // Five or seven groups, an empty group, a non-hex digit, an empty string,
        // or a bare name: all refused, none of them becoming zeros.
        for bad in ["c8:d3:ff:a5:b2", "c8:d3:ff:a5:b2:25:00", "c8::d3", "gg:00:00:00:00:00", "", "nas"] {
            assert_eq!(Mac::parse(bad), None, "{bad} is not a MAC");
        }
    }

    #[test]
    fn the_packet_is_the_published_layout() {
        let p = magic_packet(mac("08:00:27:12:34:56"));
        assert_eq!(p.len(), 102, "6 sync bytes + 16 copies of 6");
        assert_eq!(&p[..6], &[0xff; 6], "the sync stream");
        for i in 0..16 {
            assert_eq!(&p[6 + i * 6..12 + i * 6], &[8, 0, 0x27, 0x12, 0x34, 0x56], "copy {i}");
        }
    }

    #[test]
    fn the_broadcast_is_the_prefix_it_was_told_about() {
        // The derivation the whole feature hangs on: 10.3.1.20 inside 10.3.1.0/24
        // is 10.3.1.255, which is what a switch with no entry for a sleeping NIC
        // floods to every port.
        let l = local(&["vlan225=10.3.1.0/24"]);
        assert_eq!(
            broadcast_of(&l, "10.3.1.20".parse().unwrap()),
            Some("10.3.1.255".parse().unwrap())
        );
        // The narrowest match wins, so a /25 inside a /24 gives the /25's own
        // broadcast — the same rule the lease table's network column uses.
        let two = local(&["vlan225=10.3.1.0/24", "small=10.3.1.0/25"]);
        assert_eq!(
            broadcast_of(&two, "10.3.1.10".parse().unwrap()),
            Some("10.3.1.127".parse().unwrap())
        );
        assert_eq!(
            broadcast_of(&two, "10.3.1.200".parse().unwrap()),
            Some("10.3.1.255".parse().unwrap())
        );
        // A /22's broadcast is not a /24's.
        let big = local(&["wide=10.3.0.0/22"]);
        assert_eq!(
            broadcast_of(&big, "10.3.1.20".parse().unwrap()),
            Some("10.3.3.255".parse().unwrap())
        );
    }

    #[test]
    fn an_unknown_prefix_or_a_v6_address_sends_nothing() {
        // No prefix describes the address, so its mask is not knowable here and
        // neither is its broadcast — `NoPrefix`, and the row shows no button with
        // that sentence beside it.  Inventing `255.255.255.255` would be the lie.
        let l = local(&["vlan225=10.3.1.0/24"]);
        assert!(broadcast_of(&l, "10.9.9.9".parse().unwrap()).is_none());
        assert!(matches!(
            destination(&l, "10.9.9.9".parse().unwrap()),
            Destination::NoPrefix
        ));
        // IPv6 has no broadcast address at all.
        assert!(matches!(
            destination(&l, "fd99::20".parse().unwrap()),
            Destination::NotIPv4
        ));
        assert_eq!(
            refusal_reason(&l, "10.9.9.9".parse().unwrap()),
            Some("no --vlan prefix the router was told about contains it".into())
        );
        // A /32 has no host bits, so its "broadcast" would be the host address.
        let one = local(&["host=10.3.1.20/32"]);
        assert!(broadcast_of(&one, "10.3.1.20".parse().unwrap()).is_none());
    }

    #[test]
    fn parse_targets_names_what_it_refused() {
        let (t, s) = parse_targets("services1=c8:d3:ff:a5:b2:25,nas=3c:a8:2a:a0:23:45");
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].name, "services1");
        assert!(s.is_empty());
        // A missing MAC, a missing name, a bad MAC and a bare word are each
        // reported, and the good pairs still land.
        let (t, s) = parse_targets("aibox=84:47:09:40:d2:25,bad=,=aa:bb:cc:dd:ee:ff,nas=zz");
        assert_eq!(t.len(), 1);
        assert_eq!(s.len(), 3, "{s:?}");
    }

    #[test]
    fn the_wake_flags_say_when_they_are_ignored() {
        let argv: Vec<String> = ["--wake-port", "nope", "--wake-min-interval", "soon", "--wake-token", " s3cret "]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut port = 9u16;
        let mut token = String::new();
        let mut gap = 10u64;
        assert_eq!(parse_flags(&argv, 0, &mut port, &mut token, &mut gap), 1);
        assert_eq!(port, 9, "a malformed port must not become zero");
        assert_eq!(parse_flags(&argv, 2, &mut port, &mut token, &mut gap), 3);
        assert_eq!(gap, 10, "and a malformed interval keeps its default");
        assert_eq!(parse_flags(&argv, 4, &mut port, &mut token, &mut gap), 5);
        // Trimmed, because a sops value with a trailing newline would otherwise
        // never match the header the door sends.
        assert_eq!(token, "s3cret");
        // A flag with no value at all consumes nothing.
        let last = vec!["--wake-port".to_string()];
        assert_eq!(parse_flags(&last, 0, &mut port, &mut token, &mut gap), 0);
    }

    #[test]
    fn the_endpoint_is_off_without_the_flag_and_says_so() {
        let mut args = crate::model::tests::test_args();
        args.wake = Vec::new();
        args.wake_token = "s3cret".into();
        let state = State::new(&[], None);
        let mut h = HashMap::new();
        h.insert("x-status-token".to_string(), "s3cret".to_string());
        let r = send_handler(&args, &state, "services1", &h, &never_send);
        assert_eq!(r.status, 404, "not 200 with nothing sent");
        assert!(String::from_utf8_lossy(&r.body).contains("no --wake"));
    }

    #[test]
    fn the_endpoint_refuses_without_the_doors_header() {
        let args = wake_args(&["services1=c8:d3:ff:a5:b2:25"], "s3cret");
        let state = State::new(&[], None);
        let empty = HashMap::new();
        let r = send_handler(&args, &state, "services1", &empty, &never_send);
        assert_eq!(r.status, 403, "no header: not authorised");
        let mut wrong = HashMap::new();
        wrong.insert("x-status-token".to_string(), "guess".to_string());
        assert_eq!(send_handler(&args, &state, "services1", &wrong, &never_send).status, 403);
        // And an unset token authorises nothing, even against an empty header —
        // the shape that would otherwise read as "authorised".
        let unset = wake_args(&["services1=c8:d3:ff:a5:b2:25"], "");
        assert_eq!(send_handler(&unset, &state, "services1", &empty, &never_send).status, 403);
    }

    #[test]
    fn a_name_on_one_list_only_is_refused_with_the_reason() {
        let args = wake_args(&["services1=c8:d3:ff:a5:b2:25"], "s3cret");
        let state = State::new(&[], None);
        let mut h = HashMap::new();
        h.insert("x-status-token".to_string(), "s3cret".to_string());
        // In --servers but not --wake: the row has no button, and dialling the
        // endpoint anyway is refused rather than waking nothing silently.
        let r = send_handler(&args, &state, "aibox", &h, &never_send);
        assert_eq!(r.status, 400, "{:?}", String::from_utf8_lossy(&r.body));
        assert!(String::from_utf8_lossy(&r.body).contains("no --wake row"));
    }

    #[test]
    fn a_target_with_no_prefix_is_refused_rather_than_broadcasting_blindly() {
        // `nas=…` in --wake, 10.3.1.6 in --servers, but no --vlan covering it:
        // there is no mask to derive a broadcast from, so the row shows no button
        // and the endpoint says the same sentence rather than guessing 255.255.255.255.
        let mut args = wake_args(&["nas=3c:a8:2a:a0:23:45"], "s3cret");
        args.local_nets = local(&["vlan226=10.3.2.0/24"]);
        let state = State::new(&[], None);
        let mut h = HashMap::new();
        h.insert("x-status-token".to_string(), "s3cret".to_string());
        let r = send_handler(&args, &state, "nas", &h, &never_send);
        assert_eq!(r.status, 400);
        assert!(
            String::from_utf8_lossy(&r.body).contains("no --vlan prefix"),
            "{:?}",
            String::from_utf8_lossy(&r.body)
        );
    }

    #[test]
    fn a_second_wake_inside_the_window_is_refused() {
        // The brake on a double-click.  The clock is the router's own, so the
        // assertion needs an interval wide enough that the two calls land inside
        // it; `retry_after` is what the page counts down.
        let mut args = wake_args(&["services1=c8:d3:ff:a5:b2:25"], "s3cret");
        args.wake_min_interval = 3600;
        let state = State::new(&[], None);
        let mut h = HashMap::new();
        h.insert("x-status-token".to_string(), "s3cret".to_string());
        let first = send_handler(&args, &state, "services1", &h, &always_send);
        assert_eq!(first.status, 200, "{:?}", String::from_utf8_lossy(&first.body));
        let body = String::from_utf8_lossy(&first.body).into_owned();
        assert!(body.contains("\"dest\":\"10.3.1.255\""), "the directed broadcast of the prefix the router was told about: {body}");
        assert!(body.contains("\"port\":9"), "{body}");
        let second = send_handler(&args, &state, "services1", &h, &always_send);
        assert_eq!(second.status, 429);
        let body = String::from_utf8_lossy(&second.body).into_owned();
        assert!(body.contains("\"retry_after\""), "{body}");
        // A different name is a different target and is not held back.
        args.wake.push(Target {
            name: "aibox".into(),
            mac: mac("84:47:09:40:d2:25"),
        });
        args.servers.push(crate::servers::ServerTarget {
            name: "aibox".into(),
            ip: "10.3.1.32".parse().unwrap(),
        });
        assert_eq!(send_handler(&args, &state, "aibox", &h, &always_send).status, 200);
    }

    #[test]
    fn a_failed_send_carries_the_kernels_words_and_records_nothing() {
        // A send that fails must not stamp the rate limiter, or a box whose route
        // is down would be held off for `--wake-min-interval` as though it had
        // been woken.  The OS's own text is the body, verbatim.
        let args = wake_args(&["services1=c8:d3:ff:a5:b2:25"], "s3cret");
        let state = State::new(&[], None);
        let mut h = HashMap::new();
        h.insert("x-status-token".to_string(), "s3cret".to_string());
        let r = send_handler(&args, &state, "services1", &h, &|_, _, _| Err("sendto 10.3.1.255:9: Network is unreachable".into()));
        assert_eq!(r.status, 500);
        let body = String::from_utf8_lossy(&r.body).into_owned();
        assert!(body.contains("Network is unreachable"), "{body}");
        assert!(state.wake_last.lock().unwrap().is_empty(), "a failed send is not a wake");
        // And the next attempt is not held back by it.
        assert_eq!(send_handler(&args, &state, "services1", &h, &always_send).status, 200);
    }

    /// A `--wake` list and the matching `--servers` row, on the prefix the flake
    /// declares — the shape `machines/gw/network-status.nix` passes.
    fn wake_args(pairs: &[&str], token: &str) -> Args {
        let mut args = crate::model::tests::test_args();
        let mut targets = Vec::new();
        for p in pairs {
            let (mut t, _skipped) = parse_targets(p);
            targets.append(&mut t);
        }
        args.wake = targets;
        args.wake_token = token.to_string();
        args.wake_port = 9;
        args.wake_min_interval = 0;
        args.local_nets = local(&["vlan225=10.3.1.0/24"]);
        args.servers = vec![
            crate::servers::ServerTarget {
                name: "services1".into(),
                ip: "10.3.1.20".parse().unwrap(),
            },
            crate::servers::ServerTarget {
                name: "nas".into(),
                ip: "10.3.1.6".parse().unwrap(),
            },
        ];
        args
    }

    /// The seam's two answers: no packet ever leaves the box in a unit test,
    /// whether the send is reached at all.
    fn never_send(_m: Mac, _d: Ipv4Addr, _p: u16) -> Result<(), String> {
        panic!("the endpoint must not reach send() on this path");
    }

    fn always_send(_m: Mac, _d: Ipv4Addr, _p: u16) -> Result<(), String> {
        Ok(())
    }
}
