# JUST — the UniFi OS Server appliance on services1: the wedge guard's verbs.
#
# Part of the justfile: the root justfile imports these, so `just` still resolves
# every recipe from the repo root and `just --list` still shows them.  Split by
# job (AGENTS.md rule 26), so no file here is over 1000 lines.

# --- the MongoDB wedge over the appliance's JVM --------------------------------
#
# **Run these on `services1`.** They read the units `machines/services1/services/
# unifi-os-server.nix` installs; from anywhere else they fail on a missing unit,
# which is not a fact about the controller. What a wedge is, the two measurements
# every threshold is calibrated against, and how to prove one by hand are
# `docs/unifi-os-server.md` §the 27117 wedge.
#
# Neither recipe repeats a threshold, a container name or a thread name. Both ask
# the *deployed unit* what it is configured to do and report what it said, so
# neither can lie after somebody retunes the module — the same reason
# `just llm-hub-status` reads `ExecStart` rather than carrying a port.

# What the wedge guard is configured to do, and what it last concluded.
#
# Four lines, three of which are the unit's own state: the timer (armed, and when
# it next fires), the service's last result (`ExecMainStatus` — 0 healthy, 10
# wedged, 20 could not look, 30 the restart failed, 40 wedged-but-deferred), and
# the heal rate-limit file's timestamp if a heal has run. `ExecStart` is printed
# verbatim so the thresholds you are reading are the ones on the box.
unifi-watchdog-status:
    #!/usr/bin/env bash
    set -uo pipefail
    printf '%-22s %s\n' "timer" "$(systemctl is-active unifi-watchdog.timer 2>&1) (next: $(systemctl show unifi-watchdog.timer -p NextElapseUSecRealtime --value 2>&1))"
    printf '%-22s %s\n' "last run" "$(systemctl show unifi-watchdog.service -p ExecMainStatus -p ExecMainExitTimestamp --value 2>&1 | tr '\n' ' ')"
    printf '%-22s %s\n' "last heal" "$(sudo cat /var/lib/unifi-watchdog/last-heal 2>/dev/null || echo '(never)')"
    echo
    echo "what it actually checks (from the deployed unit, not from this recipe):"
    systemctl show unifi-watchdog.service -p ExecStart --value 2>&1 | tr -s '"' '\n' | grep -vE '^\s*$' | sed 's/^/  /'
    echo
    echo "exit 0 = healthy, 10 = wedged, 20 = could not look, 30 = restart failed, 40 = deferred"

# Run the timer's own check right now, and print what it decided.
#
# Starts the real unit — so with `heal.enable` this can restart the Network
# Application if it is wedged, exactly as the timer would. Use the read-only
# `status` verb above when you want the verdict without the possibility of the
# repair; the two differ only in that, and the difference matters on a live
# controller. The journal line it writes names the thread, its tid and the
# percentage, which is the record to quote.
unifi-watchdog-run:
    #!/usr/bin/env bash
    set -uo pipefail
    MARK="$(date -u +%Y-%m-%dT%H:%M:%S)"
    sudo systemctl start unifi-watchdog.service
    echo "exit=$? (from the unit, not from a copy of its argv)"
    sudo journalctl -u unifi-watchdog --since "$MARK" --no-pager -o cat | tail -5
