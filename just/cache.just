# JUST — the fleet's shared build cache, and aibox's parked-AI build window.
#
# Part of the justfile: the root justfile imports these, so `just` still
# resolves every recipe from the repo root and `just --list` still shows
# them.  Split by job (AGENTS.md rule 26), so no file here is over 1000
# lines, and the guard that enforces that rule now sees justfiles.
#
# What this is for, in one measured sentence: a two-file change cost a 22-minute
# `just deploy services1` that built 1,364 derivations on a 4-core box, and about 19
# minutes of that was work the network had already done — deleted by its own garbage
# collector (`common/nix-gc.nix`) or compiled by some other box (`common/build-cache.nix`).
# The receipts, the phase table and the verbs that reproduce them are in
# `docs/building-rust-code.md`, "What a deploy actually spends its time on".
#
# Rule 22 survives this file: nothing here delegates a build.  Every byte that moves is a
# *store copy*, and a box only ever builds what it asked for.  `just cache-warm` asks aibox
# — by name, on purpose, with its engines parked — to build something into the shared
# store; it is not a background builder and no switch reaches it.
#
# Two conventions in this file, both learned the hard way elsewhere in the tree:
#   * remote scripts are written by `printf | base64 -d`, never by a heredoc inside a
#     recipe that sshs into `bash -s`: `just` strips one indentation level and the inner
#     terminator survives indented, which bash reads as an unterminated here-document
#     (`just/deploy.just` documents that failure mode);
#   * every wait is polled against a unit's state and bounded (AGENTS rule 11), so a hub
#     that stops answering is an answer, not a hang.

# The hub, read from the table the module reads.  Lazy (`:=`), so a recipe that never
# touches the network never pays for an evaluation.
HUB := "$(nix eval --impure --raw --expr 'let h = import ./common/hosts.nix; in h.aibox')"

# The cache hub: what it holds, who published it, and what is still spooling here.
#
# The hub is aibox's store (`common/build-cache.nix`) and what it holds is its rooted set —
# that directory's size *is* the cache's disk cost.  A spool that only grows means the box
# cannot reach the hub, and `journalctl -u infra-cache-push -b` there says why.
cache-status:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "=== hub {{ HUB }}"
    # `du -L`, not plain `du`: the roots are symlinks, and without -L this counted the links —
    # "701 paths, 2.1M" for a cache holding gigabytes, under a header that says this number *is*
    # the cache's disk cost.
    timeout 40 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
      'echo "  rooted: $(find /nix/var/nix/gcroots/infra-cache -xdev -type l 2>/dev/null | wc -l) paths, $(du -shcL /nix/var/nix/gcroots/infra-cache 2>/dev/null | tail -1 | cut -f1)"; df --output=avail -BG / | tail -1 | sed "s/^/  free on hub:/"; for d in /nix/var/nix/gcroots/infra-cache/*/; do [ -d "$d" ] || continue; printf "  %-12s %5s paths, newest %s\n" "$(basename "$d")" "$(ls "$d" | wc -l)" "$(ls -t "$d" 2>/dev/null | head -1 | cut -c1-46)"; done' \
      || echo "  hub unreachable"
    echo "=== here ($(hostname))"
    if [ -r /var/lib/infra-build-cache/spool ]; then
        echo "  spool: $(wc -l < /var/lib/infra-build-cache/spool) path(s) waiting"
    else
        echo "  spool: none — this box publishes nothing (infra.buildCache.push = false?)"
    fi
    journalctl -u infra-cache-push --no-pager -n 3 -o cat 2>/dev/null | sed 's/^/  /' || echo "  (nothing published from this box yet)"

# Publish what this box has built now, instead of waiting for the 15-minute timer.
#
# The same unit the timer runs, started by hand.  Worth typing in the gap between finishing a
# change and deploying it somewhere else: the second box then fetches instead of compiling.
cache-push:
    sudo systemctl start infra-cache-push.service
    journalctl -u infra-cache-push --no-pager -n 8 -o cat

# Warm the cache for one machine (or `all`) by building it on the hub with the engines parked.
#
# The command that turns a cold-box deploy into a download: park aibox's AI workload
# (`machines/aibox/offload.nix`), build that machine's toplevel into the hub's store, hold it
# with a GC root, restore everything — including when the build fails.  `just deploy` then
# pulls it and compiles nothing.  Run it wherever the commit is: the hub is fast-forwarded to
# *this box's* HEAD over the hop, so warming works before anything is pushed (rule 33).
cache-warm machine="all":
    #!/usr/bin/env bash
    set -euo pipefail
    machine={{ quote(machine) }}
    case "$machine" in
        all) machines="services1 services2 services3 services4 aibox gw pi-room-sys" ;;
        services1|services2|services3|services4|aibox|gw|pi-room-sys) machines="$machine" ;;
        *) echo "unknown machine: $machine" >&2; exit 2 ;;
    esac
    me=$(hostname)
    case "$me" in gw) hkey=router ;; *) hkey=$me ;; esac
    here=$(nix eval --impure --raw --expr "let h = import ./common/hosts.nix; in if builtins.hasAttr \"$hkey\" h then h.$hkey else \"\"")
    repo=$(git rev-parse --show-toplevel)
    echo "=== HEAD here: $(git log -1 --format='%h %s' | cut -c1-60)"
    for m in $machines; do
        unit="infra-warm-${m}-$$"
        rscript="/var/tmp/infra-warm-${m}-$$"
        body=$(printf '%s\n' \
            'set -uo pipefail' \
            'export PATH="/run/current-system/sw/bin:/run/current-system/sw/sbin:$PATH"' \
            'cd ~/Projects/infrastructure-nix-flake || exit 1' \
            'here=$1; repo=$2; m=$3' \
            'if [ -n "$here" ] && [ "$here" != "$(hostname)" ]; then' \
            '    GIT_SSH_COMMAND="ssh -i $HOME/.ssh/agent-hop-key -o BatchMode=yes -o IdentitiesOnly=yes -o ConnectTimeout=5" git fetch -q "ssh://leigh-admin@$here$repo" main' \
            '    git merge -q --ff-only FETCH_HEAD || echo "  hub diverged (rule 20): building its own HEAD"' \
            'else' \
            '    git fetch -q origin && git merge -q --ff-only origin/main || echo "  hub cannot fetch origin: building its own HEAD"' \
            'fi' \
            'echo "  hub at $(git log -1 --format=%h)"' \
            'out=$(nix build --no-link --print-out-paths ".#nixosConfigurations.$m.config.system.build.toplevel") || exit 1' \
            'echo "$out"' \
            '# `nix build --no-link` leaves no GC root, so a warm is reachable by nothing but its' \
            '# own recency — and this box GCs on a timer. 2026-11-29: after warming three' \
            '# systems, `nix store gc --dry-run` named 9,474 paths for deletion, all three' \
            '# toplevels among them. One link per machine, replaced by the next warm; common/' \
            '# build-cache.nix owns warmRootsDir and why it is never swept.' \
            'wroot=/nix/var/nix/gcroots/infra-warm' \
            'if mkdir -p "$wroot" 2>/dev/null && ln -sfn "$out" "$wroot/$m" 2>/dev/null; then' \
            '    echo "  rooted: $wroot/$m"' \
            'else' \
            '    echo "  NOT ROOTED — the hub can collect this closure before the fleet fetches it"' \
            'fi' \
            | base64 -w0)
        echo "=== $m: warming on the hub as $unit (engines parked for the duration)"
        # Best-effort by design, and the reason is measured: on a hub that is compiling five
        # systems' closures with the AI parked, an ssh session can sit in the backlog for
        # minutes, and a bare `timeout 300 ssh` under `set -e` aborts the whole run — twice,
        # both times *after* the transient unit had been started, so the hub kept building and
        # restoring engines behind a recipe that had already exited 124 and stopped at machine
        # 3 of 6. Nothing here has to succeed; the unit is the work. So: try, and if the
        # transport is the thing that failed, say which and go on.
        timeout 300 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
            "echo $body | base64 -d > $rscript.sh && printf '%s\n' 'set -uo pipefail' 'bash $rscript.sh $here $repo $m' > $rscript" \
            || { echo "  $m: could not stage the build script on the hub (ssh stalled); skipping"; continue; }
        timeout 300 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
            "sudo -n systemd-run --collect --unit=$unit --property=Type=oneshot --property=TimeoutStartSec=6h infra-offload-run $rscript" > /dev/null \
            || { echo "  $m: systemd-run did not answer; check 'systemctl status $unit' on the hub before retrying"; continue; }
        just _offload-wait "$unit" || echo "  $m: the wait gave up; the unit $unit keeps building on the hub (rule 11: poll it there)"
        timeout 300 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" "rm -f $rscript $rscript.sh" || true
    done
    just cache-status || true

# Run one build of your choosing on the hub with the AI workload parked, then restore it.
#
# The escape hatch under `cache-warm`: the same park and restore, any command.  Pass it as one
# quoted argument.  It runs as the operator in the hub's own checkout, so it sees the hub's
# git state — warm first if it depends on a commit the hub does not have.
offload-build command:
    #!/usr/bin/env bash
    set -euo pipefail
    unit="infra-offload-$$"
    rscript="/var/tmp/infra-offload-$$"
    body=$(printf '%s\n' 'set -uo pipefail' 'export PATH="/run/current-system/sw/bin:/run/current-system/sw/sbin:$PATH"' 'cd ~/Projects/infrastructure-nix-flake' {{ quote(command) }} | base64 -w0)
    timeout 300 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
        "echo $body | base64 -d > $rscript.sh && printf '%s\n' 'set -uo pipefail' 'bash $rscript.sh' > $rscript"
    echo "=== running on the hub as $unit (engines parked)"
    timeout 300 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
        "sudo -n systemd-run --collect --unit=$unit --property=Type=oneshot --property=TimeoutStartSec=6h infra-offload-run $rscript" > /dev/null
    just _offload-wait "$unit" || echo "the wait gave up; the unit $unit keeps running on the hub"
    timeout 300 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" "rm -f $rscript $rscript.sh" || true

# Poll a parked build to completion, then show its log.  Three missed probes and this gives
# up with the unit named, because "the hub stopped answering" must not look like "still
# building" (AGENTS rule 11).
_offload-wait unit:
    #!/usr/bin/env bash
    set -uo pipefail
    misses=0
    while :; do
        state=$(timeout 25 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
            "systemctl is-active {{ quote(unit) }}" 2>/dev/null) || true
        case "$state" in
            active|activating) misses=0; echo "  $state"; sleep 30; continue ;;
            failed|inactive) break ;;
            *) ;;
        esac
        misses=$(( misses + 1 ))
        if [ "$misses" -ge 6 ]; then
            # Three minutes of unanswered probes on a box that is compiling the fleet's
            # closures is a busy hub, not a dead one. Say which it looks like, name the unit,
            # and exit 0: the transient unit is systemd's, not this shell's child, so it is
            # still running and the AI still comes back on its own. Aborting the caller here
            # is what stopped `cache-warm all` after machine 2 of 6 while the hub carried on
            # building, engines parked, behind a recipe that had already reported failure.
            echo "  lost contact with the hub after ~3min of probes; {{ unit }} is almost certainly still building there"
            echo "  read it with: ssh leigh-admin@{{ HUB }} 'journalctl -u {{ unit }} -b -o cat | tail'  (or just cache-status)"
            exit 0
        fi
        sleep 30
    done
    timeout 120 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
        "journalctl -u {{ quote(unit) }} --no-pager -o cat | tail -14 | sed 's/^/    /'" || true

# Park aibox's AI workload by hand, for at most the watchdog's stale window.
#
# Normally nobody types this: `cache-warm` and `offload-build` park and restore inside one
# unit.  It exists because the same window suits an interactive `nix build`.  A pause here is
# a pause with an expiry — `infra-ai-resume-watch.timer` puts the engines back once the flag
# ages past `infra.offload.staleAfterHours` — so parking the AI cannot quietly become the
# state a box is left in until someone notices.
ai-pause:
    timeout 40 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
      'sudo -n mkdir -p /run/infra-offload && sudo -n touch /run/infra-offload/active && sudo -n systemctl stop strata llama-server whisper-server whisper-ws 2>&1 | tail -2; echo "aibox: AI parked (watchdog resumes after the stale window; just ai-resume ends it early)"'

# Put aibox's AI workload back now and clear the pause flag.
ai-resume:
    timeout 60 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
      'sudo -n rm -f /run/infra-offload/active; sudo -n systemctl start strata whisper-server whisper-ws 2>&1 | tail -2; sleep 3; systemctl is-active strata whisper-server whisper-ws | paste -sd" " - | sed "s/^/aibox: /"'

# Why did that build take so long? Answered from the store, not from the build log.
#
# The build log has no timestamps; the store DB has a registration time and a deriver for
# every path, so "new work" and "work already done, whose output the collector deleted" are
# distinguishable after the fact — and the second number is the one `keep-outputs` removes.
# Takes a machine name (or nothing, for this box) and any window `date -d` understands.
# The analysis itself lives in `common/why-rebuild.sh` so it can be read and run by hand.
why-rebuild machine="" since="1 hour ago":
    #!/usr/bin/env bash
    set -euo pipefail
    machine="{{ machine }}"
    if [ -n "$machine" ]; then
        addr=$(nix eval --impure --raw --expr "let h = import ./common/hosts.nix; in h.${machine}")
        timeout 40 cat common/why-rebuild.sh | timeout 300 ssh -o BatchMode=yes -o ConnectTimeout=5 \
            "leigh-admin@$addr" "cat > /tmp/why-rebuild.sh && bash /tmp/why-rebuild.sh {{ quote(since) }}; rm -f /tmp/why-rebuild.sh"
    else
        bash common/why-rebuild.sh {{ quote(since) }}
    fi

# Evaluate every machine's toplevel on the hub, with this working tree applied — and build nothing.
#
# `just check-eval` deliberately evaluates **no machine** (that is the router's whole deal, AGENTS
# rule 22), and `just check` is not eval-only and refuses on `gw`. So between those two there is no
# gate at all that ever evaluates a machine config on the box where work is done — which is how
# three bugs in one afternoon got as far as a deploy: a module nothing enabled, `lib.strings.
# boolToString`, and a bare `literalExpression` in a `defaultText`. Each was caught by hand, by
# fetching this box's `main` into a scratch worktree on the hub, applying the dirty tree over it,
# and evaluating `system.build.toplevel.drvPath` — instantiation only, nothing compiled, on a box
# that is allowed to compile anyway. This recipe is that procedure, so the next person does not
# re-invent it at 16:00 with a live deploy in flight.
#
# It evaluates the *working tree*, staged and unstaged: new files must be `git add`ed first (rule 5
# — an untracked file is invisible to the flake, and so to this).
check-machines machine="all":
    #!/usr/bin/env bash
    set -euo pipefail
    want={{ quote(machine) }}
    case "$want" in
        all) machines="services1 services2 services3 services4 aibox gw pi-room-sys" ;;
        *)
            # Reject a bad name here, in a second. `just check-machines machine=all` is how this
            # was first mistyped (just hands `name=value` to a positional), and the mistake cost a
            # full pass over the fleet before the hub reported that no attribute called
            # `machine=all` exists. The list is the flake's own `nixosConfigurations`, asked with
            # `flake show` (which prints the type without evaluating the config, so it is seconds)
            # — *not* `common/hosts.nix`, whose key for the router is `router`, not `gw`.
            valid=$(timeout 120 nix flake show --json 2>/dev/null | jq -r '.nixosConfigurations | keys_unsorted | join(" ")' 2>/dev/null || echo "")
            if [ -n "$valid" ]; then
                case " $valid " in
                    *" $want "*) machines="$want" ;;
                    *) echo "  '$want' is not a machine. Names: $valid (or all)"; exit 1 ;;
                esac
            else
                machines="$want"   # could not ask the flake; let the hub give the real answer
            fi
            ;;
    esac
    repo=$(git rev-parse --show-toplevel)
    if ! git diff --quiet --ignore-submodules HEAD 2>/dev/null; then
        echo "  working tree is dirty: applying it over the hub's checkout (stage new files first — rule 5)"
        dirty=1
    else
        dirty=0
    fi
    here=$(hostname); case "$here" in gw) hkey=router ;; *) hkey=$here ;; esac
    here_addr=$(nix eval --impure --raw --expr "let h = import ./common/hosts.nix; in if builtins.hasAttr \"$hkey\" h then h.$hkey else \"\"")
    news=$(git diff HEAD --name-only --diff-filter=A | tr '\n' ' ')
    pw=$(mktemp); git diff HEAD > "$pw"
    timeout 120 cat "$pw" | timeout 120 ssh -o BatchMode=yes -o ConnectTimeout=5 \
        "leigh-admin@{{ HUB }}" "cat > /tmp/check-machines.patch"
    rm -f "$pw"
    body=$(printf '%s\n' \
        'set -uo pipefail' \
        'w=/tmp/check-machines-wt' \
        'cd ~/Projects/infrastructure-nix-flake || exit 1' \
        'here=$1; repo=$2; dirty=$3; news=$4; shift 4' \
        'git worktree remove --force "$w" 2>/dev/null' \
        'GIT_SSH_COMMAND="ssh -i $HOME/.ssh/agent-hop-key -o BatchMode=yes -o IdentitiesOnly=yes -o ConnectTimeout=5" git fetch -q "ssh://leigh-admin@$here$repo" main || git fetch -q origin' \
        'git worktree add -f --detach "$w" FETCH_HEAD >/dev/null 2>&1 || exit 1' \
        'cd "$w" || exit 1' \
        'if [ "$dirty" = 1 ]; then git apply /tmp/check-machines.patch || { echo "  patch did not apply: is the hub behind? pass nothing and retry"; exit 1; }; [ -n "$news" ] && git add -N $news; fi' \
        'echo "  hub worktree at $(git log -1 --format=%h)$([ "$dirty" = 1 ] && echo " + working tree")"' \
        'rc=0' \
        'for m in "$@"; do printf "  %-12s " "$m"' \
        '  if out=$(timeout 900 nix eval --raw ".#nixosConfigurations.$m.config.system.build.toplevel.drvPath" 2>/tmp/cm-err); then' \
        '      printf "ok  %s\n" "$(basename "${out:-?}" | cut -c1-58)"' \
        '    else' \
        '      printf "FAIL\n"; tail -14 /tmp/cm-err | sed "s/^/      /"' \
        '      rc=1' \
        '    fi' \
        '  done' \
        'cd ~/Projects/infrastructure-nix-flake && git worktree remove --force "$w" 2>/dev/null' \
        'exit $rc' \
        | base64 -w0)
    timeout 120 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
        "cat /tmp/check-machines.patch >/dev/null 2>&1" || true
    timeout 1800 ssh -o BatchMode=yes -o ConnectTimeout=5 "leigh-admin@{{ HUB }}" \
        "echo $body | base64 -d | bash -s '$here_addr' '$repo' '$dirty' '$news' $machines"
