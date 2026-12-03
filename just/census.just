# JUST — census: the flake's network tables, asked of the live network.
#
# Part of the justfile: the root justfile imports these, so `just` still
# resolves every recipe from the repo root and `just --list` still shows
# them.  Split by job (AGENTS.md rule 26), so no file here is over 1000
# lines, and the guard that enforces that rule now sees justfiles.

# --- census (crates/census, machines/services4/census.nix) -------------------------
#
# The three verbs around the one thing the flake cannot state: whether the
# running router, door and boxes agree with the tables that configured them.
# The evaluation guards (`machines/gw/lib/check-network-tables.nix`,
# `machines/gw/int-dns.nix`, `common/check-census-rows.nix`) prove the tables
# are internally consistent; `crates/census` proves a *box* agrees, and
# AGENTS.md rule 31 is why the second half is a timer and not a build.
#
# None of the three is build-shaped, so none takes `_build-host-guard` and all
# three run on the router: `census-render` is `nix eval` of the DATA tables
# alone, and the other two ssh to a box that already has the binary on it
# (`services4`, per `docs/services.md`) and run `--jobs` / `--status`, which
# open no socket and write nothing.  `just check-eval` runs the eval guard on
# `gw` for the same reason (`just netd-render` is the closest cousin).
#
# The address is read out of `common/hosts.nix` rather than typed (rule 25:
# "read `common/hosts.nix` before concluding anything from a failed
# `ssh`/`ping` — five invented addresses that answer nothing are
# indistinguishable from an outage"), and the hop needs no `GIT_SSH_COMMAND`
# or explicit `-i` because `common/ssh-hop.nix` declares the stanzas for the
# network's own addresses (rule 32).

# The rows file the flake renders from the tables: the two `addn-hosts` bodies
# the router starts dnsmasq with, the door's addresses, the VLAN prefixes that
# bound every dial, the reservations, the door rows, the pinned host keys, and
# the `answeredBy` join that turns a name into `<address>:<port>`.
#
# Eval-only, so it runs on the router — the box the tables are *about*, and
# where a disagreement is cheapest to see. Nothing is dialed and nothing is
# built, so no `_build-host-guard` (`just netd-render` is the precedent).
census-render:
    #!/usr/bin/env bash
    set -euo pipefail
    nix eval --impure --json --expr '
      let
        c = import ./common/census-rows.nix;
        h = import ./common/hosts.nix;
      in c.rows {
        hosts = h;
        records = import ./common/dns-records.nix;
        vlans = import ./common/vlans.nix;
        int = import ./common/int-dns.nix;
        door = import ./common/front-door.nix { hosts = h; };
        keys = import ./common/ssh-known-hosts.nix;
        zone = (import ./common/config.nix).LOCAL_DOMAIN;
        sockets = {};
      }
    ' | jq .

# The pass's job list, as the *box* reads it: what would be asked, of whom,
# against what declaration, from which table. Nothing is dialed.
#
# The read-only check that a running box has a rows file this crate version can actually
# read: `--jobs` runs the real `rows.rs::load` and prints the job list, so a row the
# loader refuses — a `blob` rendered as a list, an `address` holding a hostname instead
# of an address — fails here with the loader's own message instead of at the next timer
# pass. A box ahead of its checkout (rule 20) says so here too. There is no schema version
# to compare, so the loader's refusals *are* the compatibility check. Safe on the router:
# no build, no socket, no state write.
census-jobs machine="services4":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services4) : ;;
        *) echo "census runs on services4 (docs/services.md); $machine has no services.census module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        '/run/current-system/sw/bin/census --jobs --rows /etc/census/rows.json --state /var/lib/census/state.json' \
        | jq .

# The last pass's verdict, from the state file, without asking anyone:
# total/ok/fail/unknown/carried, how old the pass is, and one line per failing
# row with its declared and measured values.
#
# The read-only verb for a person standing on the box or grepping a journal:
# `--once` prints the same line to stdout when the timer runs it, so this is
# the only way to re-read it without starting a pass.
census-status machine="services4":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services4) : ;;
        *) echo "census runs on services4 (docs/services.md); $machine has no services.census module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        '/run/current-system/sw/bin/census --status --rows /etc/census/rows.json --state /var/lib/census/state.json'
