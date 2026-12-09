# The Pi Room's Windows installs: pGina lockouts, sshd, and what "unreachable" meant

A Pi Room board is two machines sharing a desk: the netboot image this flake builds (`machines/pi-room-sys/`, served by `aibox` over iPXE) and a **Windows 11 install on the local disk**, which the same menu offers as `item local  Windows 11`. The flake builds the first and knows nothing about the second — no module, no service, no check — which is how "I made sure all the Windows installs had OpenSSH servers" could be true while eight of the ten boards answered nothing on 22. This file owns the Windows half: what pGina's lockout message actually reports, the three things that produce it, the four different meanings of one TCP timeout, and the two scripts in `windows/` that fix a desk without opening it up.

Everything below was measured against the live fleet, on 2026-12-13, from `services1` and `gw`, with the numbers reproduced in the tables.

## The pGina message, and what it is not

```text
User hackspacer is Locked in Session 2 but was not authenticated by pGina
It is possible that another Credential Provider was used
or the pGina service has crashed.
```

The text is one branch of one function in the maintained fork (`mutonufoai/pgina`, latest release `3.9.9.12`): `pGina/src/Service/Impl/Service.cs`, the `LoginRequestMessage.LoginReason.Login`/`CredUI` path. The order of checks is the whole diagnosis.

1. `GetSessionContext()` walks **every process on the machine, in every session** — session 0 services, disconnected RDP, everything — and flattens it to a set of usernames (`GetSessionContextParser(-1, …)`). If *any* process is owned by `hackspacer`, `isLoggedIN` is true.

2. `GetInteractiveUserList()` calls `WTSEnumerateSessions` + `WTSUserName` and **ignores session state**, so a locked, a disconnected, or a half-torn-down session all count. A match yields `Locked_sessionID` — the number in the message.

3. It then demands `m_sessionPropertyCache.Get(Locked_sessionID)`, an **in-memory** `ObjectCache<int, List<SessionProperties>>`. Nothing persists it: it is written only when pGina itself completes a login, and dropped only on a `SessionLogoff` session-change event.

4. No key → `Result = false` with that text, and `PerformLoginProcess()` — the plugin chain, the LDAP bind included — is never reached.

**So this is not an LDAP or authentik failure.** No bind happens on this path, and a lockout attempt against `cn=pgina` to "check the directory" would be both useless and dangerous: every LDAP client in the fleet binds as it, which `docs/auth-posix-logins.md` and `docs/follow-ups.md` already say makes that account a single point of failure for the whole fleet. The account's name is the reason the Windows half is called pGina at all.

### The three things that make it happen

* **ARSO — Winlogon Automatic Restart Sign-On.** Windows stores the last interactive user's credentials and signs them back in after an update-initiated restart. That session is created by Winlogon, not by the credential provider, so it never gets a cache key — and it **re-arms on every restart**, which is precisely why "even after rebooting the computer" changed nothing. The upstream reporter who hit the identical message on a clean boot landed here too: the fix is Settings → Accounts → Sign-in options → *"Use my sign-in info to automatically finish setting up my device after an update or restart"*, off.

* **Fast Startup (hybrid shutdown) and Application Recovery & Restart**, which resurrect a session record no provider opened. Maintainer-suggested in the same thread: `HiberbootEnabled = 0`.

* **Upstream issue 136, still open.** `LoginRequestMessage::SessionFromProcessId()` in `pGina/src/Lib/pGinaMessages.h` takes the session of `GetCurrentProcessId()` — LogonUI's *existing* session — so a second user's properties are cached under the **first** session's key, and unlocking the second one fails. The maintainer reproduced it. A "Session 2" in the message on a shared desk is this case more often than not.

### Why a shared account is the worst case

`hackspacer` is the space's generic account (the same name `common/users.nix` gives the uid 2099 NAS home). Step 1 fires on *anyone's* leftover process owned by it — a scheduled task, a `runas`, a stale disconnected session — and step 2 then demands an interactive session pGina opened. So one lingering `hackspacer` session blocks **every** member who reaches that desk, not only the person who left it. The repair is a `logoff` of the named session, not a service restart: restarting `pGina` starts the cache empty, which *guarantees* this message for every session already open.

## One TCP timeout, four different facts

This is the finding worth keeping. From a LAN position, `connect()` to a closed port can fail two ways, and which one it is only means something next to the router's neighbour table.

| Observation | `gw` ARP for the address | What it means |
| --- | --- | --- |
| RST in ~1 ms | REACHABLE | Host up, **nothing listening** — service missing or stopped |
| TIMEOUT at the bound | REACHABLE / DELAY / STALE | Host up, packet **dropped by the inbound filter** |
| TIMEOUT at the bound | FAILED / INCOMPLETE | **Nobody owns the address** — off, asleep, or another VLAN |
| OPEN in ~1 ms | REACHABLE | Reachable; the only row that means "fixed" |

The third row is the trap. A 24-hour DHCP reservation keeps looking "live" in the lease table long after the OS stopped answering, so an address can be reserved, leased, named, and dialled — while nothing behind it exists. `common/hosts.nix` documents the router's own shape for that state (`INCOMPLETE`), and `crates/census/README.md` states the rule that applies: **silence is `unknown`, never `ok`**. `just pi-room-win-check` asks both questions and prints one of those four verdicts per board, so eight unpowered desks are never logged as eight failures.

Measured on the ten reservations, same day, 3 s bound each:

| Address | TCP 22 | `ip -4 neigh` | Verdict at the time |
| --- | --- | --- | --- |
| 10.3.14.101 | OPEN 1 ms | REACHABLE | up (was `FAILED` ~40 min earlier) |
| 10.3.14.102 | OPEN 1 ms | REACHABLE | up |
| 10.3.14.103 | OPEN 0 ms | DELAY | up |
| 10.3.14.104–.110 | TIMEOUT 3003 ms | FAILED | off the wire — not a fault |

`101` appears twice in this file's own history because it changed state during the investigation: a board in modern standby answers ARP again the moment someone wakes it, so a `FAILED` reading is a timestamp, not a verdict. Re-run rather than remember.

## One address, two host keys

`10.3.14.101` and `10.3.14.102` were both recorded in an operator `known_hosts` with the **identical** key blob — the same `AAAAC3NzaC1lZDI1NTE5AAAAIJN34…` on two different MACs. That is not corruption: `machines/pi-room-sys/ssh_host_ed25519_key` is a committed, constant host key, so every board that ever netbooted presented the same identity. When Windows then answers on the same address with its own key, ssh reports `REMOTE HOST IDENTIFICATION HAS CHANGED!` — and that warning is the only thing in the path that notices the address is serving a different machine than the one enrolled.

Two consequences, both load-bearing:

* **Do not relax the check.** `StrictHostKeyChecking=no`, `UserKnownHostsFile=/dev/null`, a `ssh-keygen -R` retry loop, or "always ignore the warning" would make an attacker who can PXE — and who therefore has, per `machines/pi-room-sys/README.md`, *"an initrd with an SSH server … a root shell on the emergency console with no password"* plus the host private key from a public repository — indistinguishable from a real board. The pin is `common/ssh-known-hosts.nix`, rendered to `/etc/ssh/ssh_known_hosts`, the one file every ssh reads; `just known-hosts` regenerates it.

* **The permanent fix is the address split.** Until the netboot path and the Windows install have separate reservations and names, every enrolment of these addresses is a coin flip on which OS answered, and the pin will keep flip-flopping. That is the open item: the `PI-ROOM-*` rows in `common/dns-records.nix`, their `clientIds`, and the guards in `machines/gw/lib/check-network-tables.nix` and `common/check-machine-lists.nix` that refuse a table which forgot one.

## Making SSH answer, and keeping it boring

`Add-WindowsCapability -Online -GroupName OpenSSH~~~~Server` installs `sshd` with **StartType Manual and stopped**. Installing the server is not starting it, and nothing survives a boot until the start type is Automatic — which is why both "I installed it on every install" and "it stopped after the reboot" were true of the same fleet.

`windows/pi-room-ssh-fix.ps1` is the idempotent repair, and the read-back is the deliverable: it re-enables the profile, opens **only** inbound TCP 22 to the two subnets this flake owns, enables only the four `*ICMP4-ER-Req*` rows (found by display group, because the rule name differs between builds — never the whole *File and Printer Sharing* group, which would also open 139 and 445), sets `sshd` Automatic + Running, prints `Get-NetTCPConnection -LocalPort 22 -State Listen`, and exits non-zero if any value disagrees with what it set.

**The exposure the diagnosis created, in numbers.** The state that made ping and 22 answer was a *disabled firewall profile*, and re-measured it also answered:

```text
10.3.14.101  :135 OPEN 1ms   :139 OPEN 1ms   :445 OPEN 1ms   :3389 OPEN 1ms   :5985 REFUSED
10.3.14.102  :135 OPEN 1ms   :139 OPEN 1ms   :445 OPEN 1ms   :3389 OPEN 2ms   :5985 REFUSED
```

That is the RPC/SMB/RDP surface, from any device on VLAN 227, on boxes whose local account mirrors the space's directory, on a VLAN reachable by anyone who can netboot. The `REFUSED` on 5985/5986 is the useful signal: WinRM is not running, so the more auditable `Invoke-Command`/`Enter-PSSession` path is closed and the route SMB-based SYSTEM tooling would take is the least inspectable one available. Scope the rule instead of disabling the profile.

`windows/pi-room-pgina-fix.ps1` does the pGina half: `DisableAutomaticRestartSignOn = 1`, `HiberbootEnabled = 0`, `pGina` pinned to Automatic, `query session` reported per session — and it refuses to guess. It does **not** restart `pGina` (that empties the cache and breaks every live session; `-RestartService` if you have read why), does **not** log anyone out (`-LogoffStale <id>` names one session you looked at first), and does not touch the Credential Provider Filter under `HKLM\SOFTWARE\pGina3.fork`, which is a decision rather than a fix.

`just pi-room-win-check` reads the ten addresses out of `common/dns-records.nix`, dials each with a 3 s bound, asks `gw` (address from `common/hosts.nix`, never typed) for the neighbour state, and prints the verdict table. `just pi-room-win-fix <ip> <pgina|ssh>` copies the committed script to one named board and runs it as the operator's own account, over the existing hop, with host-key verification untouched.

## Fixing the other eight: the runbook

1. `just pi-room-win-check` — which desks are on, and which are `TIMEOUT/FAILED` (i.e. off, and not a fault).

2. For each live board: `just pi-room-win-fix <ip> ssh`, then `just pi-room-win-fix <ip> pgina`.

3. At the desk, **sign the member out** — not lock, not shut down — then log back in through pGina so the new session id enters the cache. A locked session survives a reboot under ARSO; a logged-off one does not.

4. Re-run `just pi-room-win-check` and read `OPEN`, not "it worked".

5. Enrol the key: `just known-hosts`, once the address split lands, so `common/ssh-known-hosts.nix` names these addresses and a future `HAS CHANGED` means what it should.

6. Verify the pGina half by behaviour, not by config: the member logs in at the console, and `lock`-then-unlock works afterwards. Everything before step 6 is a means; that is the end.

## What not to simplify away

* The **read-back at the end of each script**. A script that sets a registry value and prints the value it set proves nothing; a script that re-reads the key, the service, and the listening socket and exits non-zero on disagreement is the same discipline as reading back a rendered systemd unit.

* The **ARP question in `pi-room-win-check`**. Drop it and a powered-off desk becomes a failure and a firewall drop becomes indistinguishable from an outage — the two errors this whole investigation was about.

* **`*ICMP4-ER-Req*` by discovery, never the whole display group.** Enabling *File and Printer Sharing* opens 139 and 445 with it, and 445 plus 135 is the lateral-movement surface, not the ping that was asked for.

* **Host-key verification, unchanged.** No recipe in `just/pi-room-win.just` passes a host-key flag; a changed key is a finding to enrol, not a thing to skip.

* **`psexec` and a disabled profile are not in this design at all.** They were considered and rejected: SYSTEM-level remote execution over SMB, from a credential that exists nowhere in the tree, leaving no rendered artefact and no provenance. The auditable equivalents — WinRM (5985, not running) and the authenticated SSH hop — are named above, and a per-box credential is the open item, on the same reasoning as AGENTS.md rule 33.

* The **`01:<mac>` vs DUID-EN distinction**. A DHCP client-id of `01:xx:xx…` means "no client-id presented, matched on MAC" and is *not* evidence of which OS holds an address; these boards show both shapes on the same VLAN, and reading the shape as an identity is the mistake that sent the first pass down the wrong path.
