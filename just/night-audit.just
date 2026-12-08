# JUST — night-audit: the facts a query cannot answer, asked of one box once a night.
#
# Part of the justfile: the root justfile imports these, so `just` still resolves every recipe from
# the repo root and `just --list` still shows them. Split by job (AGENTS.md rule 26).

# --- night-audit (crates/night-audit, machines/services1/services/night-audit.nix) -------------
#
# Five verbs, and the split between them is the split between the two halves of the crate:
# `audit-run` is the only one that dials or writes, and the other four read. `audit-plan` is
# `nix eval` of the tables alone, so it runs on the router — the box the tables are about and where a
# disagreement is cheapest to see, the precedent being `just netd-render` and `just census-render`.
# Nothing here is build-shaped, so nothing takes `_build-host-guard` (rule 22).
#
# There is no verb, because there is no action table: nothing in this file can change a box beyond
# starting the timer's own unit, and the page records proposals rather than obeying them.
#
# The address is read out of `common/hosts.nix` rather than typed (rule 25), and the hop needs no
# `GIT_SSH_COMMAND` or explicit `-i` because `common/ssh-hop.nix` declares the stanzas for the
# network's own addresses (rule 32). Every ssh here is `-o BatchMode=yes -o ConnectTimeout=5` so a hang
# is the answer rather than a timeout (rule 11).

# The rows the nightly pass will read, as the helper renders them: which facts, from which table, at
# which URL, against which expectation, and which of the two reports every night or only when the
# answer moved. Eval-only, so it runs on the router.
#
# Not the same as `just check-eval`'s guard: the guard refuses the shapes that would make a fact
# impossible (a row that can only answer `ok`, a URL outside the prefixes, a `file` row naming a path
# nothing renders), and this prints what the pass will read. Anything printed here has something to
# compare against.
audit-plan machine="services1":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    nix eval --impure --json --expr '
      let h = import ./common/hosts.nix; in
      import ./common/night-audit-questions.nix {
        hosts = h;
        vlans = import ./common/vlans.nix;
        endpoints = import ./common/llm-endpoints.nix;
        plans = import ./common/llm-plans.nix;
        sshKeys = import ./common/ssh-known-hosts.nix;
        hostname = "services1";
      }
    ' | jq .

# Read-only check that a running box has a document this crate version can actually read: `--config`
# runs the real `config.rs::load`, so a table the loader refuses — a `cmp` the reader has no case for,
# a severity the table never declared, a label with no series, a repeated id, an empty question list —
# fails here with the loader's own message instead of at the next nightly pass. A box ahead of its
# checkout (rule 20) says so here too.
audit-load machine="services1":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services1) : ;;
        *) echo "night-audit runs on services1 (docs/services.md); $machine has no services.night-audit module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        '/run/current-system/sw/bin/night-audit --config' | jq .

# The last pass, read from the state file, without asking anyone: the counts by state and severity,
# which model narrated it, which route, which prompt version, and whether the change gate or the budget
# kept the model out. Nothing is dialled and nothing is written, so this is the verb that works during
# an incident.
audit-status machine="services1":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services1) : ;;
        *) echo "night-audit runs on services1 (docs/services.md); $machine has no services.night-audit module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        '/run/current-system/sw/bin/night-audit --status'

# One question, asked now. The only verb here that opens a socket, and deliberately narrow: one
# question, one read, no baseline (the first night has no previous pass, and `--ask` says that rather
# than inventing a zero), no write.
#
# It exists because a row the table declares and a fact that disagrees is what a person wants to see
# without waiting for 03:19 — and because the answer names its source, so a red row can be read as
# "the table and the wire are two facts and only one of them is tonight's".
audit-ask question machine="services1":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services1) : ;;
        *) echo "night-audit runs on services1 (docs/services.md); $machine has no services.night-audit module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" \
        "/run/current-system/sw/bin/night-audit --ask {{ quote(question) }}"

# Run the pass now, on the box that owns it. The only verb here that dials the model, and it changes no
# box: there is no action table, so what this recipe does is read, judge, narrate and record.
#
# It is `systemctl start`, not `just deploy`: the timer's unit is the thing that runs a pass, and
# starting it is the same job with the same ExecStart, the same bounds and the same `journalctl` record.
# The GOLDEN RULE (rule 4) is not involved — nothing here changes a generation.
audit-run machine="services1":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        services1) : ;;
        *) echo "night-audit runs on services1 (docs/services.md); $machine has no services.night-audit module" >&2; exit 2 ;;
    esac
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).${machine}")
    ssh -o BatchMode=yes -o ConnectTimeout=5 "root@${addr}" 'systemctl start night-audit-pass.service'
    ssh -o BatchMode=yes -o ConnectTimeout=15 "root@${addr}" 'journalctl -u night-audit-pass.service -n 40 --no-pager'

# Where the page is, and the one thing the page cannot do: nothing. It reads files, and an empty panel
# says why it is empty.
#
# Two addresses, because there are two readers. The `*.int` name is the human door (added 2026-12-13,
# rule 14's two rows): `sso = true`, so a browser signs in once and the door puts `X-WEBAUTH-User` on
# the request. The raw address is the un-facaded backend and the `X-Audit-Token` path for a box or a
# script — and it is the only place `/health` answers openly, because an `sso` row gates its whole
# vhost (measured: `https://…/health` is a 302 to login). The name is `common/int-dns.nix`'s, read
# with `CONFIG.LOCAL_DOMAIN` rather than typed (rules 14 and 25).
audit-page:
    #!/usr/bin/env bash
    set -euo pipefail
    addr=$(nix eval --impure --raw --expr "(import ./common/hosts.nix).services1")
    zone=$(nix eval --impure --raw --expr "(import ./common/config.nix).LOCAL_DOMAIN")
    echo "https://night-audit.${zone}/ — panels: now, headline, what it found, what it saw that no question asked for, what it suggested, provenance"
    echo "the door: signs you in (X-WEBAUTH-User); /health behind it is a 302, so scrape the raw address"
    echo "the origin: http://${addr}:8099/ — /health is open, everything else needs X-Audit-Token"
