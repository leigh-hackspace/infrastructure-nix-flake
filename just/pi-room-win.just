# JUST — the Pi Room's Windows installs: pGina, sshd, and the ten desks' real state.
#
# Part of the justfile: the root justfile imports these, so `just` still resolves every
# recipe from the repo root and `just --list` still shows them.  Split by job (AGENTS.md
# rule 26), so no file here is over 1000 lines.

# --- pi-room-win (windows/pi-room-pgina-fix.ps1, windows/pi-room-ssh-fix.ps1) --------
#
# The Pi Room boards are dual-boot: `machines/aibox/netboot.nix`'s iPXE menu offers the
# netboot image *and* `item local  Windows 11`, and only the Linux half is a
# `nixosConfiguration` this flake builds.  The Windows half has no module, no service,
# and nothing in the tree verifying it, which is how "I made sure every install had an
# OpenSSH server" could be true while eight of the ten answered nothing on 22.
#
# `docs/pi-room-windows.md` owns why: the pGina `Locked in Session N` message is the
# service refusing an unlock for a session it never opened (an in-memory cache, so
# neither a reboot nor a service restart heals it), and the identical TCP timeout means
# three different things depending on the router's ARP entry.
#
# None of this is build-shaped, so nothing here takes `_build-host-guard` and all of it
# runs on `gw`: `pi-room-win-check` opens no socket a human could not open by hand,
# writes nothing, and asks the router for a table it already serves.  `pi-room-win-fix`
# is the only verb that changes state, and it changes it on one named Windows box, from
# a committed script — never via PsExec, never with the firewall profile disabled, and
# never with host-key checking relaxed.
#
# The addresses come from `common/dns-records.nix` rather than being typed (rule 25:
# "read `common/hosts.nix` before concluding anything from a failed `ssh`/`ping`"), the
# router's address from `common/hosts.nix`, and every wait is bounded (rule 11), so a
# dead desk reads as a verdict rather than as a hung command.

# Ask all ten reservations three questions and print one verdict per board:
#
#   OPEN            sshd answered (bounded at 3 s; ~1 ms with RST is *this*, not a fault)
#   REFUSED         host up, sshd NOT listening — install it, or `Start-Service sshd`
#   TIMEOUT/REACH   host up, inbound dropped — the firewall profile or a missing rule
#   TIMEOUT/FAILED  nobody owns the address: off, asleep, or on another VLAN
#   TIMEOUT/none    the router has no neighbour entry yet — UNKNOWN, never `ok`
#
# The last two rows are the whole point of asking the router as well as the box: a
# timeout with `FAILED` and a timeout with `REACHABLE` look the same from one socket and
# mean opposite things.  Read-only; `query session` on the box is the next step.
pi-room-win-check:
    #!/usr/bin/env bash
    set -euo pipefail
    # The ten reservations, in the table's own order, without typing an address.
    #
    # The state is `$NF`, not `$4`: an `ip -4 neigh` line has two shapes.  A resolved one
    # is `<ip> lladdr <mac> <state>` and an unresolved one is `<ip> FAILED` with no
    # `lladdr` at all, so a fixed column index reads the MAC on one and an empty string
    # on the other — which is exactly the `none` vs `FAILED` distinction the verdict
    # turns on.  Last field is the state in both shapes.
    IPS=$(nix eval --impure --json --expr '
      let r = import ./common/dns-records.nix;
      in builtins.map (n: r."${n}".ipv4)
           [ "PI-ROOM-01" "PI-ROOM-02" "PI-ROOM-03" "PI-ROOM-04" "PI-ROOM-05"
             "PI-ROOM-06" "PI-ROOM-07" "PI-ROOM-08" "PI-ROOM-09" "PI-ROOM-10" ]
    ' | tr -d '[]" ' | tr ',' '\n')
    ROUTER=$(nix eval --impure --json --expr '(import ./common/hosts.nix).router' | tr -d '"')
    # One bounded hop for the router's own view of who is on the wire.
    NEIGH=$(ssh -o ConnectTimeout=5 -o BatchMode=yes "leigh-admin@${ROUTER}" 'ip -4 neigh show dev vlan227')
    printf '%-14s %-8s %-22s %s\n' ADDRESS TCP22 ROUTER-ARP VERDICT
    for ip in ${IPS}; do
        state=$(printf '%s\n' "${NEIGH}" | awk -v a="${ip}" '$1==a {print $NF; found=1} END {if (!found) print "none"}')
        rc=0
        timeout 3 bash -c "exec 3<>/dev/tcp/${ip}/22" 2>/dev/null || rc=$?
        case "${rc}" in
            0)   tcp22=OPEN ;;
            1)   tcp22=REFUSED ;;
            124) tcp22=TIMEOUT ;;
            *)   tcp22="ERROR-${rc}" ;;
        esac
        case "${rc}:${state}" in
            0:*)              verdict="OPEN — sshd answers" ;;
            1:*)              verdict="REFUSED — up, sshd not listening" ;;
            124:REACHABLE)    verdict="TIMEOUT — inbound dropped: check the firewall profile" ;;
            124:DELAY)        verdict="TIMEOUT — inbound dropped: check the firewall profile" ;;
            124:STALE)        verdict="TIMEOUT — inbound dropped: check the firewall profile" ;;
            124:FAILED)       verdict="TIMEOUT — off the wire: powered off or another VLAN" ;;
            124:*)            verdict="TIMEOUT — neighbour state ${state}: UNKNOWN" ;;
            *)                verdict="ERROR rc=${rc} neighbour state ${state}: UNKNOWN" ;;
        esac
        printf '%-14s %-8s %-22s %s\n' "${ip}" "${tcp22}" "${state}" "${verdict}"
    done

# Apply one committed script to one named board, over the existing hop.
#
# Takes the board's address (read it from `just pi-room-win-check`, never from memory)
# and which fix — `pgina` or `ssh` — and runs `windows/<name>-fix.ps1` on it as the
# operator's own account, so the change is the script in this repo, reviewable, rather
# than an undocumented invocation of a SYSTEM remote-exec tool.  Host-key verification is
# left exactly as `common/ssh-known-hosts.nix` renders it: a `REMOTE HOST IDENTIFICATION
# HAS CHANGED!` here is a *finding*, not a thing to pass a flag at, because the same
# address has answered as both the netboot image and Windows (see the doc's "One address,
# two host keys"), and enrolling the new key is `just known-hosts`.
#
# The identity file is not in the flake: `~/.ssh/id_pi_room` is a per-operator key that
# already exists on the desks' admin accounts.  Override with PI_ROOM_WIN_KEY; a per-box
# key registered for automation is the open item, per the same discipline as rule 33.
pi-room-win-fix ip name:
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{name}}" in
        pgina) script=windows/pi-room-pgina-fix.ps1 ;;
        ssh)   script=windows/pi-room-ssh-fix.ps1 ;;
        *) echo "name must be 'pgina' or 'ssh'"; exit 2 ;;
    esac
    key="${PI_ROOM_WIN_KEY:-$HOME/.ssh/id_pi_room}"
    [ -r "${key}" ] || { echo "no identity file at ${key}: set PI_ROOM_WIN_KEY"; exit 1; }
    echo "== copying ${script} to {{ip}}"
    scp -i "${key}" -o ConnectTimeout=5 -o BatchMode=yes "${script}" "leigh-admin@{{ip}}:pi-room-$(basename "${script}")"
    echo "== running on {{ip}} (elevated: the scripts require RunAsAdministrator)"
    ssh -i "${key}" -o ConnectTimeout=5 -o BatchMode=yes "leigh-admin@{{ip}}" \
        "powershell -NoProfile -ExecutionPolicy Bypass -File C:/Users/leigh-admin/pi-room-$(basename "${script}")"
    echo "== read back: just pi-room-win-check"
