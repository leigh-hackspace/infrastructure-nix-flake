# JUST — night-warden: the flake's tables as a rule table, asked once a night.
#
# Part of the justfile: the root justfile imports these, so `just` still resolves
# every recipe from the repo root and `just --list` still shows them.  Split by
# job (AGENTS.md rule 26), so no file here is over 1000 lines.

# --- night-warden (crates/night-warden, machines/services4/night-warden.nix) -------
#
# Five verbs, and the split between them is the split between the two halves of
# the crate: `warden-run` is the only one that dials or writes, and the other four
# read.  `warden-plan` is `nix eval` of the DATA tables alone, so it runs on the
# router — the box the tables are about and where a disagreement is cheapest to
# see, the precedent being `just netd-render` and `just census-render`.  Nothing
# here is build-shaped, so nothing takes `_build-host-guard` (rule 22).
#
# The address is read out of `common/hosts.nix` rather than typed (rule 25), and
# the hop needs no `GIT_SSH_COMMAND` or explicit `-i` because `common/ssh-hop.nix`
# declares the stanzas for the network's own addresses (rule 32).  Every ssh here is
# `-o BatchMode=yes -o ConnectTimeout=5` so a hang is the answer rather than a
# timeout (rule 11).

# The rule table and the action table, as the flake renders them: which facts the
# pass may ask, from which table, at which URL, against which expectation, and which
# verbs it may use.  Eval-only, so it runs on the router.
#
# This is not the same as `just check-eval`'s guard: the guard refuses the shapes
# that would make a fact impossible, and this prints what the pass will read.  A
# rule that can only answer `ok` is refused by the guard, so anything printed here
# has something to compare against.
warden-plan:
    #!/usr/bin/env bash
    set -euo pipefail
    nix eval --impure --json --expr '
      let h = import ./common/hosts.nix; in
      import ./common/night-warden-rules.nix {
        hosts = h;
        records = import ./common/dns-records.nix;
        vlans = import ./common/vlans.nix;
        int = import ./common/int-dns.nix;
        config = import ./common/config.nix;
        endpoints = import ./common/llm-endpoints.nix;
        plans = import ./common/llm-plans.nix;
        health = import ./common/health-thresholds.nix;
        hostname = "services4";
      }
    ' | jq .

# Read-only check that a running box has a rows file this crate version can actually
# read: `--plan` runs the real `rules.rs::load`, so a table the loader refuses — an
# action that is not a row, a severity the table never declared, an empty rule list —
# fails here with the loader's own message instead of at the next nightly pass.  A box
# ahead of its checkout (rule 20) says so here too.
warden-load machine="services4":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services4) : ;;
        *) echo "night-warden runs on services4 (docs/services.md); $machine has no services.night-warden module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        '/run/current-system/sw/bin/night-warden --plan --rows /etc/night-warden/rows.json' | jq .

# The last pass, read from the state file, without asking anyone: the counts by state
# and by severity, which model narrated it, which route, which prompt version, and
# whether the change gate kept the model out.  Nothing is dialled and nothing is
# written, so this is the verb that works during an incident.
warden-status machine="services4":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services4) : ;;
        *) echo "night-warden runs on services4 (docs/services.md); $machine has no services.night-warden module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        '/run/current-system/sw/bin/night-warden --status --rows /etc/night-warden/rows.json --state /var/lib/night-warden/state.json'

# One rule, asked now.  This is the only verb here that opens a socket, and it is
# deliberately narrow: one rule, one read, no baseline (the first night has no previous
# pass, and `--ask` says that rather than inventing a zero), no action, no write.
#
# It exists because a rule the table declares and a fact that disagrees is the thing a
# person wants to see without waiting for 03:17 — and because the answer names its
# source, so a red rule can be read as "the resolver and the table are two facts and
# only one of them is tonight's".
warden-ask rule machine="services4":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services4) : ;;
        *) echo "night-warden runs on services4 (docs/services.md); $machine has no services.night-warden module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        "/run/current-system/sw/bin/night-warden --ask {{ quote(rule) }} --rows /etc/night-warden/rows.json"

# Run the pass now, on the box that owns it.  This is the only verb here that can act,
# and it acts only through the action table with the tiers the module allows — by
# default `observe`, so what this recipe does is read, verify and record.
#
# It is `systemctl start`, not `just deploy`: the timer's unit is the thing that runs a
# pass, and starting it is the same job with the same ExecStart, the same bounds and the
# same `journalctl` record.  The GOLDEN RULE (rule 4) is not involved — nothing here
# changes a generation, so there is nothing to confirm.
warden-run machine="services4":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services4) : ;;
        *) echo "night-warden runs on services4 (docs/services.md); $machine has no services.night-warden module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" 'systemctl start night-warden-pass.service'
    ssh -o BatchMode=yes -o ConnectTimeout=15 "root@${addr}" 'journalctl -u night-warden-pass.service -n 40 --no-pager'

# One MCP body to the crate's own `--mcp` mode: one JSON-RPC body in, one answer out.
# The tools are reads (`plan`, `status`, `findings`, `journal`, `baseline`, `report`);
# a verb on the wire would be a second gate, and the action table is the only place a
# verb lives.
#
# The body is quoted so the `--mcp` half is a single argv element and the ssh half is a
# single command: `sh -c '…'` with a body containing a quote is the shell bug this avoids.
# `printf '%s'` rather than `echo`, so a body with a leading dash is still a body.
warden-tool body machine="services4":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services4) : ;;
        *) echo "night-warden runs on services4 (docs/services.md); $machine has no services.night-warden module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    printf '%s' {{ quote(body) }} | ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        "/run/current-system/sw/bin/night-warden --mcp --rows /etc/night-warden/rows.json --state /var/lib/night-warden/state.json --history /var/lib/night-warden/history --journal /var/lib/night-warden/journal --reports /var/lib/night-warden/reports"

# Where the page is, and the one thing the page cannot do: nothing. It reads files.
warden-page:
    #!/usr/bin/env bash
    set -euo pipefail
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).services4")
    echo "http://${addr}:8094/ — panels: now, headline, findings, what it cannot fix, what it did, what it suggested, provenance"
    echo "unauthenticated: /health and /metrics; everything else needs X-WEBAUTH-USER or X-Warden-Token"
