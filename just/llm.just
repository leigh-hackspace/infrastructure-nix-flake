# The inference inventory: `llm.int.leighhack.org`, `crates/llm-hub`, and the state file
# its prober writes. The facts on the page are discovered from the engines, so these
# recipes do not answer "what is the context window" — they ask the running hub what the
# engines said, and when. `docs/llm-hub.md` owns the design and the receipts;
# `machines/services1/services/llm-hub.nix` owns the units, the paths and the port.
#
# None of them duplicates a path or a port: the two units and their arguments are the
# authority, so the port is read out of the rendered unit rather than copied here, which
# is the same rule the hub applies to model ids (AGENTS.md rule 31).

# Ask the engines now, instead of waiting for the timer, and show what that pass said.
llm-hub-probe:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! systemctl list-unit-files llm-hub-probe.service --no-legend | grep -q llm-hub-probe; then
        echo "llm-hub-probe.service is not installed on this box." >&2
        echo "  It is a unit of services1: run this there (AGENTS.md rule 27 — hostname first)." >&2
        exit 1
    fi
    # `start`, not `restart`: the timer's unit is a oneshot, so `start` runs one pass and
    # the journal tail below is that pass and not the previous one. It exits 0 even when
    # every engine is down, by design — the sentence naming the dead engine is the output.
    sudo systemctl start llm-hub-probe.service
    sudo journalctl -u llm-hub-probe.service -n 8 --no-pager -o cat

# The live snapshot, as the hub itself serves it: the same bytes `/state` answers with,
# and therefore the same answer a gatus check sees. Ported out of the unit's own
# ExecStart, because a recipe with a port in it is a recipe that lies after a change.
llm-hub-status:
    #!/usr/bin/env bash
    set -euo pipefail
    port=$(systemctl show llm-hub.service -p ExecStart --value 2>/dev/null \
        | tr ' ' '\n' | grep -A1 -- '--port' | tail -1 || true)
    if [ -z "${port:-}" ] || ! [[ "$port" =~ ^[0-9]+$ ]]; then
        echo "cannot read --port from llm-hub.service — is infra.llmHub.enable on here?" >&2
        exit 1
    fi
    echo "  llm-hub.service is on 127.0.0.1:$port; /state is what a check reads:"
    # `--fail-with-body` so a 503 ("no probe yet") prints its reason instead of vanishing:
    # the distinction between a hub that has never probed and a fleet that runs nothing is
    # the one this service refuses to blur, and a `curl -f` that prints nothing blurs it.
    curl -sS -m 10 --fail-with-body "http://127.0.0.1:$port/state" || {
        echo "  (the hub refused the request — that is the answer, not a failure of this recipe)" >&2
        exit 1
    }
    echo
    echo "  and the same facts as ages and source lines: http://127.0.0.1:$port/"

# The whole path a person takes: name -> router's DNS -> front door -> origin vhost ->
# loopback socket. Run it from any box on the LAN, not only from services1 — a green
# `llm-hub-status` and a red run of this one is a door or DNS problem, not an engine one.
llm-hub-door:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "  llm.int.leighhack.org answers with:"
    # Resolved here rather than asked of the flake: a recipe that runs `nix eval` would
    # cold-evaluate the whole flake on the router, which is the one box this recipe is
    # likely to be typed on and the one box AGENTS.md rule 22 says must not pay for an
    # evaluation of somebody else's machine. The IP is the fact; which box answers it is
    # `common/int-dns.nix`'s business, and a wrong answer there shows up one line below.
    host=$(getent hosts llm.int.leighhack.org | awk '{print $1; exit}')
    # Spelled as an if because a `${host:-…}` default cannot say this: bash refuses a `(`
    # inside a parameter expansion, so the one-line form was a *bash syntax error at recipe
    # run time* — the recipe could never have run, and no gate parses the bash inside a
    # recipe (`just check` checks names, paths and doc pointers, not shells).
    if [ -n "${host:-}" ]; then
        echo "    resolves to $host"
    else
        echo "    resolves to NOTHING — the router's DNS table has no llm row (common/int-dns.nix)"
    fi
    # SSE-style tolerance is not needed here, but the timeout is: the door answers slowly
    # when an engine is mid-generation, and "it is slow" and "it is down" are different
    # incidents.
    code=$(curl -sS -m 20 -o /tmp/llm-hub-door.html -w '%{http_code}' https://llm.int.leighhack.org/ || echo 000)
    echo "    GET / -> HTTP $code ($(wc -c </tmp/llm-hub-door.html) bytes)"
    if [ "$code" = "200" ]; then
        # The proof that the page is a snapshot and not a hand-written list: every card on
        # it carries an `asked` age, and the file beside it carries the same numbers as
        # unix seconds.
        grep -o 'asked [^<]*' /tmp/llm-hub-door.html | sed 's/^/      /' || echo "      (no 'asked' line — the page has no cards)"
    else
        echo "      not 200: check 'just llm-hub-status' on services1 first, then the door's error log" >&2
        exit 1
    fi
