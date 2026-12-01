# The UPS on `gw`, the notices it sends, and the power-off it drives

Written 2026-10-28, the day a **Back-UPS XS 1400U** appeared on the router's USB port. What is deployed lives in `machines/gw/ups.nix` (NUT, the outage timer, the notices, the target list) and `crates/ups-watchdog/` (the notice delivery and the ordered power-off). The UPS is on the **router**, not on a service box, and that one fact is why this is a policy module and a Rust program instead of `power.ups.enable = true`: a router that dies hard takes the DNS, the leases, the default route and the NFS path to the NAS away from boxes that are still drawing current.

**Nothing here had been through a real outage until 2026-11-28**, and that one measured four things, three of them *against* what this file says. §7b is that afternoon end to end; §7 is still the list of what is unproven, with §7b's receipts folded into the items it answers.

---

## 1. What is attached, and why the kernel is not the answer

Read off `gw` on 2026-10-28:

```
usb 2-1.2   idVendor=051d idProduct=0002   American Power Conversion
Back-UPS XS 1400U  FW:926.T2 .I USB FW:T2   serial 4B1836P34201
hid-generic 0003:051D:0002.0005: hiddev97,hidraw4
```

`lsusb` sees it and the kernel has claimed it, which is as far as Linux goes: this model is **HID-only** and there is **no in-kernel driver for APC's HID UPS protocol**. `/sys/class/power_supply` is empty and always will be, and `upower` has nothing to show. That is not a bug to fix — it is why NUT (`power.ups`, whose module in this nixpkgs is `nixos/modules/services/monitoring/ups.nix`) has to own `/dev/hidraw4`: `usbhid-ups` is the maintained implementation of APC's HIDP dialect. Anything that "just reads the battery" without NUT means implementing that protocol against a device that will not be unplugged for testing.

## 2. Who decides what

| Question | Owner | Why that owner |
| --- | --- | --- |
| is the UPS discharging? | NUT: `upsdrv` (`usbhid-ups`) → `upsd` (loopback :3493) → `upsmon` | protocol, and the notification stream |
| for how long before acting? | `upssched`, in the generated `/etc/nut/upssched.conf` | `AT ONBATT * START-TIMER … 300` + `AT ONLINE * CANCEL-TIMER …` is exactly the semantics wanted, in the one component that is restarted by nothing else |
| **tell everyone, and say how long** | `ups-notice.service` → `ups-watchdog broadcast` | see §3 |
| does the box still have mains *now*? | `ups-watchdog`'s re-check (advisory; `plan::decide`) | a lost `ONLINE` must not power off a building with mains; a broken `upsc` must not be a battery-to-zero |
| whom do we tell, in what order, over what? | `ups-watchdog run`, from `shutdownTargets` in `machines/gw/ups.nix` | NUT has never heard of the rest of the network |
| does the UPS drop its load? | NUT's `ups-killpower.service` at shutdown, armed by POWERDOWNFLAG | §5 |

**There is one countdown in this design and it is not in Rust.** A second timer would be a second timer to disagree with, which is the same mistake `AGENTS.md` rule 26 is about for tables. `upsmon`'s own `SHUTDOWNCMD` is pointed at the same systemd unit the timer is, so *`upsmon` deciding, the timer expiring and a human starting the unit* all arrive at one sequence: two ways to power off a router is the two-DHCP-servers mistake wearing a different hat. The unit is `RemainAfterExit`, so `upsmon`'s habit of re-running `SHUTDOWNCMD` every five seconds is a no-op rather than a second pass over the fleet.

## 3. The notices, and why there are three of them

A power cut at 02:40 is unattended, but a power cut is also the only time anyone at the hackspace wants to be told *before* something happens to their box. Three messages, each sent to **every server over ssh `wall`, and to this box's own terminals** (`--local-wall`), through one unit — `ups-notice.service` — whose body is the file `ups-trigger` writes (`/run/ups-watchdog/notice`; line 1 is the headline, the rest is the body):

| When | Headline | What it promises |
| --- | --- | --- |
| the first `ONBATT` | `POWER OUTAGE DETECTED` | the countdown ("servers power off in 300s unless mains return"), and that **nothing has been switched off yet** |
| `ONLINE` | `MAINS RESTORED` | the timer was cancelled, and the one case it cannot undo (a shutdown already under way) |
| `COMMBAD`/`TIMEDOUT` | `UPS UNREACHABLE` | the countdown was **cancelled** because the UPS cannot be read, and that this box may be on battery with no clock on it |
| the start of `ups-fleet-shutdown.service` | `FLEET SHUTDOWN BEGINNING` | what is about to happen, that it is this router doing it, and the window in which it can still be stopped |

Three decisions in that table are worth keeping when you edit it:

* **The outage notice names the number.** "On battery" is a status; "servers power off in 300 s unless mains return" is something a person can act on. `AGENTS.md`'s "a UI that refuses an edit must say so" applies to a terminal bell too, and `plan.rs` has a test that fails if the countdown stops being in the message.
* **The shutdown notice is sent *before* the first hop, and then the program waits** (`--notice-delay-seconds`, 30; `--late-notice-delay-seconds`, 5 once `LOWBATT`/`upsmon` have decided). That wait is the only intervention window in the sequence, so the message says what to type: `systemctl stop ups-fleet-shutdown` on `gw`. A wall that arrives after the poweroff command has been sent is a confession, not a warning.
* **"Cannot see the UPS" cancels the countdown rather than starting one.** Driven from `upssched` (`AT COMMBAD * CANCEL-TIMER`), not from Rust, so the cancellation and the countdown are configured two lines apart. A countdown to powering off a network, run off a UPS nobody is reading, is a worse failure than the hard-off it was preventing.

Delivery details that are decisions rather than incidental:

* **The text travels on the child's stdin, never inside the remote command line.** `wall` reads a stream; interpolating a message into a string a remote shell parses is a quoting bug that only appears during an outage. `--wall-command` is fixed text from the unit (`sudo -n wall -n`, because `wall` writes terminals it does not own and `common/base.nix` gives `leigh-admin` passwordless sudo).
* **Every recipient is tried; a missed one is not fatal.** A notice is not a permission slip. `broadcast` mode exits non-zero so `systemctl is-failed ups-notice` answers "was everybody told", and the journal names who was not — but `run` continues, because a box that cannot be told is still going to be told that it went down.
* **The recipients of the notice and the targets of the poweroff are one generated list** (`sharedArgs` in `machines/gw/ups.nix`), so a server cannot be powered off without being able to be warned, or warned without being in the sequence.

## 4. The sequence, end to end

```
mains lost → usbhid-ups sets OB → upsmon notifies ONBATT
  ├─ upssched: START-TIMER apc-outage 300
  └─ ups-trigger apc apc-observing
        └─ ups-notice.service   → wall every server + gw: "POWER OUTAGE DETECTED … 300s"
   …mains back within 300s…
        └─ AT ONLINE CANCEL-TIMER → ups-trigger apc apc-restored → "MAINS RESTORED", done
   …still on battery after 300s…
        └─ timer expires → ups-trigger apc apc-outage
              └─ ups-fleet-shutdown.service (RemainAfterExit)
                   1. re-check ups.status → OL? abort, exit 21, nothing powered off
                   2. broadcast "FLEET SHUTDOWN BEGINNING" (all servers + local wall)
                   3. wait 30s   ← the intervention window
                   4. ssh -i agent-hop-key leigh-admin@<each host>: sudo -n systemctl poweroff --no-block
                      services1 → services2 → aibox, 30s wall-clock each
                   5. wait 10s (their teardown, not ours)
                   6. write /run/killpower, then `systemctl poweroff` here
                        └─ shutdown → ups-killpower.service → `upsdrvctl shutdown`
```

`LOWBATT` and `upsmon`'s `SHUTDOWNCMD` enter at step 1 with a reason that says "already late": no abort on `OL`, a 5 s window instead of 30 s, and no further waiting. A human starting the unit arrives the same way, which is deliberate — a person typing `systemctl start ups-fleet-shutdown` means it.

**gw is never in the ssh list**, and the program refuses it by *address*: the hop key is authorized on every box including this one, so a hop to 10.3.1.1 from gw succeeds (`AGENTS.md` rule 27), and "the router powers itself off first, over ssh, while three boxes still need telling" is a failure that produces no error. `selfAddresses` is `common/hosts.nix`'s `router` plus every VLAN's gateway address, and `just ups-drill` prints what would be run.

The order is `services1` (postgres, the containers, the NAS's biggest NFS client), then `services2`, then `aibox`, then the router. The **NAS is deliberately not in the list** (§7), and `services1`'s mounts are automounts (`common/nas.nix`), so services1 going down first is the ordering that does not hang anything.

**Steps 2 and 4 are the two that did not survive the first outage that reached them** (§7b): every hop from `gw` — the notice's and the poweroff's — returned `Network is unreachable`, because `gw`'s route to the services block is the AAISP tunnel and the tunnel dies *with* the mains. So on 2026-11-28 nobody was walled and nobody was powered off in order: the boxes went down because the UPS dropped their outlets, and came back (three of four) because their own BIOS autostart fired when the mains did. **The graceful path above is what this design asks for and is not what happens when the network is the thing that is out** — read §7b before treating the 300 s and the wall as an intervention window that exists.

## 5. Getting the network back without anyone touching a button

**Armed 2026-10-28: `allow_killpower = yes` in the driver directives.** Until that line, this section described something that could not happen. NUT 2.8 refuses to cut the output unless the driver is given the flag, and the refusal is silent — the driver's binary contains `…driver.flag.allow_killpower does not permit this - request was currently ignored!` for exactly the socket request `upsdrvctl shutdown` makes. So the servers would have gone down cleanly, the strips would have stayed live, and nothing would have come back.

**Why dropping the load is the mechanism, not a hazard.** Every box here powers on when AC is supplied after an interruption — the operator's fact, not a guess, and not a setting to go and discover. The failure the graceful path had was that a machine which was *told* to power off never sees such an interruption: `systemctl poweroff` reaches S5 with standby power still at the PSU, and "restore on AC loss" fires on a transition, not on a state. Battery outlasting the outage is the common case, so the common case was four buttons in a cold room. Cutting the load at the end of the sequence manufactures the transition, and the firmware does the rest: every box comes back when the mains do, in the order `docs/network-upgrade-runbook.md` describes (NAS, then `services1`, then the rest — and `gw` first, because nothing else has DNS without it).

The chain, and what each part is for:

1. `ups-watchdog` writes POWERDOWNFLAG (`/run/killpower`) — the assertion that this shutdown was decided by the battery. tmpfs, so a boot cannot inherit one.
2. Two readers, both gated on that file: nixpkgs' `ups-killpower.service` during shutdown, and NUT's own `system-shutdown/nutshutdown` hook (installed by the package, active, calls `upsdrvctl shutdown` iff `upsmon -K` finds the flag) after the filesystems are down. Neither fires on a routine reboot.
3. The driver, now permitted, drops the output. On `ups.delay.shutdown` (20 s measured) it goes, and with `shutdown.return` behaviour it re-energises when input power is stable.

**What is still unmeasured is the *return*, not the *cut*.** If this firmware drops the load and then keeps it down until someone presses the front button, the building waits for one button instead of four — worse only for whatever else is on these sockets and not managed here (the NAS and `monster1`, §7.4). That is the question the one controlled discharge answers, and it is answerable nowhere else.

Two consequences worth keeping straight either way:

* A short outage never reaches step 6 at all, so the network is not "restored" by anything here — it simply never went down.
* **AC returning *during* the shutdown is the race this cannot yet handle.** NUT's answer is `POWEROFF_WAIT` in `nut.conf` (sleep, and reboot if the machine is still alive rather than leaving it in limbo with power present), but the nixpkgs module writes `nut.conf` with `MODE =` only and no hook for extra lines, so using it means overriding a module-owned file with `mkForce` — deliberately not done here. In practice the killpower command goes out while the UPS is on battery, so the load drops and returns with mains like any other case; the residual risk is a board whose autostart does not fire, and the tell is the same: a box still off five minutes after AC.

## 6. Proving it without cutting the cable

| Prove | Command | What it does **not** prove |
| --- | --- | --- |
| NUT can read the UPS | `just ups-status` (exit 0/10/20) or `sudo upsc apc@localhost` | that the battery holds charge, or that `OB` ever arrives |
| the notice reaches every server | `just ups-notice-test` | anything about the shutdown path — it runs `broadcast`, not `run` |
| the shutdown list and argv | `just ups-drill` | that ssh works from `gw` (dry-run skips the hops *and* the sleeps) |
| the policy as deployed | `just ups-events` | that NUT accepted `upssched.conf` (read `journalctl -u upsmon`) |
| the whole chain | `just ups-drill-notify` (sends a real `ONBATT` through `upssched`, then `ONLINE` to cancel it) | this is as close to a live drill as gets without unplugging: it starts the real 300 s timer and the real notice to every server, so it **must** be followed by the cancel — the recipe does both, back to back |
| is a timer armed right now | `pgrep -a upssched` | that the timer is the one you think; `upssched` self-daemonises and **exits when its queue empties**, so "no process" is the healthy idle state and a running one means something is counting down |

**`upssched`'s contract, measured (NUT 2.8.4) rather than read:** it calls `CMDSCRIPT` with **one** argument — the `EXECUTE` name, or the *timer* name on expiry — and sets `$UPSNAME` only for the `EXECUTE` path, **empty when a timer fires**. The first draft of `machines/gw/ups.nix` passed `<upsname> <event>` because the man page reads that way, so every event fell through to "unhandled", logged a warning and exited 0: upsmon, upssched and systemd all recorded a success and nothing worked. That is why the event names come from one table, why an unmatched event is now `err` and nonzero, and why the throwaway-config proof below is the recipe to re-run if a future NUT changes it:

```bash
# Nothing here touches the fleet: a private CMDSCRIPT, pipe and lock, a 5 s timer.
mkdir -p /tmp/prove && printf '%s\n' '#!/run/current-system/sw/bin/bash' \
  '{ echo "argc=$# arg1=[$1] arg2=[$2] UPSNAME=[$UPSNAME]"; } >> /tmp/prove/log' > /tmp/prove/cmd.sh
chmod 755 /tmp/prove/cmd.sh && printf '%s\n' 'CMDSCRIPT /tmp/prove/cmd.sh' 'PIPEFN /tmp/prove/pipe' \
  'LOCKFN /tmp/prove/lock' 'AT ONBATT * START-TIMER prove-timer 5' 'AT ONBATT * EXECUTE prove-immediate' > /tmp/prove/upssched.conf
sudo env NUT_CONFPATH=/tmp/prove NUT_STATEPATH=/tmp/prove UPSNAME=proveups NOTIFYTYPE=ONBATT upssched
sleep 8; cat /tmp/prove/log; sudo pkill -x upssched; rm -rf /tmp/prove
```

`NUT_CONFPATH` is not optional in any manual `upssched` call: it is how the NixOS units tell NUT where its config is, and without it `upssched` looks inside the package's own `etc/` and fails with `Can't open …/etc/upssched.conf` — which is what the first "drill" on this box actually reported, and it looked like a dead design rather than a missing environment variable.

Two things the drill cannot tell you, and both bite: ssh from `gw` to each target with the hop key (a host-key rotation means `StrictHostKeyChecking=yes` refuses the hop **on purpose** — regenerate `common/ssh-known-hosts.nix` with `just known-hosts` after reinstalling a box), and whether `wall` is readable to whoever is logged in (`wall` is root's tool; `sudo -n wall -n` is the remote verb for a reason).

## 7. Deployed 2026-10-28: what was proven, and what is still a guess

Proven by activating it and reading the box:

* **`usbhid-ups` reads this UPS, and `upsc` needs no credentials.** The driver came up as `APC HID 0.100` with the right model and serial; `ups.status` read `OL` a few seconds after `WAIT`; `upsd` is listening on `127.0.0.1:3493` and `::1` only (`ss -ltnp`), as the assertions in `machines/gw/ups.nix` insist. The re-check being *advisory* is still the design — "`upsc` failed" is not "the mains are fine".
* **Nothing is armed by a deploy.** `ups-fleet-shutdown` and `ups-notice` are `inactive`, and the drill unit proves the argv without a hop (`--dry-run` skips the hops *and* the sleeps).
* **Three bugs the tests did not catch**, all found by running the deployed thing: the drill unit exited 21 because `--dry-run` still obeyed the mains re-check (so the check a person uses to trust the sequence could never run — now `plan::proceed`, tested); a notice with no remote targets printed the *shutdown's* "the rest of the network runs on to a dead switch" sentence; and `Documentation=` wanted a URL, not a repo path, so systemd logged `Invalid URL` on every start.
* **Three more, in the shell half**, found by sending a real `ONBATT` (§6): the dispatcher read its event from `$2` because the man page reads as two arguments and `upssched` passes one, so **every event fell through to "unhandled"** while upsmon, upssched and systemd each logged success; `printf '%s\\n'` inside an indented Nix string writes a literal backslash-n, so the reason file would have read as "unknown" (a `LOWBATT` losing its "already late" handling) and the broadcast text would have ended in `\n`; and `DATADIR` is not an `upssched` directive at all, so the generated config printed `invalid directive` and `Encountered 1 config errors` on the power-cut path. The event names are now one table with an `assertions` entry comparing the generated conf against the generated dispatcher, and an unmatched event is `err` + nonzero rather than a warning + 0.
* **`upssched` self-daemonises and exits when its timer queue empties**, so `pgrep upssched` is the way to ask "is anything counting down?" and the absence of a process is healthy idle, not a missing service. There is no `upssched.service` in this repo and none is wanted: `NOTIFYCMD` starts it on demand. Its own bookkeeping (`Timer daemon started`, `Cancelling timer: …`) goes to syslog facility `daemon`, which this box does not collect — so the *journal* is not evidence that a timer was armed or cancelled, and `just ups-events` asks the process table instead.
* **The notice path works, over ssh, twice in one boot.** A real `ONBATT` produced `POWER OUTAGE DETECTED` on gw's terminals and on services1, services2 and aibox (`gw: notified`, `services1: notified`, …, unit exit 0), and the following `ONLINE` produced `MAINS RESTORED` the same way — which also proves `ups-notice.service` is not `RemainAfterExit` and so fires on every event rather than once per boot. What it does not prove is that a human was there to read one, and it has one known gap: the dispatcher uses `systemctl start`, so an event arriving *while* a notice is being delivered is a no-op (the job is already queued) and that message is lost. Events are seconds to minutes apart in practice and a notice takes under a second per recipient; `restart` would be worse, because it kills the hops already in flight.
* `systemctl mask` **does not work as an emergency brake on NixOS**: the unit file is a symlink into the store and `mask` refuses it (`already exists and is a symlink`), so the safety net for a drill is `--dry-run`/`--no-poweroff` in the drill unit, and for a live sequence it is `systemctl stop ups-fleet-shutdown` — which is what the wall message says, and why the wall message says that.
* **Three eval errors the router's own gate cannot see**, because `just check-eval` evaluates no machine config: two `types.str` options (`power.ups.schedulerRules`, `power.ups.users.<x>.passwordFile`) handed derivations, and one integer interpolated into a string. `nixos-rebuild build --flake .#gw` is the eval gate on this box, so it is not optional — see `docs/nix-dev-workflow.md`'s ordering of build/switch.

Still not verified, and none of it should be trusted until it is:

1. ~~Whether this firmware *returns* the load after dropping it.~~ **Closed 2026-11-28 by an outage, not by a drill** (§7b): `ups-killpower.service` ran in anger, the driver reported the `shutdown.reboot` request successful, and three boxes booted themselves two minutes after the mains returned — so the load comes back on its own and nobody went to the UPS's front button. What that still does not prove is the *ordering* of the recovery (aibox, one hour seventy late, did **not** autostart: item 2 below) and that the same holds when the fleet shutdown has actually confirmed its hops (§7b says it cannot).
2. **Autostart is stated, not measured.** Every box here powers on when AC is supplied after an interruption — the operator's fact, and the premise §5's mechanism rests on, so it is written down rather than re-derived. It is not a per-box measurement from this side of the BIOS menu, and the ones that matter most for an unattended recovery are the two this feature does not manage: the NAS and `monster1`, whose sockets are still unconfirmed (§7.4). **Measured for three of the four on 2026-11-28, and it fails on `aibox`** (§7b): `services1` and `services2` booted at 12:46 and `gw` at 12:48, minutes after the mains came back, having been put to bed by the UPS dropping their outlets rather than by anything here. `aibox` was still in bed at 13:56 and came up only when someone put a hand on it. So §5's premise is true of this network *except* for `aibox`, and the thing that has to be read at `aibox`'s own BIOS menu — "on AC loss, power on" — is an open item in `docs/follow-ups.md`, because the flake cannot see a BIOS and a box that will not autostart is a box that needs a walk after every long outage.
2. **Autostart is stated, not measured.** Every box here powers on when AC is supplied after an interruption — the operator's fact, and the premise §5's mechanism rests on, so it is written down rather than re-derived. It is not a per-box measurement from this side of the BIOS menu, and the ones that matter most for an unattended recovery are the two this feature does not manage: the NAS and `monster1`, whose sockets are still unconfirmed (§7.4).
3. **The runtime arithmetic is a manufacturer's number, not a measurement.** `battery.runtime: 860` at `battery.charge: 100` — about fourteen minutes — with `battery.runtime.low: 120` and `battery.charge.low: 10`, so `LOWBATT` arrives with roughly two minutes of runway. **Measured on 2026-11-28, and it is nearer six minutes than fourteen** (§7b: `on battery` at 12:13:03, driver reads going `Data stale` and communications lost at 12:19:04, with nothing re-attaching them until the box rebooted) — so the 300 s grace is not "about half the runway", it is most of it, and the pack is the thing to replace, not the number. Re-measure under discharge and probably replace the pack, before treating 860 s as real. Re-measure with `journalctl -u upsmon | grep -E "on battery|Data stale"` across an outage, not with an instant command. The 300 s grace is about half the claimed runtime, which is defensible; but `battery.mfr.date` is **2018-09-08** and `battery.date` is the nonsense `2001-09-25`, so this is an eight-year-old pack at a load we have never measured. Re-measure under discharge, and probably replace the pack, before treating 860 s as real.
4. **The NAS (`10.3.1.6`) and Proxmox (`monster1`) are not in the list and are not known to be on this UPS.** TrueNAS has its own shutdown verb, and monster1 hosts VMs this flake does not own; `docs/monster-powercut-runbook.md` is the runbook for that box being down, not a plan. Until it is settled, this feature powers off the *flake machines* and the router can still go while the NAS is serving NFS.
5. **Nobody has watched a real `ONBATT`** — closed, in part: `just ups-drill-notify` has now done it (§6), and the notice, the timer, the cancel and the dispatcher all behaved. Still open: a *real* `OB`/`LOWBATT` from the driver rather than a notification typed by hand, and a human confirming they saw the wall.
6. **The shutdown half has still never run** *successfully*. It **ran to completion on 2026-11-28** (§7b) — `outage-grace-expired`, the 30 s window, the three hops, the flag, `gw` powering itself off, `ups-killpower.service` at shutdown — and all three hops returned `Network is unreachable`, so it ran as a drill would have, against boxes it could not see. `journalctl -u ups-fleet-shutdown` for that afternoon is the record of which, and the 30 s notice window, the per-hop limit and the 10 s settle are still judgement against a runway that §7.3 now measures at about six minutes.

## 7b. 2026-11-28: the first outage that got through, and the four things it measured

At 12:13 the UPS went on battery, the 300 s grace expired at 12:18, and the sequence in §4 ran for the first time in anger. It completed. It did not do what §4 says it does. Read off `gw`, `services1`, `services2` and `aibox` the same afternoon:

```
12:12:53  gw dnsmasq: last RTR-ADVERT(vlan226) of the old boot   ← the LAN is alive 6 s earlier
12:12:57  gw nginx:   connect() failed (113: No route to host) → 10.3.1.32:8080, :8083
12:12:58.8 gw kernel: r8152 … enp0s29u1u2u1: carrier off          (the USB backup WAN)
12:12:59.1 gw kernel: e1000e 0000:02:00.0 router-lan: NIC Link is Down
12:12:59.3 gw kernel: e1000e 0000:03:00.0 router-uplink: NIC Link is Down
12:12:59.8 gw networkd: router-lan: Lost carrier
12:12:59.9 gw networkd: vlan222/vlan225/vlan226/vlan227/vlan1337: Lost carrier   ← every LAN device
12:13:03  gw upsmon:  UPS apc@localhost on battery        (ups-watchdog logged status OB DISCHRG)
12:13:04  ups-notice: `POWER OUTAGE DETECTED` → gw's terminals; and
                       services1 / services2 / aibox  ssh: Network is unreachable (exit 255)
12:18:04  ups-fleet-shutdown (reason outage-grace-expired): the shutdown notice, then 30 s
12:18:34  services1 → 255 · 12:18:35 services2 → 255 · aibox → 255
12:18:35  "3 of 3 hop(s) are unconfirmed"
12:18:45  /run/killpower written, `gw` powering off            (wtmp: shutdown 12:20 → boot 12:48)
12:19:04  gw upsmon:  Poll UPS failed - Data stale → Communications with UPS lost
12:20:15  ups-killpower.service: shutdown.reboot (10.000000) → "was successful with 'shutdown.default'"
          (router-lan does NOT come back in this boot: gw spends 7 min with no LAN and no WAN,
           `wan-manager: none (no non-tunnel egress, tunnel down)` at 12:13:34)
12:46     services1 boot · 12:46 services2 boot · 12:48 gw boot     ← mains back at about 12:45
12:48:08  gw networkd: router-uplink: Gained carrier                 ← the LAN returns *with the mains*
13:56:32  aibox boot                                              ← 70 min after the mains, by a hand
```

* **The router has no LAN during the outage, so the ssh half of the policy is not dark because of a route — it is dark because the wire is.** Every hop — the wall's and the poweroff's — was `Network is unreachable`, so nobody in the building was told and nobody was ordered down; §3's "only intervention window there is" did not exist that afternoon. **The diagnosis written here first blamed the AAISP tunnel and VLAN 225's NAT, and the journal refutes it:** at `12:12:59` the kernel put `router-lan: NIC Link is Down` and `networkd` took `vlan225`, `.226`, `.227`, `.222` and `1337` down with it, *four seconds before* `upsmon` noticed the battery at all, and `router-uplink` and the USB backup WAN lost link in the same two seconds. `Network is unreachable` for a directly-attached `/24` is a link with no carrier, not a routing table; and since the uplinks went too, nothing about the answer is tunnel-specific. What died with the mains is the thing between this box and every server — the switch, or its supply — so **the switch is not on the UPS**, and no Nix change reaches a switch that is off. The one thing that does follow for the flake is the honest one: `ups-fleet-shutdown` will report `3 of 3 hop(s) are unconfirmed` on every real outage, the servers will be power-cut rather than shut down (postgres, the NAS mounts and the inference engines included), and `ups-notice.service` reading `failed` on an outage boot is expected state, not a finding — `upsc apc` stays the proof of the read side (§7a). The open item in `docs/follow-ups.md` carries the physical question and the decision about shipping a shutdown path that cannot fire.
* **§7.1 half closed**: the driver accepted the shutdown request — that is what the `shutdown.reboot (10.000000)` above proves, and it is the thing §7.1 could not claim. What it does **not** prove is §5's outlet return: the mains came back at about 12:45 and `router-lan`'s carrier came back with it at 12:48:08, so on this afternoon the network was restored by the electricity board, not by `delyload 30`, and `delyval`/the outlet return remain unexercised. Three of four boxes booting within two minutes of the mains is BIOS power-on, not the UPS. The residual is not the firmware, it is the per-box BIOS above. the three boxes that autostart booted within about two minutes of mains returning, and nobody went to the UPS's front button. The residual is not the firmware, it is the per-box BIOS above.
* **§7.2 measured, and refuted for one box.** Three of four recovered unattended on the *same UPS in the same outage*; `aibox` did not. That is the difference between "§5's mechanism works" and "§5's mechanism works except where you know it doesn't", and it is what the user of the cold room sees: the one box that must be walked to. Nothing in the flake can read a BIOS, so `aibox`'s "on AC loss" line is an open item in `docs/follow-ups.md` with the re-verify, and until it is read, `aibox` stays in `shutdownTargets` on paper and off in practice — it was never told to go down that day, and whether it then lost power with a UPS outlet or with the mains is no longer knowable from these logs — the switch died at 12:12:59 and everything came back at the mains' return, which is exactly the ambiguity §5's outlet-return claim is in.
* **§7.3 measured.** `on battery` at 12:13:03 and the driver reads going `Data stale` at 12:19:04 is about six minutes of runway at the real load of a building, against a claimed 860 s. The grace is therefore not half the runway; it is most of it, and the difference between "the UPS is still deciding" and "the UPS is a dark room".

What that afternoon still does not prove: that a human read a wall (there was none to read, above), that the hops work on a mains-out event that leaves the tunnel up, and that `aibox` recovers unattended by anything — its 13:56 boot was a hand, and no commit deployed `aibox` that day (`git log --since 2026-11-27`).

## 7a. 2026-11-22: the read the whole chapter depends on went dark, on the router

Measured after `gw`'s switch-and-reboot of that day (kernel `6.18.56` → `6.18.63`, `just pending-reboot` before it, clean after it):

```bash
sudo systemctl is-failed upsdrv          # failed, and a retry an hour later also fails
sudo systemctl restart upsdrv; sleep 8   # the retry — not a boot race
upsc apc                                 # Error: Driver not connected
sudo lsusb                               # eight devices, none of them a UPS
sudo grep -vE '^#|^$' /etc/nut/ups.conf  # still names usb 2-1.2, serial 4B1836P34201
```

`upsdrvctl` says `No matching HID UPS found` (libusb 0.53) while the `busport` the `ups.conf` desc was written from is not on the bus at all — the RT5370 Wi-Fi adapter, the Realtek gigabit adapter and four hubs are what `gw` has plugged in. So the UPS is physically not attached to the box that owns it, and every behaviour this chapter proves — `upssched`'s countdown arming, the `ONBATT`/`ONLINE` notices, the watchdog's decision, the drill's `--dry-run` shapes — is currently unreachable from a real event. The driver being blind is also what makes `ups-notice.service` fail on that boot: it reached three recipients over ssh while `gw`'s own network was still coming up (`services2: ssh exited 255`, `aibox: Network is unreachable`), exit 30.

Two receipts-shaped consequences. **`systemctl reset-failed` erases the evidence**: a sweep on `gw` that day cleared the transient `systemd-run` gate units, and it also removed `upsdrv`/`ups-notice` from `systemctl list-units --failed`, so an empty failed-list on the router is not proof the UPS is alive — `upsc apc` is. And **the flap that made the notice fail is the same flap that makes the notice's own recipient list unmeasured**: `just ups-drill-notify` still has to be read as "two hops in one boot", not "five".

Nothing here was changed **by hand**, and the policy is the same: `machines/gw/ups.nix` still asks for what it asked for — only its header comments moved, to carry the 2026-11-25 measurement. That measurement closes the physical question and opens a deploy-time fact: the UPS **is** on `gw`'s bus again (`sudo lsusb | grep -i 051d` answers, `upsc -l` prints `apc`) after the 2026-11-22 measurement that found it absent, and the endpoint is `hidraw2`, not the header's `hidraw4`, **because the hidraw number is the bus's order and so names what else shares the hub** (the Realtek gigabit adapter, the RT5370) rather than the UPS. The new fact is the one a `gw` deploy must expect: `upsdrv.service` can fail **during** an activation while `crates/wan-manager` and `uhubd` (docs/wan-manager-2026-11-09.md) hold that USB link — measured at 16:46:33, with the kernel printing the UPS arriving at 16:48:29 — which ends the activation at status 4, exits the recipe non-zero, leaves the GOLDEN RULE's confirm unrun, leaves `system-good` on the previous generation, and leaves `auto-rollback.timer` **active on the network's router**. Read the failing unit's *name*, then confirm; `upsc apc`, not an empty `--failed` list, is the proof the read side is alive. `docs/follow-ups.md` owns the receipts and the re-verify.

## 8. The Servers tab: what a dashboard can answer, and the buttons it must not have

**Decided 2026-11-28, on the day the first outage got through, from the receipts above.** A reader asked network-info — the router's own dashboard, `network-info.int.leighhack.org`, `crates/network-status` on `gw` — for a tab that says which servers are up and offers the buttons that start them. It can carry the first half honestly; the second half is not the dashboard's to have, and both halves are written here before any code is, because the table below is what makes the honesty checkable.

The router is the one box that sees every other box, and it sees them through four channels. Each proves one thing and cannot prove the thing next to it:

| It sees | It proves | It does **not** prove |
| --- | --- | --- |
| a DHCP **lease** row — `/var/lib/dnsmasq/dnsmasq.leases`, the file `machines/gw/lease-reader.nix` already grants this service | that the client last *asked* the router for that address: the handout time (`expiry - leaseTtl`) is that box's **last boot**, and a row whose expiry has passed, or whose age has passed the renewal half, is a client that **stopped asking** — which is what a powered-off box looks like from here, and is what `aibox` looked like for 43 minutes | that the box answered anything. A lease is a request, not a reply, and it stays in the file for a day after the client is gone (§6's frozen-lease lesson applies to the same file) |
| conntrack tuples with that address (`flows.rs`, already local, `--local`) | that traffic crossed between this box and that one in the window: powered, with a working NIC and a VLAN, and *who* it talked to | what state it is in, or that it was dark between two pings |
| that box's **status dashboard**, dialed over LAN (`crates/status-dashboard`, `GET /api/status` on `:8088`, vhosted at `<box>-status.int.leighhack.org` already) | that the box answers at all, and in what state its units are — including what an *upstream* watchdog found there, which nothing on the router can see | anything, when nothing answers. An unanswered dial and a dial nobody made are the same blank cell unless the row keeps the URL it tried and says it was tried |
| the **UPS**, here | why the outage was decided: `powerdown 60` of that load, the `upssched` countdown in the process table, `/run/killpower` as a flag a boot cannot inherit | anything about a *different* box. The UPS's power drop is a fact about this box's own load (§5) |

So the verdicts are five, and none of them is `alive`/`dead`: `answered` (the dial replied — the only verdict that says "and it is running that app"), `seen` (traffic in the window), `unreachable` (**this router has no route** to that address because its own WAN is out), `dark` (abandoned lease + no traffic + no dial answered), `quiet` (a lease it has not renewed, no traffic, no dial offered), and the honest fallback — a box that answers on a host binding rather than a lease, with no traffic and no dial, is **not distinguishable from switched off**, and the row must say that rather than guess.

**Two rules came out of the table rather than out of taste.** First, `unreachable` is read **before** `dark`: §7b measured an outage that left every lease still in the table, kept each box's lease live to the end of its lease, and made every hop out of the router fail with `Network is unreachable`. A Tuesday night read as dark boxes is a list of dead servers, none of which is dead. Second, **the buttons are not this tab's to have**: `upsapc`'s own manual calls `load` and `poweroff` dangerous instant commands (`VITAL`), `machines/gw/ups.nix` holds `upFlag = 99` so `upsc apc` cannot print it, §5 is the fact that the UPS carries this box's own load so a load-drop takes the router down, §7b measured `shutdown.reboot (10.000000)` doing exactly that to the router, and §7b's `Network is unreachable` is the router saying it has no way into a box that is off. The wire-side answer is that box's BIOS (`§7b`'s UPS-vs-autostart line) and the state-side answer is the `POST /api/restart/<unit>` that box's own dashboard already has, which the row links to rather than re-invents.

**Built and deployed 2026-11-29** (`just switch` on `gw`): `servers.rs` in `crates/network-status` reads the lease/conntrack/dial/UPS channels, serves `/api/servers`, and the SPA has a Servers tab beside DHCP leases; `machines/gw/network-status.nix` carries the target list (services1, services2, services3, aibox, nas — the UPS shutdown targets plus the other servers this box sees) and the four flags that turn the channels on. The verdicts and the `unreachable` before `dark` ordering are the ones above; it is built in the tree, undeployed.

**Measured from the router on 2026-11-29, and it narrows the table above.** `GET http://<ip>:8088/api/status` answered on two of the five targets: `services2` and `aibox` return 200, `services1` and `services3` give connection refused, and `nas` refuses because it runs no dashboard at all. The reason is `common/status-dashboard.nix`: `bind` defaults to `127.0.0.1` and is opened to `0.0.0.0` only where something else needs to reach it, so on three of these five rows the dial channel is closed by configuration rather than by an outage. Two consequences, both kept deliberately. `answered` is therefore reachable today for two rows, and the other three are carried by the lease and the window — which is the uncertain half of the table, and the reason this tab exists at all. And a refused dial must never be read as a dead box: the row prints the error verbatim (`connect: Connection refused`) so the refusal is visibly the router's own measurement, `judge()` lets a refusal contribute nothing to the verdict, and the panel says the caveat in words. Opening the remaining two (`bind = "0.0.0.0"` on services1 and services3, which publishes each box's unit table to the LAN and is the operator's call, not the dashboard's) would make the first column of the table mean what it says on four rows; the NAS cannot be made to answer at all.

**Read live off the deployed endpoint the same evening, and it says the same thing with numbers.** `/api/servers` answers `answered` for services2 and aibox, `seen` for services1, services3 and the NAS, and nobody is `unreachable`; the UPS block reads `OL` at 100 %. Note what every row has in common — a contact age of **2 s** — because on this box that is not a measurement of the servers, it is a fact about the router: all five reach the internet through it, so almost any live box is `seen` and the window channel is a low bar here. What discriminates on a gateway is the dial and the lease, which is the argument for opening `:8088` on the two boxes that refuse, and the reason `quiet` and `dark` will mostly describe boxes that are not routing through this router at all.

**Changed on 2026-12-01, and it is the half of the paragraph above the operator was meant to own.** `machines/services1/services/status.nix` now sets `bind = "0.0.0.0"`, and `machines/services3/status.nix` gives that box a dashboard at all (until that change it ran **no** dashboard, so its row could not be told apart from a box whose dashboard was closed — the two facts §8 names as different are different files' business, not the page's). Measured from the router after both deploys: `GET :8088/api/status` answers 200 on **four of five** targets and the NAS alone still refuses, because TrueNAS runs neither a dashboard nor an exporter — that row is the one that can never be made to answer, and says so. What opening cost, measured rather than argued: on services1 the page and its unit table were already network-visible by name (`services1-status.int.leighhack.org`, an origin vhost proxying `127.0.0.1:8088`, which the door serves byte-for-byte), so the bind costs the same content by address; on services3 the unit table becomes LAN-readable with **no name anywhere**, deliberately: there is no `services3-status.int` vhost, because a `*.int` name is two rows — `common/int-dns.nix` and `common/front-door.nix` (AGENTS.md rules 14 and 24, whose guards are `machines/gw/int-dns.nix` and `machines/services3/int-dns.nix`) — and naming a box's dashboard is a decision about the door, not about the box. Until that pair says otherwise the dashboard is reached by address, which is exactly how `servers.rs` reaches it.

**The health half of a row (2026-12-01): decided, source-first, half-landed.** What the user asked for was a way to read "this box answers but is thrashing" beside the verdict, and the decision is that the two numbers come from **each box's own `node_exporter` on 9100** — LAN-bound on all four flake machines by `common/exporters.nix`, and the same socket `machines/services1/services/observability.nix` already scrapes per box, so the page and the alert board cannot read different numbers. Prometheus's own *answers* are not the source: they name a scrape interval (30 s plus scrape latency) where a row needs this box's meter at this second, and Prometheus lives on one box's loopback, unreachable from an address dial. Measured from the router that day: services1 answers 246 KB of metrics (`node_load1 2.83`, `node_load5 2.96`, four `mode="idle"` cpu lines, 7.7 GB available of 16.6 GB), services2 196 KB, services3 174 KB, aibox 258 KB, and `10.3.1.6` answers nothing on 9100 — so the memory fact is `node_memory_MemAvailable_bytes` and not `MemFree`, which is the free *pool* and calls a box under load out of memory that is not out of memory, and the CPU count is counted off the cpu-counter lines because this exporter version prints no `node_cpu_count`. The rule is one table for both consumers: `common/health-thresholds.nix` (`loadFactor = 2`, `memAvailMinPct = 10`), which `observability.nix` now builds the `HighLoad`/`LowMemory` exprs from — read back on services1 as `node_load5 > (count by (instance) (node_cpu_seconds_total{mode="idle"}) * 2)` and `(node_memory_MemAvailable_bytes / node_memory_MemTotal_bytes) * 100 < 10` — so a row the page colours amber is a row the alert board already called amber. **What is not in the tree is the crate half** (the module that reads `/metrics`, the four flags, the SPA's column), and `docs/follow-ups.md`'s Servers-tab item owns that plan, the reason it was not written from the router, and the exact insertion points.

Three things the channels needed, measured on the router rather than assumed, because each is a channel that would otherwise fail unreadably on a box nobody is looking at. The unit's `PATH` carries `iproute2`, `nut` and `procps` (`machines/gw/network-status.nix`, `path = [...]` is what generates the unit's `Environment=PATH`) for `ip route get`, `upsc` and `pgrep`; a missing binary degrades a channel to "unreadable" inside a 200 rather than failing the unit, so it is a silent failure by design. The service account reads the UPS anonymously over loopback — `sudo -u network-status upsc apc` answers `ups.status: OL`, rc 0 — because `upsd` binds `127.0.0.1:3493` only and the nixpkgs module writes no `ACCEPT` line, which the closed 2026-10-28 item in `docs/follow-ups.md` already recorded for `ups-alert`'s helper. And `upsc apc` prints `battery.charge: 100` immediately above `battery.charge.low: 10` and `battery.charge.warning: 50`, so the block reads **exact** keys: a prefix match lands on 50 and tells an operator with a full battery that it is half empty, which is the one number on this tab that changes what somebody decides during an outage (`an_upsc_dump_is_read_by_exact_key`). The verdict itself is the order above, read by `judge()` so that the ordering is a testable thing and not the shape of a loop: `unreachable`, then a dial reply, then the window, then an abandoned lease as `dark`, then a live lease as `quiet`, then `unknown`. "Abandoned" is a lease that has lapsed or whose age has passed half its TTL — the renewal half — because §7b measured leases kept alive to the end of their lease, and "the box stopped asking" is the one lease fact a live entry cannot give. The window in `seen` is the tracker's own retention, `--conn-stale` = 15 s here, so `seen` means *in the last fifteen seconds* and a live box sitting idle is `quiet`: that is the point of the verdict, not a defect in it.

## 9. Read also

* `machines/gw/ups.nix` — the deployed policy, and the comments on each choice.
* `crates/ups-watchdog/README.md` — the CLI's trap list and exit codes.
* `docs/nix-dev-workflow.md` — building on the router: you don't; `just switch` here evaluates on `gw` and compiles on aibox.
* `docs/router-and-dns.md`, `machines/gw/README.md` — what the router must be seen to do, which is what an outage takes away.
* `docs/monster-powercut-runbook.md` — the other power-cut runbook, for the box that is not flake-managed.
* `common/nas.nix` — why services1 survives the NAS going away slowly, and not at all.
