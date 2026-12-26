# JUST — the headless-browser suites and the loopback dev server.
#
# Part of the justfile: the root justfile imports these, so `just` still
# resolves every recipe from the repo root and `just --list` still shows
# them.  Split by job (AGENTS.md rule 26), so no file here is over 1000
# lines, and the guard that enforces that rule now sees justfiles.

# The switch-gui headless-browser suite: builds the SPA + binary, starts a fake
# ProCurve console (a real Telnet server with an in-memory model), points the
# service at it with --no-auth on a loopback bind and a scratch Postgres schema,
# and drives the matrix with headless Chromium.  Nothing can reach a real switch:
# the only address the service is given is 127.0.0.1.  Needs the local Postgres
# cluster (see SG_TEST_DB_URL in crates/switch-gui/tests/run.sh).
switch-gui-test: _build-host-guard
    #!/usr/bin/env bash
    set -euo pipefail
    nix develop .#wasm --command bash -c 'exec crates/switch-gui/tests/run.sh'

# The network-status headless-browser suite: builds the SPA + binary, starts the service on a
# loopback bind with `--local` and with the connection table and the lease file switched off,
# and drives the page with headless Chromium.  Nothing can reach the router: the two files
# that would make a result depend on the box are the router's group-read files
# (`machines/gw/conntrack-reader.nix`, `machines/gw/lease-reader.nix`), so the panels' error
# path is what is under test.  See crates/network-status/tests/README.md.
network-status-test: _build-host-guard
    #!/usr/bin/env bash
    set -euo pipefail
    nix develop .#wasm --command bash -c 'exec crates/network-status/tests/run.sh'
