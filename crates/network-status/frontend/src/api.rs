//! Types mirroring the JSON produced by the network-status backend, plus the fetch
//! helpers.
//!
//! Field names are the wire contract, read off the emitters in
//! `crates/network-status/src/render.rs`, `flows.rs` and `leases.rs` — not off the old
//! `api.ts`, which carried a `panels` field the backend has never produced. Every field
//! is `#[serde(default)]` because one endpoint answering a `null` must not turn into a
//! failed fetch: a failed fetch keeps the last data and shows an error, and the two are
//! different things.

use serde::Deserialize;
use std::collections::BTreeMap;

use crate::state::{ConnControls, LeaseControls};

/// The error shape every endpoint answers with (`common_json::quoted`). The message is
/// the useful half — which endpoint refused, and why — so it is kept verbatim rather
/// than reduced to a status code.
#[derive(Deserialize, Clone, PartialEq, Debug)]
pub struct ApiError {
    pub error: String,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Snapshot {
    pub ts: i64,
    pub ok: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub wan: String,
    #[serde(default)]
    pub router: Router,
    #[serde(default)]
    pub ifaces: Vec<Iface>,
    #[serde(default)]
    pub issues: Vec<Issue>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Iface {
    #[serde(default)]
    pub name: String,
    pub active: bool,
    pub down_bps: Option<f64>,
    pub up_bps: Option<f64>,
    /// Cumulative received bytes (from the router's perspective).
    pub down_total: u64,
    /// Cumulative transmitted bytes.
    pub up_total: u64,
    pub errors: i64,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Issue {
    /// `bad` or `warn`.
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub message: String,
}

// --- the WAN supervisor (/api/wan) ---------------------------------------
//
// This is the WAN manager's own status file, not a second opinion computed by
// this page. A missing file is an error the panel shows; the daemon and the
// dashboard are allowed to be down independently.

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WanStatus {
    #[serde(default)]
    pub ts: i64,
    #[serde(default)]
    pub uptime_secs: u64,
    #[serde(default)]
    pub ticks: u64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub selected: Option<WanChoice>,
    #[serde(default)]
    pub tunnel: Option<WanChoice>,
    #[serde(default)]
    pub candidates: Vec<WanCandidate>,
    #[serde(default)]
    pub wifi: Vec<WanWifi>,
    #[serde(default)]
    pub all_aps: Vec<WanAp>,
    #[serde(default)]
    pub usb: WanUsb,
    #[serde(default)]
    pub repairs: Vec<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub ssid: String,
    #[serde(default)]
    pub interval_secs: u64,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WanChoice {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub gateway: Option<String>,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub latency_ms: Option<f64>,
    #[serde(default)]
    pub throughput_bps: Option<f64>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WanCandidate {
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub link: bool,
    #[serde(default)]
    pub carrier: bool,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub gateway: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub usb_path: Option<String>,
    #[serde(default)]
    pub eligible: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub gateway_ok: bool,
    #[serde(default)]
    pub internet_ok: bool,
    /// `icmp`, `tcp` or absent: which transport decided the internet verdict.
    /// Shown because a `tcp` verdict next to a measured throughput is the normal
    /// reading on a phone hotspot, where echo is dropped under load and the data
    /// path is fine.
    #[serde(default)]
    pub internet_via: Option<String>,
    #[serde(default)]
    pub latency_ms: Option<f64>,
    #[serde(default)]
    pub throughput_bps: Option<f64>,
    /// When the throughput sample above was taken. The daemon keeps the last
    /// good sample across a failed probe, so this is what stops an old rate from
    /// reading as this tick's.
    #[serde(default)]
    pub throughput_ts: Option<i64>,
    #[serde(default)]
    pub failures: u32,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WanWifi {
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub associated_bssid: Option<String>,
    #[serde(default)]
    pub signal_dbm: Option<i32>,
    #[serde(default)]
    pub chosen_bssid: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub aps: Vec<WanAp>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WanAp {
    #[serde(default)]
    pub bssid: String,
    #[serde(default)]
    pub ssid: String,
    #[serde(default)]
    pub signal_dbm: Option<i32>,
    #[serde(default)]
    pub freq_mhz: Option<u32>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WanUsb {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub diagnosis: String,
    #[serde(default)]
    pub devices: Vec<WanUsbDevice>,
    #[serde(default)]
    pub kernel_failures: Vec<String>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WanUsbDevice {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub product: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub netdev: Option<String>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Router {
    #[serde(default)]
    pub hostname: String,
    pub uptime_secs: Option<i64>,
    pub load: Option<[f64; 3]>,
    pub ncpu: Option<i64>,
    #[serde(default)]
    pub cpu: Cpu,
    #[serde(default)]
    pub mem: Mem,
    pub conntrack: Option<u64>,
    pub own_tcp: Option<u64>,
    pub retrans_rate: Option<f64>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Cpu {
    pub user: Option<f64>,
    pub system: Option<f64>,
    pub idle: Option<f64>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Mem {
    pub free: Option<u64>,
    pub total: Option<u64>,
}

/// One point per sample. The same struct serves the `/api/history` response *and* the
/// store's rolling window, because `push` appends to it in place — see `state.rs`.
#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct History {
    #[serde(default)]
    pub ts: Vec<i64>,
    #[serde(default)]
    pub ifaces: BTreeMap<String, IfaceSeries>,
    #[serde(default)]
    pub conntrack: Vec<Option<u64>>,
    #[serde(default)]
    pub load: Vec<Option<f64>>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct IfaceSeries {
    #[serde(default)]
    pub up: Vec<Option<f64>>,
    #[serde(default)]
    pub down: Vec<Option<f64>>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Config {
    /// Interface name treated as the WAN for labels.
    #[serde(default)]
    pub wan: String,
    #[serde(default)]
    pub title: String,
    /// Seconds between the backend's samples; the page's rates are per interval.
    #[serde(default)]
    pub interval: Option<u64>,
    #[serde(default)]
    pub connections: Option<ConnConfig>,
    #[serde(default)]
    pub leases: Option<LeaseConfig>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ConnConfig {
    pub enabled: bool,
    pub min_age: i64,
    pub min_bytes: i64,
    pub max_rows: usize,
    /// Stale window, in seconds — the age past which a connection is no longer
    /// counted as active by the backend.
    pub stale: i64,
    #[serde(default)]
    pub local_prefixes: Vec<String>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct LeaseConfig {
    /// false when the router was started with `--no-leases` (no lease file).
    pub enabled: bool,
    /// The lease length dnsmasq hands out (`--lease-ttl`), in seconds.
    pub ttl: i64,
    pub max_rows: usize,
    /// Every VLAN the router knows about, whether or not it has leases.
    #[serde(default)]
    pub vlans: Vec<String>,
}

// --- the connection table (/api/connections) ------------------------------

/// Which side of the connection the network is on, as the backend labels it.
/// A `String` rather than an enum because the page's "every direction" option is
/// the empty value, and the wire writes `null` for it.
#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ConnFilter {
    pub min_age: i64,
    pub min_bytes: i64,
    pub min_bps: f64,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub q: Option<String>,
    pub limit: usize,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ConnResponse {
    pub ts: i64,
    pub interval: u64,
    pub tracked: usize,
    pub active: usize,
    pub matched: usize,
    pub returned: usize,
    pub unaccounted: usize,
    pub unparsed: usize,
    #[serde(default)]
    pub filter: ConnFilter,
    #[serde(default)]
    pub defaults: ConnDefaults,
    #[serde(default)]
    pub totals: HostAgg,
    #[serde(default)]
    pub hosts: Vec<HostAgg>,
    #[serde(default)]
    pub connections: Vec<ConnRow>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ConnDefaults {
    pub min_age: i64,
    pub min_bytes: i64,
    pub limit: usize,
}

/// A roll-up: one device's totals, or (as `totals`) the whole network's. Computed by
/// the backend over *every* active connection, not over the filtered page — so the
/// age slider cannot hide the answer it was moved to find.
#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct HostAgg {
    #[serde(default)]
    pub addr: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub conns: usize,
    pub down_bps: f64,
    pub up_bps: f64,
    pub bytes_down: u64,
    pub bytes_up: u64,
    pub unaccounted: usize,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ConnRow {
    #[serde(default)]
    pub proto: String,
    /// TCP's state word; null for UDP/ICMP, which have none.
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub kind: String,
    pub assured: bool,
    pub offloaded: bool,
    /// The network's end: the device, not the direction.
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub host_name: Option<String>,
    #[serde(default)]
    pub host_port: Option<u16>,
    /// The other end.
    #[serde(default)]
    pub peer: String,
    #[serde(default)]
    pub peer_name: Option<String>,
    #[serde(default)]
    pub peer_port: Option<u16>,
    /// A word for the port or ICMP type, when one is known.
    #[serde(default)]
    pub service: Option<String>,
    /// Seconds this dashboard has been seeing the flow — not the connection's age,
    /// because conntrack records no start time.
    pub age: i64,
    pub first_seen: i64,
    pub samples: usize,
    /// Peer→device and device→peer since the connection began. Null when the kernel
    /// was not counting it (created before the acct sysctl was on).
    #[serde(default)]
    pub bytes_down: Option<u64>,
    #[serde(default)]
    pub bytes_up: Option<u64>,
    #[serde(default)]
    pub down_bps: Option<f64>,
    #[serde(default)]
    pub up_bps: Option<f64>,
    pub accounted: bool,
    pub timeout: i64,
}

// --- the DHCP lease table (/api/leases) -----------------------------------

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct LeaseRow {
    #[serde(default)]
    pub ip: String,
    /// What the client called itself; "" for dnsmasq's own `ra` rows.
    #[serde(default)]
    pub name: String,
    /// The MAC, or `*` for a row dnsmasq generated rather than one a client took.
    #[serde(default)]
    pub mac: String,
    /// dnsmasq's client-id: how the client was matched, and may be empty.
    #[serde(default)]
    pub cid: String,
    /// Wall-clock epoch seconds when this address is handed out again.
    pub expires: i64,
    /// The lease length the router hands out.
    pub ttl: i64,
    /// Whether `ttl` describes *this* lease's block rather than the closest guess.
    pub known: bool,
    #[serde(default)]
    pub vlan: Option<String>,
    /// The network the address is in (`10.3.2.0/24`), or "".
    #[serde(default)]
    pub net: String,
    /// Seconds until it is handed out again; negative once it has passed.
    pub left: i64,
    /// Percent of the lease still to run; null when the length is unknown.
    #[serde(default)]
    pub pct: Option<f64>,
    /// When it was issued, recovered from the expiry; null when unknown.
    #[serde(default)]
    pub issued: Option<i64>,
    /// dnsmasq's `ra-*` row rather than a client's lease.
    pub generated: bool,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct LeaseResponse {
    /// The router's clock when it answered: countdowns are relative to this.
    pub now: i64,
    pub lease_ttl: i64,
    #[serde(default)]
    pub file: String,
    pub total: usize,
    /// Lease-file lines that were not leases (dnsmasq's own header, a torn write).
    pub skipped: usize,
    pub matched: usize,
    pub returned: usize,
    pub expired: usize,
    /// Leases whose block is not one the router was told about, so no true length.
    pub unknown_ttl: usize,
    pub generated: usize,
    pub max_left: i64,
    /// Unix seconds when the lease file was last written, or null when the OS would not
    /// say. A fact about the *channel*, not about any lease: dnsmasq rewrites the file on
    /// the descriptor it opened at startup, so a path that is replaced leaves the daemon
    /// writing to an orphan and this table serving whatever was on disk at the swap.
    #[serde(default)]
    pub source_mtime: Option<i64>,
    /// Seconds between that write and `now`; null when the mtime is unknown.
    #[serde(default)]
    pub source_age: Option<i64>,
    /// Why this table cannot be the truth, if it cannot be: `"all-expired"` or
    /// `"unwritten"`. The verdict is the backend's (`crates/network-status/src/leases.rs::stale`),
    /// so the reason and the counts beside it cannot disagree — this page only translates it.
    #[serde(default)]
    pub stale: Option<String>,
    /// Lease count per VLAN device name.
    #[serde(default)]
    pub vlans: BTreeMap<String, usize>,
    /// Lease count per network prefix.
    #[serde(default)]
    pub networks: BTreeMap<String, usize>,
    #[serde(default)]
    pub vlan_labels: Vec<String>,
    #[serde(default)]
    pub filter: LeaseFilter,
    #[serde(default)]
    pub defaults: LeaseDefaults,
    #[serde(default)]
    pub leases: Vec<LeaseRow>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct LeaseFilter {
    #[serde(default)]
    pub sort: String,
    #[serde(default)]
    pub max_left: i64,
    #[serde(default)]
    pub vlan: Option<String>,
    #[serde(default)]
    pub net: Option<String>,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default)]
    pub q: Option<String>,
    pub limit: usize,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct LeaseDefaults {
    pub max_left: i64,
    pub limit: usize,
}

// ---------------------------------------------------------------- fetch helpers

pub async fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, String> {
    let res = gloo_net::http::Request::get(url)
        .send()
        .await
        .map_err(|e| format!("fetch: {e}"))?;
    if !res.ok() {
        let status = res.status();
        return Err(res
            .json::<ApiError>()
            .await
            .map(|e| e.error)
            .unwrap_or_else(|_| format!("HTTP {status}")));
    }
    res.json::<T>().await.map_err(|e| format!("decode: {e}"))
}

/// The one write this page makes: `POST /api/wake/<name>`.
///
/// The credential is **not here** — the front door injects `X-Status-Token`
/// (`common/front-door.nix`'s `lanToken = true`), which no cross-origin page can
/// put on a request and the SPA has no way to leak.  So there is no token in the
/// bundle, nothing to rotate in the page, and a 403 means the door's header did
/// not arrive — an error the panel shows verbatim rather than swallowing, because
/// "the button did nothing" is otherwise indistinguishable from "the box is
/// off".  The body is empty and the name is in the path, so a form post cannot
/// reach it either: the verb needs a real same-origin `fetch`.
pub async fn post_wake(name: &str) -> Result<WakeAck, String> {
    let url = format!("/api/wake/{}", enc(name));
    let res = gloo_net::http::Request::post(&url)
        .send()
        .await
        .map_err(|e| format!("fetch: {e}"))?;
    if !res.ok() {
        // The reason is the backend's own sentence — including the 429's
        // "woken Ns ago; try again in Ns" — so a retry countdown needs no
        // second copy of the rule in the page.
        let status = res.status();
        return Err(res
            .json::<ApiError>()
            .await
            .map(|e| e.error)
            .unwrap_or_else(|_| format!("HTTP {status}")));
    }
    res.json::<WakeAck>().await.map_err(|e| format!("decode: {e}"))
}

/// The connection table. The filter is applied by the backend — the table is thousands
/// of rows and the page shows a hundred — so changing the age or the search box costs
/// one request, not a re-download of everything.
pub fn conn_url(f: &ConnControls) -> String {
    let mut parts = vec![
        format!("min_age={}", f.min_age),
        format!("min_bytes={}", f.min_bytes),
        // "moving now" is a rate filter, so it is the backend's to apply: it runs before the
        // row limit, and filtering the rows this page already has would let the first hundred
        // idle connections hide the traffic that is actually moving. The control is the input
        // and this line is the whole of it — there is no stored `min_bps` to disagree with the
        // checkbox.
        format!("min_bps={}", if f.busy_only { 1.0 } else { 0.0 }),
        format!("sort={}", enc(&f.sort)),
        format!("limit={}", f.limit),
    ];
    if !f.kind.is_empty() {
        parts.push(format!("kind={}", enc(&f.kind)));
    }
    if !f.q.is_empty() {
        parts.push(format!("q={}", enc(&f.q)));
    }
    format!("/api/connections?{}", parts.join("&"))
}

pub fn lease_url(c: &LeaseControls) -> String {
    let mut parts = vec![format!("sort={}", enc(&c.sort))];
    if c.max_left >= 0 {
        parts.push(format!("max_left={}", c.max_left));
    }
    if !c.vlan.is_empty() {
        parts.push(format!("vlan={}", enc(&c.vlan)));
    }
    if !c.q.is_empty() {
        parts.push(format!("q={}", enc(&c.q)));
    }
    format!("/api/leases?{}", parts.join("&"))
}

/// `URLSearchParams` is not in `js_sys`; the encoding is one call, and the backend's
/// `common_web::query_params` percent-decodes, so the search box's spaces and slashes
/// have to arrive escaped.
fn enc(s: &str) -> String {
    js_sys::encode_uri_component(s).as_string().unwrap_or_else(|| s.to_string())
}

// --- the Servers tab (/api/servers) --------------------------------------
//
// The verdicts are the backend's (`crates/network-status/src/servers.rs`), so
// the page only translates them: the design in `docs/ups-and-fleet-shutdown.md`
// §8 is the authority. A box that answers on a host binding rather than a lease
// is `unknown` — the page must not guess that it is dark.

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ServersResponse {
    pub now: i64,
    #[serde(default)]
    pub servers: Vec<ServerRow>,
    #[serde(default)]
    pub ups: UpsBlock,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct ServerRow {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ip: String,
    /// answered | seen | unreachable | dark | quiet | unknown
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub dial: Dial,
    #[serde(default)]
    pub lease: Option<LeaseBlock>,
    #[serde(default)]
    pub traffic: Option<TrafficBlock>,
    /// The URL the dial tried, or null when the dial is off.
    #[serde(default)]
    pub status_url: Option<String>,
    /// What this row may offer to do about a dark box, and why not.
    ///
    /// Always present rather than optional: the three ways there is no button are
    /// three different missing facts, and the cell says which (`reason`) — the
    /// same sentence `POST /api/wake` answers with, so the table and the verb
    /// cannot explain the same absence differently.
    #[serde(default)]
    pub wake: WakeCell,
    /// Load and RAM from the box's own node_exporter, or null when the health
    /// channel is off — "not asked", which the panel prints as such rather than
    /// as "asked and nothing there".
    #[serde(default)]
    pub health: Option<HealthBlock>,
}

/// The `health` cell of a Servers row (`src/health.rs`'s `HealthRow`).  The tone
/// list is the backend's and closed: ok/warn/unreadable/no-route/off/pending —
/// the page translates it rather than deriving it, because the thresholds live
/// in `common/health-thresholds.nix` beside the alert rules that read them.
#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct HealthBlock {
    #[serde(default)]
    pub load1: Option<f64>,
    #[serde(default)]
    pub load5: Option<f64>,
    #[serde(default)]
    pub load15: Option<f64>,
    /// Counted `mode="idle"` lines of `node_cpu_seconds_total` — the load's
    /// denominator, and the reason the factor travels instead of an absolute.
    #[serde(default)]
    pub ncpu: Option<u64>,
    #[serde(default)]
    pub mem_avail: Option<u64>,
    #[serde(default)]
    pub mem_total: Option<u64>,
    /// The share of RAM still available — what the box can still get, not
    /// `MemFree`, which lies under load.
    #[serde(default)]
    pub avail_pct: Option<f64>,
    #[serde(default)]
    pub tone: String,
    /// Why there is no reading, in the dial's own words.
    #[serde(default)]
    pub error: Option<String>,
    /// When the router last dialled this box's exporter.
    #[serde(default)]
    pub asked: i64,
    /// When the reading was taken; `age` is `asked −` that.
    #[serde(default)]
    pub age: i64,
    /// Rule 31: the numbers are real and are from an earlier window.
    #[serde(default)]
    pub kept: bool,
}

/// The `wake` cell of a Servers row (`src/servers.rs`'s `WakeInfo`).
#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WakeCell {
    /// True only when pressing the button would send a packet.
    #[serde(default)]
    pub offered: bool,
    /// The MAC from the router's `--wake` list, when the flake has a reservation.
    #[serde(default)]
    pub mac: Option<String>,
    /// The directed broadcast it would go to, derived from the `--vlan` prefix.
    #[serde(default)]
    pub dest: Option<String>,
    /// Why there is no button, when there is not.
    #[serde(default)]
    pub reason: Option<String>,
}

/// What `POST /api/wake/<name>` answers on success — the packet's own receipt,
/// so the page can show the same MAC and destination the journal recorded.
#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct WakeAck {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mac: String,
    #[serde(default)]
    pub dest: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub sent: i64,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Dial {
    #[serde(default)]
    pub attempted: bool,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct LeaseBlock {
    #[serde(default)]
    pub present: bool,
    #[serde(default)]
    pub name: String,
    pub expires: i64,
    /// When the lease was issued, recovered from the expiry; null when unknown.
    #[serde(default)]
    pub handout: Option<i64>,
    /// Seconds until expiry; negative once it has passed.
    pub left: i64,
    #[serde(default)]
    pub known: bool,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct TrafficBlock {
    /// When traffic crossed, as the router's clock said at the last sample.
    pub last_seen: i64,
    /// Seconds between that crossing and the answer.
    pub age: i64,
}

#[derive(Deserialize, Clone, PartialEq, Debug, Default)]
pub struct UpsBlock {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub charge_pct: Option<u32>,
    #[serde(default)]
    pub upssched_running: Option<usize>,
    #[serde(default)]
    pub killpower: bool,
    #[serde(default)]
    pub error: Option<String>,
}
