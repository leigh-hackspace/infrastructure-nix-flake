#!/usr/bin/env bash
# Headless-browser test runner for the network-status web UI (the Dioxus SPA behind
# network-info.int.leighhack.org).
#
# Builds the SPA and the binary, starts the binary on loopback with `--local` (so the probe
# measures *this* box rather than dialling the router), points the lease table at a fixture
# file instead of the router's, and drives the page with headless Chromium.  Run via
# `just network-status-test`, which puts cargo/rustc/node on PATH through the devshell.
#
# Why a fixture lease file rather than the router's, and why the connection table is left on:
# `/proc/net/nf_conntrack` and dnsmasq's lease file are group-read files on the router
# (`machines/gw/conntrack-reader.nix`, `machines/gw/lease-reader.nix`) and belong to a service
# account, so a suite that read them would report a result that depends on which box it ran on.
# The fixture is the same format, read through the same parser and the same endpoint, so the
# render path is the real one — and one of its rows carries a hostname that is markup, which
# is only worth checking through a path that parses it.
#
# The panels' error path is driven from the suite itself (one endpoint answered with a 503),
# because that is the thing the rule is about: a failed fetch keeps the last data and shows
# its reason in the panel that failed, while the other panels carry on.  The connection table
# stays on because the panel renders its controls only when it has data; here the read fails
# and the table comes back empty, which is the honest shape to drive a control against.
#
# Environment:
#   NS_TEST_PORT          web port            (default 18091)
#   NS_TEST_BROWSER       chromium executable (default: nixpkgs' wrapped one)
#   NS_TEST_KEEP=1        leave the scratch directory behind
#   NS_TEST_SKIP_BUILD=1  reuse the existing bundle and binary (iterate fast)
#   NS_TEST_RELEASE=1     build the binary in release mode

set -euo pipefail

cd "$(dirname "$0")"          # network-status/tests
cd ..                          # network-status

WORKDIR="${NS_TEST_TMPDIR:-$(mktemp -d "${TMPDIR:-/tmp}/network-status-test.XXXXXX")}"
mkdir -p "$WORKDIR"
LOG_FRONTEND="$WORKDIR/frontend.log"
LOG_SERVER="$WORKDIR/server.log"

PORT="${NS_TEST_PORT:-18091}"

if ss -ltn 2>/dev/null | grep -q ":${PORT}[[:space:]]"; then
  echo "port ${PORT} is already in use — another network-status is running" >&2
  exit 1
fi

cleanup() {
  [ -n "${NS_TEST_KEEP:-}" ] && { echo "kept: $WORKDIR"; return; }
  [ -n "${APP:-}" ] && kill "$APP" 2>/dev/null || true
  rm -rf "$WORKDIR"
}
trap cleanup EXIT

# 1. the SPA bundle and the binary.  `dist/` is git-ignored and built by the flake, so a
#    stale bundle here means the suite tested a page nobody can deploy.  SKIP_BUILD is the
#    opt-out and it says so in the log line.
if [ -z "${NS_TEST_SKIP_BUILD:-}" ]; then
  (cd frontend && ./build.sh) > "$LOG_FRONTEND" 2>&1 || {
    echo "frontend build failed:" >&2
    cat "$LOG_FRONTEND" >&2
    exit 1
  }
  # cargo writes to the workspace root's target/ (crates/Cargo.toml), so the binary lands
  # one directory above this crate — and build.rs embeds the bundle that was just built, so
  # the binary this suite drives is the one the flake would build.
  (cd .. && cargo build --offline -p network-status) > "$WORKDIR/cargo.log" 2>&1 || {
    echo "binary build failed:" >&2
    cat "$WORKDIR/cargo.log" >&2
    exit 1
  }
else
  echo "NS_TEST_SKIP_BUILD=1: reusing $(ls -l --time-style=+%F_%H:%M frontend/dist | tail -1 | awk '{print $6, $7}')"
fi

BIN="../target/${NS_TEST_RELEASE:+release}${NS_TEST_RELEASE:-debug}/network-status"
[ -x "$BIN" ] || { echo "no binary at $BIN" >&2; exit 1; }

# 2. a headless browser.  Playwright's own download is unusable on NixOS (the unwrapped
#    binary cannot find libglib), so prefer nixpkgs' wrapped browsers.
if [ -z "${NS_TEST_BROWSER:-}" ] && command -v nix > /dev/null; then
  B="$(nix build --no-link --print-out-paths 'nixpkgs#playwright.browsers-chromium' 2>/dev/null || true)"
  if [ -n "$B" ]; then
    NS_TEST_BROWSER="$(echo "$B"/chromium-*/chrome-linux64/chrome)"
  fi
fi

# 3. the app.  `--local` keeps the probe on this box, `--leases-file` points it at the fixture
#    (a lease line whose hostname is markup, which the parser has to treat as a name),
#    `--interval 1` means the page's poll is one second rather than five, so the suite
#    waits for a poll rather than for a minute, and `--wake`/`--wake-token` turn on the
#    one write verb so the Servers tab's button and its authorisation check can be
#    driven.  There is no `--static-dir` any more: the bundle is embedded in the binary,
#    which is what the deployed unit runs, so the suite drives the same page a browser
#    gets on gw.
#
# The wake pair is for `testbox=127.0.0.1`, and `--local-prefix 127.0.0.0/8` is what
# gives that address a derivable directed broadcast (127.255.255.255) — without a
# prefix covering it the row would honestly answer "no --vlan prefix…", which is a
# different check (the fixture's second lease already drives the *other* indeterminate
# case).  The suite never presses the button: it drives the 403 instead, because the
# request goes straight to the binary rather than through the front door, so no
# `X-Status-Token` arrives — which is exactly the property worth pinning, and it sends
# no packet anywhere.
#
# The health quartet is on because the Servers tab's health column is part of the
# contract the suite drives, and which way it answers is a fact about the test box:
# node_exporter may or may not be listening on loopback :9100, and the suite accepts
# the cell answering either way (`unreadable` is as honest an answer as `ok`).  The
# numbers themselves are judged by the same pair the alert rules read, and the cache
# window keeps the scrape off the suite's every-poll path.
LEASES="$WORKDIR/dnsmasq.leases"
# Two real-shaped rows and one header line that is not a lease.
#
#   * `duid` is dnsmasq's own header line, included because the parser has to skip it rather
#     than turn it into a row.
#   * the first lease is inside the one block this run declares with `--vlan`, so the page can
#     be shown drawing a real countdown bar; its hostname is markup, which is only worth
#     checking through a path that parses it.
#   * the second is deliberately outside every block, so `known` is false and the same table
#     also contains the *indeterminate* case — a lease whose length is not known here. The bar
#     in that cell is a fact about the router's configuration, and the one fixture that can
#     produce both states is what lets the suite assert the pair rather than guess at it.
#
# The hostile name is one token because dnsmasq's file is whitespace-separated: a name with a
# space in it is two fields to the parser, and the suite would then be testing the parser's
# field split rather than the page's escaping. The expiries are in ascending order because the
# table's default sort is "expiring first", and a check that reads the first cell of the first
# row depends on that being the hostile one.
printf '%s\n' \
  'duid 00:01:00:01:32:6b:9c:78:00:25:90:d3:f0:ea' \
  '1900000000 aa:bb:cc:dd:ee:ff 10.3.2.99 <img/onerror=x> *' \
  '1900000001 aa:bb:cc:dd:ee:02 10.9.9.9 tailnet-node *' > "$LEASES"

# The WAN supervisor's status file, as a fixture — the same reasoning as the lease file:
# `/run/wan-manager/status.json` is a fact about whichever box runs the suite, and without
# a file the Uplink tab renders its "waiting for the first tick" state and its three tables
# never draw.  The shape is the daemon's own (`wan-manager`'s status, read verbatim at
# `/api/wan`), and it carries the pair the tab exists for: one selected path and one
# *rejected* one with a reason, plus a wifi adapter and a tethered device so all three
# tables render.  `ts` is written as this run's clock so the tab's own staleness arithmetic
# sees a fresh sample.
WAN="$WORKDIR/wan-status.json"
NOW=$(date +%s)
cat > "$WAN" <<EOF
{
  "ts": $NOW, "uptime_secs": 3600, "ticks": 12, "state": "ok",
  "ssid": "fixture-hotspot", "interval_secs": 10,
  "selected": {"role": "egress", "interface": "ppp0", "kind": "pppoe"},
  "tunnel": {"role": "tunnel", "interface": "tun0", "kind": "aaisp"},
  "candidates": [
    {"interface": "ppp0", "kind": "pppoe", "link": true, "addresses": ["10.3.4.12"],
     "gateway": "10.3.4.1", "eligible": true, "score": 9.5,
     "gateway_ok": true, "internet_ok": true, "internet_via": "icmp",
     "latency_ms": 14.2, "throughput_bps": 52000000, "throughput_ts": $NOW, "failures": 0},
    {"interface": "wlx9cefd1234567", "kind": "wifi", "link": true,
     "addresses": ["192.168.1.55"], "gateway": "192.168.1.1",
     "eligible": false, "reason": "hotspot drops ICMP under load, and the margin is below the return threshold",
     "score": 4.0, "gateway_ok": true, "internet_ok": true, "internet_via": "tcp",
     "latency_ms": 80.0, "throughput_bps": 9000000, "throughput_ts": $NOW, "failures": 2}
  ],
  "wifi": [
    {"interface": "wlx9cefd1234567", "associated_bssid": "5c:f0:a5:12:34:56",
     "signal_dbm": -58, "chosen_bssid": "5c:f0:a5:12:34:56",
     "aps": [
       {"bssid": "5c:f0:a5:12:34:56", "signal_dbm": -58},
       {"bssid": "00:11:22:33:44:55", "signal_dbm": -77},
       {"bssid": "a4:2b:b0:9e:f1:02", "signal_dbm": -81}
     ]}
  ],
  "usb": {
    "ok": true, "diagnosis": "no tethered device",
    "devices": [{"path": "1-1.2", "vendor": "0e8d", "product": "2001", "name": "rtl0",
                 "driver": "mt76_usb", "netdev": "wlan1"}],
    "kernel_failures": []
  },
  "repairs": []
}
EOF
"$BIN" --local --bind 127.0.0.1 --port "$PORT" --interval 1 \
  --leases-file "$LEASES" --wan-status "$WAN" --vlan vlan226=10.3.2.0/24 --local-prefix 127.0.0.0/8 \
  --servers "testbox=127.0.0.1" --status-port 8088 --status-timeout 1 \
  --health-port 9100 --health-refresh 30 --health-load-factor 2 --health-mem-pct 10 \
  --wake "testbox=aa:bb:cc:dd:ee:ff" --wake-token "suite-token" > "$LOG_SERVER" 2>&1 &
APP=$!

for _ in $(seq 1 40); do
  curl -sf "http://127.0.0.1:${PORT}/api/config" > /dev/null && break
  sleep 0.25
done
if ! curl -sf "http://127.0.0.1:${PORT}/api/config" > /dev/null; then
  echo "network-status did not come up on ${PORT}:" >&2
  cat "$LOG_SERVER" >&2
  exit 1
fi

# The first probe has to have landed before the suite starts: the charts draw from the
# rolling window, and a page that has not had one sample yet is an empty canvas that the
# suite would read as a broken chart rather than as a page that is one poll old.
for _ in $(seq 1 40); do
  curl -sf "http://127.0.0.1:${PORT}/api/snapshot" | grep -q '"ts":[1-9]' && break
  sleep 0.25
done
if ! curl -sf "http://127.0.0.1:${PORT}/api/snapshot" | grep -q '"ts":[1-9]'; then
  echo "the probe never produced a sample on this box:" >&2
  curl -s "http://127.0.0.1:${PORT}/api/snapshot" >&2 || true
  echo >&2
  cat "$LOG_SERVER" >&2
  exit 1
fi

# 4. the suite
cd tests
export NS_TEST_PORT="$PORT" NS_TEST_BROWSER="${NS_TEST_BROWSER:-}" NS_TEST_LEASES="$LEASES"
[ -d node_modules ] || npm install --no-audit --no-fund
set +e
node suite.mjs
status=$?
set -e
if [ "$status" != 0 ]; then
  echo "--- network-status log:" >&2
  tail -25 "$LOG_SERVER" >&2
fi
exit "$status"
