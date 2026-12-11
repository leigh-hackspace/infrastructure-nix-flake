//! The declared side: what the flake's tables promise, as the census reads it.
//!
//! This is the *only* module that decides what a fact is supposed to be, and the rule
//! it follows is the one `docs/llm-hub.md` and `common/llm-hub-endpoints.nix` state for
//! the inference inventory: **the flake supplies the rows, nothing here guesses them**.
//! Every field is rendered by `machines/services4/census.nix` out of the network's own
//! DATA tables (`common/hosts.nix`, `common/dns-records.nix`, `common/vlans.nix`,
//! `common/int-dns.nix`, `common/front-door.nix`, `common/ssh-known-hosts.nix`), and the
//! DNS half arrives as the *text* the router itself writes — `common/../gw/lib/network-tables.nix`'s
//! `recordsHosts` and `intHosts`, the two files dnsmasq is started with. So `declared` is
//! not this crate's reading of the tables; it is the router's own rendering of them, and
//! a disagreement between `declared` and `measured` means the box answering is not
//! running the evaluation this box was built from (AGENTS.md rule 20's divergence, from
//! the client's seat) or DNS is lying about a name.
//!
//! Parsing is strict on purpose: a missing field is an error at startup, not an empty
//! list at verdict time. An absent `networks` list would mean "dial nothing", which
//! would present as 200 grey `unknown` rows — the "check that is red by design is worse
//! than no check" failure in reverse, a check that is grey by accident.

use common_json::parse;
use common_json::Json;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::str::FromStr;

/// One declared name and the addresses it is supposed to answer with.
///
/// `addresses` is a *set* because a name legitimately has three (the door's IPv4,
/// public IPv6 and ULA), and `expected_a` is the IPv4 among them — the one thing an `A`
/// query can confirm on its own.
#[derive(Debug, Clone)]
pub struct Expected {
    /// The FQDN as the router's hosts file spells it, e.g. `mqtt.int.leighhack.org`.
    pub fqdn: String,
    /// Which table the row came from: `reservation` or `int-vhost`. It is on the row
    /// because the two files are rendered from different tables and a name in both is
    /// the two tables saying the same thing twice — which is worth being able to see.
    pub table: &'static str,
    /// Every address on the name's lines, in the order the hosts file listed them.
    pub addresses: Vec<String>,
}

/// A device the router hands a fixed address to (`common/dns-records.nix`).
#[derive(Debug, Clone)]
pub struct Reservation {
    pub name: String,
    pub ipv4: String,
    pub ipv6: Vec<String>,
}

/// A `*.int` name the front door serves (`common/front-door.nix`, one row per name).
#[derive(Debug, Clone)]
pub struct DoorRow {
    /// The vhost's own FQDN, as the row's key spells it — not a label plus a zone.
    pub fqdn: String,
    pub acl: String,
    /// Whether the `nginx-sso` gate fronts it, which is what decides whether a `401`
    /// is the expected answer rather than a failure (see `verdict::expect_for`).
    pub sso: bool,
    pub anubis: bool,
    /// `local`, `origin` or a `proxy_pass` URL — recorded as provenance on the row.
    pub upstream: String,
}

/// A pinned host key (`common/ssh-known-hosts.nix`, one row per key type).
#[derive(Debug, Clone)]
pub struct HostKey {
    /// The table's own key, e.g. `services1-ed25519` — the label a person greps for.
    pub label: String,
    /// The single address the row pins. A row naming several host names (github.com's
    /// published list) is skipped at render time, because the census only dials
    /// addresses inside `networks` (see `Rows::may_dial`).
    pub address: String,
    /// `ssh-ed25519` / `ssh-rsa` — the type `ssh-keyscan -t` is asked for.
    pub key_type: String,
    /// The base64 blob, without the type prefix: what a scan is compared against.
    pub blob: String,
}

/// A name whose caller dials a **socket** rather than HTTP (rule 24's third class),
/// with the port this box's module declares for it.
#[derive(Debug, Clone)]
pub struct Socket {
    pub fqdn: String,
    /// The box `int-dns.nix`'s `via` names, resolved to its address by the module.
    pub address: String,
    /// Declared in `machines/services4/census.nix` — the one number here that is not
    /// in a shared table, because no shared table carries a port for a name. `load`
    /// refuses a socket whose name `int-dns.nix` does not list in `answeredBy`, so the
    /// port cannot float free of the table it qualifies.
    pub port: u16,
}

/// Every fact the census will check, as rendered by the flake.
#[derive(Debug)]
pub struct Rows {
    /// `CONFIG.LOCAL_DOMAIN` — the zone dnsmasq is authoritative for, and therefore
    /// the suffix on every FQDN in the two hosts files.
    pub zone: String,
    /// The router's address: the one resolver every DNS check asks. It is an address,
    /// never a name, for the reason `common/front-door.nix` gives for every upstream —
    /// a census that resolves the name it is checking has started a loop.
    pub dns: String,
    /// `doorAddresses` — the door's IPv4 plus its IPv6 halves, in the hosts file's
    /// order. The `*.int` names' `declared` value.
    pub door_addresses: Vec<String>,
    /// `localPrefixes` — every prefix that counts as inside the network. Two jobs: the
    /// bound on what this process may dial (`may_dial`), and the reason the units can
    /// carry `IPAddressDeny=any` and mean it.
    pub networks: Vec<String>,
    /// Every declared name and its addresses, from the router's two hosts files.
    pub expected: Vec<Expected>,
    pub reservations: Vec<Reservation>,
    pub door_rows: Vec<DoorRow>,
    pub host_keys: Vec<HostKey>,
    pub sockets: Vec<Socket>,
}

impl Rows {
    /// Read the rendered rows file. A missing or unparseable file is an error, never an
    /// empty set: the point of a generated file is that nothing hand-edited it, so a
    /// broken one means the unit's `--rows` path or the flake is wrong, and answering
    /// "no facts" would report a green pass over an empty network.
    pub fn load(path: &str) -> Result<Rows, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("{path}: {e} (rendered by the flake — see crates/census/README.md)"))?;
        let doc = parse(&text).map_err(|e| format!("{path}: {e}"))?;
        Rows::from_json(&doc).map_err(|e| format!("{path}: {e}"))
    }

    /// The part of [`Rows::load`] that is a pure function of a parsed document, so the
    /// refusals are testable without a file.
    pub fn from_json(doc: &Json) -> Result<Rows, String> {
        let zone = req_str(doc, "zone")?;
        let dns = req_ip(doc, "dns")?;
        let door_addresses = req_ips(doc, "doorAddresses")?;
        let networks = req_ips_cidr(doc, "networks")?;
        if networks.is_empty() {
            // Refused rather than tolerated: an empty bound means `may_dial` is false
            // for everything, so every measured row would be `unknown` and the page
            // would look like an outage on a network that is fine.
            return Err("networks is empty (common/vlans.nix's `localPrefixes` rendered to nothing)".into());
        }
        if door_addresses.is_empty() {
            return Err("doorAddresses is empty (`gw` is not answering any of common/vlans.nix's addresses)".into());
        }

        let mut expected: Vec<Expected> = Vec::new();
        expected.extend(parse_hosts(&req_str(doc, "recordsHosts")?, "reservation")?);
        expected.extend(parse_hosts(&req_str(doc, "intVhostHosts")?, "int-vhost")?);
        expected.sort_by(|a, b| a.fqdn.cmp(&b.fqdn).then(a.table.cmp(b.table)));

        let reservations = parse_reservations(doc.get("reservations").ok_or("no `reservations` array")?)?;
        let door_rows = parse_door_rows(doc.get("doorRows").ok_or("no `doorRows` array")?)?;
        let host_keys = parse_host_keys(doc.get("hostKeys").ok_or("no `hostKeys` array")?)?;
        let sockets = parse_sockets(doc.get("sockets").ok_or("no `sockets` array")?)?;

        // A socket port for a name the DNS table does not answer with a box's address
        // is a port attached to nothing: the row would check a socket whose name nobody
        // dials. Refused here so the module cannot grow one silently.
        for s in sockets.iter() {
            let answered = expected
                .iter()
                .any(|e| e.fqdn == s.fqdn && e.table == "int-vhost");
            if !answered {
                return Err(format!(
                    "socket {}:{} names no `answeredBy` row in common/int-dns.nix",
                    s.fqdn, s.port
                ));
            }
        }

        Ok(Rows {
            zone,
            dns,
            door_addresses,
            networks,
            expected,
            reservations,
            door_rows,
            host_keys,
            sockets,
        })
    }

    /// The declared `A` answer for a name: its single IPv4, when it has exactly one.
    /// `None` means the name has no IPv4 line at all (a v6-only row) or has two, which
    /// no `A` query can disambiguate — and `check` reports that as a structural finding
    /// rather than dialing.
    pub fn expected_a(&self, fqdn: &str) -> Option<&str> {
        let mut ipv4s = self
            .expected
            .iter()
            .filter(|e| e.fqdn == fqdn)
            .flat_map(|e| e.addresses.iter())
            .filter(|a| a.parse::<IpAddr>().map(|i| i.is_ipv4()).unwrap_or(false));
        let first = ipv4s.next()?;
        if ipv4s.next().is_some() {
            return None;
        }
        Some(first.as_str())
    }

    /// Every declared address for a name, de-duplicated across the two hosts files
    /// while keeping the order the files listed them in — the set an `AAAA` answer is
    /// compared against.
    pub fn expected_addrs(&self, fqdn: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in self.expected.iter().filter(|e| e.fqdn == fqdn) {
            for a in e.addresses.iter() {
                if !out.contains(a) {
                    out.push(a.clone());
                }
            }
        }
        out
    }

    /// Every name the tables map **to** this address, sorted.
    ///
    /// The forward direction is one name to many addresses; this is the reverse, and the
    /// reason it exists is that it is *not* one address to one name. `10.3.1.20` is
    /// `services1.int.leighhack.org` (a reservation) and `mqtt.int.leighhack.org` (an
    /// `answeredBy` row, whose whole design is to point a second name at a box that is
    /// already named) — so a PTR check that demanded one specific name was red on a
    /// correctly configured router, because a PTR answer is a single name and dnsmasq
    /// picks which of the declared set to give back. Measured on the first pass, 2026-12-03.
    ///
    /// Sorted so the declared string, the page and `/metrics` are stable across passes.
    pub fn names_for_addr(&self, address: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .expected
            .iter()
            .filter(|e| e.addresses.iter().any(|a| a == address))
            .map(|e| e.fqdn.clone())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Is this address inside a prefix the network declares? This is the census's
    /// blast radius: no job is ever built for an address outside `networks`, which is
    /// what makes `IPAddressDeny=any` on the units a restatement of the code rather
    /// than a hope. An unparseable address is refused rather than dialed.
    pub fn may_dial(&self, addr: &str) -> bool {
        match IpAddr::from_str(addr) {
            Ok(ip) => self.networks.iter().any(|p| in_prefix(&ip, p)),
            Err(_) => false,
        }
    }

    /// The names whose `A` answer is checked, one entry per distinct FQDN.
    pub fn fqdns(&self) -> Vec<String> {
        let mut seen: BTreeMap<String, ()> = BTreeMap::new();
        for e in self.expected.iter() {
            seen.entry(e.fqdn.clone()).or_insert(());
        }
        seen.into_keys().collect()
    }
}

// --- the strict accessors -------------------------------------------------------------
//
// Each one names the field it wanted in its error, because the failure is always "the
// flake rendered a file this version does not expect" and the reader has to be told
// which field, not just that something was missing.

fn req_str(doc: &Json, key: &str) -> Result<String, String> {
    doc.get(key)
        .and_then(|j| j.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("`{key}` is missing or not a string"))
}

fn req_ip(doc: &Json, key: &str) -> Result<String, String> {
    let s = req_str(doc, key)?;
    IpAddr::from_str(&s).map_err(|e| format!("`{key}` is not an address: {s} ({e})"))?;
    Ok(s)
}

fn req_ips(doc: &Json, key: &str) -> Result<Vec<String>, String> {
    let items = doc
        .get(key)
        .and_then(|j| j.as_array())
        .ok_or_else(|| format!("`{key}` is missing or not an array"))?;
    items
        .iter()
        .map(|j| {
            let s = j.as_str().ok_or_else(|| format!("`{key}` has a non-string entry"))?;
            IpAddr::from_str(s).map_err(|e| format!("`{key}` entry is not an address: {s} ({e})"))?;
            Ok(s.to_string())
        })
        .collect()
}

fn req_ips_cidr(doc: &Json, key: &str) -> Result<Vec<String>, String> {
    let items = doc
        .get(key)
        .and_then(|j| j.as_array())
        .ok_or_else(|| format!("`{key}` is missing or not an array"))?;
    items
        .iter()
        .map(|j| {
            let s = j.as_str().ok_or_else(|| format!("`{key}` has a non-string entry"))?;
            if !s.contains('/') {
                return Err(format!("`{key}` entry is not a CIDR prefix: {s}"));
            }
            Ok(s.to_string())
        })
        .collect()
}

fn row_str(row: &Json, key: &str, what: &str) -> Result<String, String> {
    row.get(key)
        .and_then(|j| j.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("{what} has no string `{key}`"))
}

fn row_ip(row: &Json, key: &str, what: &str) -> Result<String, String> {
    let s = row_str(row, key, what)?;
    IpAddr::from_str(&s).map_err(|e| format!("{what}: `{key}` is not an address: {s} ({e})"))?;
    Ok(s)
}

// --- the two hosts files --------------------------------------------------------------

/// Read one of the router's hosts files: `<address> <fqdn> [alias]` per line, one line
/// per address, exactly as `network-tables.nix` renders it. Grouped by FQDN, in the
/// file's own line order, so the row's `declared` list is the file's order and not a
/// sorted re-spelling of it.
fn parse_hosts(text: &str, table: &'static str) -> Result<Vec<Expected>, String> {
    let mut order: Vec<String> = Vec::new();
    let mut by_fqdn: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        // Tabs *and* spaces: `recordsHosts` separates with a space and `intHosts` with
        // a tab, and both are dnsmasq's `addn-hosts` syntax. The distinction is not
        // worth a branch that could get the two files mixed up.
        let mut parts = line.split_whitespace();
        let addr = parts.next().unwrap_or_default();
        let fqdn = parts.next().unwrap_or_default();
        if fqdn.is_empty() {
            return Err(format!("hosts line {}: `{line}` has no name", n + 1));
        }
        IpAddr::from_str(addr)
            .map_err(|e| format!("hosts line {}: `{addr}` is not an address: {e}", n + 1))?;
        if !by_fqdn.contains_key(fqdn) {
            order.push(fqdn.to_string());
        }
        let list = by_fqdn.entry(fqdn.to_string()).or_default();
        if !list.iter().any(|a| a == addr) {
            list.push(addr.to_string());
        }
    }
    Ok(order
        .into_iter()
        .map(|fqdn| Expected {
            table,
            addresses: by_fqdn.remove(&fqdn).unwrap_or_default(),
            fqdn,
        })
        .collect())
}

// --- the remaining tables -------------------------------------------------------------

fn parse_reservations(items: &Json) -> Result<Vec<Reservation>, String> {
    let rows = items
        .as_array()
        .ok_or_else(|| "`reservations` is not an array".to_string())?;
    let mut out = Vec::new();
    for r in rows {
        let name = row_str(r, "name", "reservation")?;
        let ipv4 = row_ip(r, "ipv4", &name)?;
        let ipv6 = match r.get("ipv6") {
            Some(j) => j
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|s| {
                            let s = s.as_str().unwrap_or_default().to_string();
                            IpAddr::from_str(&s)
                                .map_err(|e| format!("{name}: ipv6 is not an address: {s} ({e})"))?;
                            Ok(s)
                        })
                        .collect::<Result<Vec<_>, String>>()
                })
                .transpose()?
                .unwrap_or_default(),
            None => Vec::new(),
        };
        out.push(Reservation {
            name,
            ipv4,
            ipv6,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn parse_door_rows(items: &Json) -> Result<Vec<DoorRow>, String> {
    let rows = items
        .as_array()
        .ok_or_else(|| "`doorRows` is not an array".to_string())?;
    let mut out = Vec::new();
    for r in rows {
        let fqdn = row_str(r, "fqdn", "door row")?;
        if !fqdn.contains('.') {
            // A bare label would be a name plus a guessed suffix, which is two facts
            // about one vhost (the reason `common/int-dns.nix` refuses to spell the
            // zone out — and the reason this row keeps the FQDN the key wrote).
            return Err(format!("door row `{fqdn}` is a label, not the vhost name the table keys on"));
        }
        out.push(DoorRow {
            upstream: row_str(r, "upstream", &fqdn)?,
            acl: row_str(r, "acl", &fqdn)?,
            fqdn,
            sso: r.get("sso").and_then(|j| j.as_bool()).unwrap_or(false),
            anubis: r.get("anubis").and_then(|j| j.as_bool()).unwrap_or(false),
        });
    }
    out.sort_by(|a, b| a.fqdn.cmp(&b.fqdn));
    Ok(out)
}

fn parse_host_keys(items: &Json) -> Result<Vec<HostKey>, String> {
    let rows = items
        .as_array()
        .ok_or_else(|| "`hostKeys` is not an array".to_string())?;
    let mut out = Vec::new();
    for r in rows {
        let label = row_str(r, "label", "host key")?;
        let address = row_ip(r, "address", &label)?;
        let key_type = row_str(r, "keyType", &label)?;
        let blob = row_str(r, "blob", &label)?;
        if blob.split_whitespace().count() != 1 {
            return Err(format!("{label}: `blob` must be one base64 token"));
        }
        out.push(HostKey {
            label,
            address,
            key_type,
            blob,
        });
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(out)
}

fn parse_sockets(items: &Json) -> Result<Vec<Socket>, String> {
    let rows = items
        .as_array()
        .ok_or_else(|| "`sockets` is not an array".to_string())?;
    let mut out = Vec::new();
    for r in rows {
        let fqdn = row_str(r, "fqdn", "socket")?;
        let address = row_ip(r, "address", &fqdn)?;
        let port = r
            .get("port")
            .and_then(|j| j.as_u64())
            .ok_or_else(|| format!("{fqdn}: `port` is missing or not a number"))?;
        if port == 0 || port > 65535 {
            return Err(format!("{fqdn}: port {port} is out of range"));
        }
        out.push(Socket {
            fqdn,
            address,
            port: port as u16,
        });
    }
    out.sort_by(|a, b| a.fqdn.cmp(&b.fqdn));
    Ok(out)
}

// --- prefixes -------------------------------------------------------------------------

/// Is `ip` inside `cidr` (`10.3.1.0/24`, `2001:8b0:1d14:225::/64`)?
///
/// Byte-wise over `IpAddr::octets()`, comparing `prefix` bits and masking the rest, so
/// an IPv4 address never matches a v6 prefix and vice versa (`IpAddr` keeps the two
/// families apart, and the length check enforces it again).
pub fn in_prefix(ip: &IpAddr, cidr: &str) -> bool {
    let (net, bits) = match cidr.split_once('/') {
        Some((n, b)) => (n, b),
        None => return false,
    };
    let Ok(prefix) = bits.parse::<u32>() else {
        return false;
    };
    let Ok(net) = IpAddr::from_str(net) else {
        return false;
    };
    // Two arms, not one tuple: `octets()` is `[u8; 4]` for v4 and `[u8; 16]` for v6, and
    // a `match` cannot return both. The length check per arm is what stops a v4 address
    // ever matching a v6 prefix, which `IpAddr` already keeps apart.
    match (ip, &net) {
        (IpAddr::V4(x), IpAddr::V4(y)) if prefix <= 32 => shares(x.octets(), y.octets(), prefix),
        (IpAddr::V6(x), IpAddr::V6(y)) if prefix <= 128 => shares(x.octets(), y.octets(), prefix),
        _ => false,
    }
}

/// The byte-wise test, generic over the two array lengths so both `octets()` shapes
/// reach it: whole bytes, then a masked final byte.
fn shares<const N: usize>(a: [u8; N], b: [u8; N], prefix: u32) -> bool {
    let bytes = (prefix / 8) as usize;
    let rest = prefix % 8;
    for i in 0..bytes {
        if a[i] != b[i] {
            return false;
        }
    }
    if rest == 0 {
        return true;
    }
    let mask = 0xffu8 << (8 - rest);
    a[bytes] & mask == b[bytes] & mask
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> Json {
        parse(text).expect("test fixture parses")
    }

    const MINIMAL: &str = r#"{
      "zone": "int.leighhack.org",
      "dns": "10.3.1.1",
      "doorName": "gw",
      "doorAddresses": ["10.3.1.1", "2001:8b0:1d14:225::1", "fd99:dead:beef:225d::1"],
      "networks": ["10.3.1.0/24", "10.3.2.0/24", "2001:8b0:1d14:225::/64"],
      "recordsHosts": "10.3.1.20 services1.int.leighhack.org services1\n2001:8b0:1d14:225::20 services1.int.leighhack.org services1\n",
      "intVhostHosts": "10.3.1.1\tstrata-services2.int.leighhack.org\n10.3.1.20\tmqtt.int.leighhack.org\n",
      "reservations": [{"name":"services1","vlan":225,"ipv4":"10.3.1.20","ipv6":["2001:8b0:1d14:225::20"]}],
      "doorRows": [{"fqdn":"strata-services2.int.leighhack.org","acl":"lan","sso":true,"anubis":false,"upstream":"origin"}],
      "hostKeys": [{"label":"services1-ed25519","address":"10.3.1.20","keyType":"ssh-ed25519","blob":"AAAAx"}],
      "sockets": [{"fqdn":"mqtt.int.leighhack.org","address":"10.3.1.20","port":1883}]
    }"#;

    #[test]
    fn rows_load_and_group_the_hosts_files() {
        let r = Rows::from_json(&json(MINIMAL)).expect("loads");
        assert_eq!(r.zone, "int.leighhack.org");
        assert_eq!(r.fqdns().len(), 3);
        // Two lines, one address each: the FQDN has three addresses in the real file
        // and the order is the file's.
        assert_eq!(
            r.expected_addrs("services1.int.leighhack.org"),
            vec!["10.3.1.20", "2001:8b0:1d14:225::20"]
        );
        assert_eq!(
            r.expected_a("services1.int.leighhack.org"),
            Some("10.3.1.20"),
            "exactly one IPv4 among the name's lines"
        );
        assert_eq!(r.expected_addrs("mqtt.int.leighhack.org"), vec!["10.3.1.20"]);
    }

    #[test]
    fn a_name_with_two_ipv4_lines_has_no_expected_a() {
        let r = Rows::from_json(&json(
            r#"{ "zone":"z","dns":"10.3.1.1","doorName":"gw","doorAddresses":["10.3.1.1"],
                "networks":["10.3.1.0/24"],
                "recordsHosts":"10.3.1.2 a.z\n10.3.1.3 a.z\n",
                "intVhostHosts":"","reservations":[],"doorRows":[],"hostKeys":[],"sockets":[] }"#,
        ))
        .expect("loads");
        assert_eq!(
            r.expected_a("a.z"),
            None,
            "two IPv4s for one name is not an A answer this can assert"
        );
    }

    #[test]
    fn may_dial_bound_is_the_networks_list() {
        let r = Rows::from_json(&json(MINIMAL)).expect("loads");
        assert!(r.may_dial("10.3.1.23"));
        assert!(r.may_dial("2001:8b0:1d14:225::20"));
        assert!(!r.may_dial("10.9.9.9"), "outside every declared block");
        assert!(!r.may_dial("8.8.8.8"), "never dial the internet");
        assert!(!r.may_dial("not-an-address"), "unparseable is refused, not dialed");
        assert!(
            !r.may_dial("2001:8b0:1d14:226::1"),
            "a /64 the network does not declare"
        );
    }

    #[test]
    fn empty_networks_is_refused_not_tolerated() {
        let e = Rows::from_json(&json(
            r#"{ "zone":"z","dns":"10.3.1.1","doorName":"gw","doorAddresses":["10.3.1.1"],
                "networks":[], "recordsHosts":"","intVhostHosts":"","reservations":[],
                "doorRows":[],"hostKeys":[],"sockets":[] }"#,
        ))
        .expect_err("must refuse");
        assert!(e.contains("networks is empty"), "{e}");
    }

    #[test]
    fn a_socket_naming_no_answered_by_row_is_refused() {
        let e = Rows::from_json(&json(
            r#"{ "zone":"z","dns":"10.3.1.1","doorName":"gw","doorAddresses":["10.3.1.1"],
                "networks":["10.3.1.0/24"], "recordsHosts":"","intVhostHosts":"",
                "reservations":[],"doorRows":[],"hostKeys":[],
                "sockets":[{"fqdn":"nope.int.leighhack.org","address":"10.3.1.20","port":1883}] }"#,
        ))
        .expect_err("must refuse");
        assert!(e.contains("answeredBy"), "{e}");
    }

    #[test]
    fn a_missing_field_names_the_field() {
        let e = Rows::from_json(&json(r#"{ "dns":"10.3.1.1" }"#)).expect_err("must refuse");
        assert!(e.contains("`zone`"), "{e}");
    }

    #[test]
    fn in_prefix_covers_both_families_and_rejects_cross_family() {
        let v4 = IpAddr::from_str("10.3.1.23").unwrap();
        let v6 = IpAddr::from_str("2001:8b0:1d14:225::20").unwrap();
        assert!(in_prefix(&v4, "10.3.1.0/24"));
        assert!(!in_prefix(&v4, "10.3.2.0/24"));
        assert!(in_prefix(&v4, "10.3.0.0/16"), "a mask narrower than a byte");
        // A /32 names exactly one address, and it is the network address: `10.3.1.23`
        // is inside `10.3.1.23/32` and outside `10.3.1.0/32`, which is the whole point
        // of the mask check rather than a prefix-string comparison.
        assert!(in_prefix(&v4, "10.3.1.23/32"), "a /32 is one address, and this is it");
        assert!(!in_prefix(&v4, "10.3.1.0/32"), "a /32 of another address is not this one");
        assert!(in_prefix(&v6, "2001:8b0:1d14:225::20/128"));
        assert!(in_prefix(&v6, "2001:8b0:1d14:225::/64"));
        assert!(!in_prefix(&v6, "2001:8b0:1d14:226::/64"));
        assert!(!in_prefix(&v4, "2001:8b0::/32"), "never across families");
        assert!(!in_prefix(&v6, "10.3.1.0/24"));
        assert!(!in_prefix(&v4, "10.3.1.0"), "not a CIDR");
        assert!(!in_prefix(&v4, "nonsense/24"));
    }

    #[test]
    fn an_address_can_be_named_twice_and_both_names_are_returned() {
        // The fixture is the real shape: `services1` from the reservations file and `mqtt`
        // from the door's `answeredBy`, one address. `dns/ptr/*` reads this, because a PTR
        // reply is one name and either of these is a correct answer for `10.3.1.20`.
        let r = Rows::from_json(&json(MINIMAL)).expect("loads");
        assert_eq!(
            r.names_for_addr("10.3.1.20"),
            vec!["mqtt.int.leighhack.org", "services1.int.leighhack.org"]
        );
        // Sorted, so the declared string, the page and `/metrics` do not move between passes.
        assert_eq!(r.names_for_addr("2001:8b0:1d14:225::20"), vec!["services1.int.leighhack.org"]);
        assert_eq!(r.names_for_addr("10.3.1.99"), Vec::<String>::new(), "an unclaimed address names nothing");
    }

    #[test]
    fn a_host_key_blob_must_be_one_token() {
        let e = Rows::from_json(&json(
            r#"{ "zone":"z","dns":"10.3.1.1","doorName":"gw","doorAddresses":["10.3.1.1"],
                "networks":["10.3.1.0/24"], "recordsHosts":"","intVhostHosts":"",
                "reservations":[],"doorRows":[],
                "hostKeys":[{"label":"a","address":"10.3.1.2","keyType":"ssh-rsa","blob":"AAAA bbbb"}],
                "sockets":[] }"#,
        ))
        .expect_err("must refuse");
        assert!(e.contains("one base64 token"), "{e}");
    }
}
