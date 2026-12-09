# services2's NIC wedges on roughly half of boots, and the fix is one queue

Written 2026-12-07 on `services2` (10.3.1.21, AMD Ryzen 7 5700G, onboard Intel I211, `igb`). The symptom the box owner reported was "keeps becoming unreachable even though it is still running". That description was exact: nothing was down, and nothing was wrong with the configuration.

## What was actually happening

`igb` fails to bring up **TX queue 1** on roughly half of boots. Nothing is ever transmitted on that ring, `netif_xmit_stopped()` stays true, and five seconds later the stack's generic watchdog fires:

```text
[ 26.721] igb 0000:09:00.0 lan: igb: lan NIC Link is Up 1000 Mbps Full Duplex, Flow Control: RX
[ 31.912] lan: Lost carrier                                   ← NETDEV WATCHDOG: transmit queue 1 timed out 5001 ms
[ 35.509] igb 0000:09:00.0 lan: igb: lan NIC Link is Up 1000 Mbps ← the driver's "Reset adapter" re-init
[ 38.846] vlan225: DHCPv4 address 10.3.1.21/24, gateway 10.3.1.1 acquired
[ 41.093] lan: Lost carrier                                   ← watchdog again
[ 41.096] vlan225: DHCP lease lost                             ← the address AND the default route go with it
```

Link returns about 4 s after each reset, the address about 3 s after that, the next packet on queue 1 hangs again, and the cycle repeats every ~9.5 s until someone reboots. So the box offers ~5.6 s of network per 9.5 s cycle, and for most of that it does not have an IP address at all — which is why it reads as "unreachable" rather than "flapping".

**Scale, measured:** 14 874 `NETDEV WATCHDOG` events in the journal across five boots (265 / 793 / 2 923 / 3 927 / 6 929), one every ~9 s, and **14 837 of the 14 874 name `transmit queue 1`**. The remaining 37 are the same line on the boot where the ring was renumbered. Queue 0 has never wedged once.

The "about 30 seconds after boot" impression is just boot latency: on every bad boot the first hang lands **~5 s after `NIC Link is Up`**, i.e. on the first transmit of queue 1.

## What it is not, and the command that proves it

| Ruled out | Receipt |
| --- | --- |
| A config regression, and therefore any revert | The **same generation** produced wedged and healthy boots: `6zyxba…` = boot `-9` wedged, `-8` clean, `-7` wedged, `-6` clean; `85qxm…` = `-5`/`-4`/`-3`/`-2`; `acnylw…` = `-1` wedged, `0` clean. `journalctl -b <n> \| grep -o '/nix/store/[a-z0-9]*-nixos-system-services2'` per boot |
| PCIe ASPM (the usual i210/i211 answer) | `LnkCtl: ASPM Disabled` on the NIC **and** its root port `0000:03:07.0`, every `L1_*_substate` `-`, `power_state: D0`, `power/control: on` |
| IOMMU / AMD-Vi DMA translation | `/sys/class/iommu/` is **empty** (0 groups) and the journal's only iommu line is the per-boot `DMA domain TLB invalidation policy: lazy mode`; zero `AMD-Vi:` and zero `IO_PAGE_FAULT` in the whole journal. No IOMMU is active, so `iommu=pt` would be a no-op |
| A specific CPU or a CPU stall | All 16 CPUs appear as the reporting CPU (`NETDEV WATCHDOG: CPU: 0` … `15`), always for queue 1 |
| `common/wake-on-lan.nix` | It ran at `09:59:01` on a wedged boot and `17:24:53` on a clean one, both before link-up. No correlation |
| Thermal, memory, a failed unit | `k10temp`/nvme nominal, 14 GiB available, `systemctl --failed` empty on every boot in the record |
| The driver's *own* hang detector | `Detected Tx Unit Hang` has **never** fired (0 occurrences). That detector reports a ring that partially progressed (`TDH ≠ TDT` expected); here the indicator never moves at all, so only the generic watchdog ever speaks |
| An upstream `igb` fix we are missing | `ChangeLog-6.18.60` and `-6.18.65` from `cdn.kernel.org` (66 255 cumulative lines) contain **no `igb` commit**. Nothing in the 6.18.x range we run carries a fix for this |

That last row is the reason the kernel was not bumped. A kernel change here is a `flake.lock` bump, which moves the NVIDIA driver, which is a full `docs/network-upgrade-runbook.md` exercise across the fleet including `services2`'s own Strata/CUDA stack — and the changelog says it would buy nothing. If a fix does appear, it will be visible as an `igb:` subject line in a later `ChangeLog-6.18.x` and the single-queue pin can then be retired.

## What ships (and why this and not something else)

`machines/services2/nic.nix`, imported from `machines/services2/default.nix`:

1. **`lan-single-queue.service`** — one shot, ordered `before = network-pre.target` (which `systemd-networkd.service` is ordered after, verified with `systemctl show systemd-networkd.service -p After` — and see the amendment below: an `After=` edge is not an *activator*, and for two days that made this unit inert). It runs `ethtool -L lan combined 1` while the device is still down, because changing ring geometry needs the interface down — and doing it *there* means the pin is in effect before networkd starts DHCP, so the deployment costs **no flap on the wire**. It also does a best-effort `ethtool --set-eee lan eee off`.
2. **`lan-single-queue-check.service`** — after networkd, asks the device for its current `Combined:` count and **fails** unless it is 1. A queue count is not visible in any rendered config (it is a driver register), so a guard that reads configuration would be checking nothing; this one reads the register and lands in `systemctl --failed`. `common/wake-on-lan.nix`'s header records the alternative — a unit that was installed and "enabled" on a box where the command never ran.
3. `machines/services2/networking.nix`: `KeepConfiguration = "dynamic"` on `vlan225`, so a future carrier flap keeps the lease instead of throwing the address and default route away and spending 3 s getting them back.

**Why a single queue is the right fix rather than a papering-over.** The defect is in the *second* TX queue's bring-up and queue 0 has never failed, so removing the second queue removes the code path instead of racing it. This is a 1 GbE uplink — one queue carries line rate comfortably — and `ethtool -l` shows igb exposes `RX: n/a / TX: n/a / Combined: 2`, so `combined` is the only form of the knob the driver accepts. `systemd.network.links.<n>.linkConfig` does have `TransmitQueues=`/`ReceiveQueues=` (systemd 248+, exposed by the pinned nixpkgs), but those are the *separate* rx/tx counts, not the form this driver offers — hence the unit rather than the declarative setting. If a future driver grows separate counts, `lan-single-queue-check` is what will tell you the `.link` form started working.

**What this does not guarantee.** It assumes the fault is confined to queue 1, which is what five boots of evidence say. If a wedge ever comes back on queue 0, the receipt will be `NETDEV WATCHDOG … transmit queue 0` in the journal and `lan-single-queue-check` sitting green — the pin worked and the fault moved. At that point the next levers, in order of evidence, are `ethtool -K lan tso off gso off gro off` (practitioners report it delays rather than fixes), a reduced TX ring (`ethtool -G lan tx 64`), and the NIC's `iNVM`: `ethtool -i lan` reports `firmware-version:  0. 4-1` and the driver logs `PBA No: FFFFFF-0FF`, which are the fields an I211 reads out of a **blank or mis-programmed** internal NVM. That last one is not fixable from this repo and would mean the onboard port is the problem.

## Deploying it (it wants a reboot, and cannot make things worse)

The pin needs the interface down when it is applied, and `igb` refuses channel changes on a running interface, so the first application happens at the next boot:

```bash
just switch && sudo nixos-confirm     # same shell, rule 4
readlink -f /run/current-system /nix/var/nix/profiles/system-good
sudo reboot
```

Then, after it comes back:

```bash
systemctl status lan-single-queue lan-single-queue-check --no-pager
ethtool -l lan            # Combined: 1 in BOTH the max and current blocks
ethtool --show-eee lan    # EEE status: disabled, if the driver took it
journalctl -b -k | grep -c 'NETDEV WATCHDOG'    # must be 0
```

`lan-single-queue-check` failing at boot is the signal that the pin did not take, and its own message names this file. Because the unit runs before networkd, a failed pin leaves the link configured exactly as it is today — the change has no failure mode that is worse than the status quo.

## Getting the fix onto a box that is *already* wedged (2026-12-09, measured)

The recipe above assumes a reachable box. On one that is mid-wedge, `just deploy` cannot land, and every obvious detached fallback fails for a *different* reason each time. All four failures below were hit in one session on this box; none of them left a half-activated generation, because none reached the switch.

**`just deploy services2` cannot fetch.** The recipe's primary path is `git fetch origin` on the target, falling back to a peer box if that fails. The wedge throws the **default route** away with the lease ("`vlan225: DHCP lease lost` ← the address AND the default route go with it"), so `origin` is unreachable, and the fallback then dials the router and gets `No route to host`. Four attempts: two died on the peer fetch, two never connected. Inbound ssh still works in the box's few-second up windows, which is what makes this so misleading — the box answers, so it looks reachable, but it has no route out.

**A `systemd-run --uid=<user>` unit cannot re-escalate.** `sudo` refuses: `/run/current-system/sw/bin/sudo must be owned by uid 0 and have the setuid bit set`. So the exact `just deploy` shape — owner's checkout plus `sudo nixos-rebuild switch && sudo nixos-confirm` — is not available to a detached unit, and the rule-4 `&&` discipline (a switch and its confirm in one shell) cannot be reproduced that way.

**A root unit cannot read the owner's checkout.** `nixos-rebuild --flake <path>` resolves the tree to `git+file:///home/leigh-admin/Projects/infrastructure-nix-flake` and libgit2 refuses it: `repository path '…' is not owned by current user (libgit2 error code = 7)`. This nix's libgit2 honours **neither** `GIT_CONFIG_KEY_0=safe.directory` **nor** a `safe.directory` entry in root's `~/.gitconfig` — the git CLI does, libgit2 here does not. So `safe.directory` is not the lever; a root-owned tree is.

**Three transient-unit traps**, each its own failure: a unit's default `PATH` is systemd's, which on NixOS has no coreutils, so `seq` and `sleep` are `command not found` and the retry loop dies — `export PATH=/run/current-system/sw/bin:…` has to be the first line. `#!/usr/bin/env bash` fails with `env: 'bash': No such file or directory` for the same reason — invoke `/run/current-system/sw/bin/bash` explicitly. And this systemd's `systemd-run` has no `--set-environment`; use `--property=Environment=A=1,B=2`.

**What worked**, and the shape to reuse for any box that answers ssh but has no route: a **root** transient unit (`sudo systemd-run --unit=… --collect /run/current-system/sw/bin/bash /var/tmp/<script>`) that (1) retries `sudo -u leigh-admin -H git fetch origin` plus `merge --ff-only origin/main` in a bounded loop, so one fetch can span many up-windows while every `.git` write keeps the owner's ownership, (2) asserts `git rev-parse HEAD` equals the SHA it was told to deploy — twice, once on the owner's checkout and once on the clone, because switching to a stale tree is rule 20's failure, (3) `git clone --shared` **as root** into a root-owned path — the git CLI *does* honour root's `safe.directory`, which is the one place that entry is load-bearing, and it is therefore left in this box's root config — and (4) `nixos-rebuild switch --flake /var/tmp/<clone>#services2 && nixos-confirm` in that one shell, logging to the journal and polled from outside. Poll the unit's `--reverse` journal rather than `--since <ts>`: the filter returned nothing on a box whose entries were plainly there.

**Before blaming the reboot for the engine.** `strata.service` on this box reads `UnitFileState=linked` with `WantedBy=` and `Refs=` both empty, so **nothing wants it and no boot starts it** — `journalctl -b -1 | grep 'Started .*Strata'` is empty for the pre-reboot boot too, and `llm-hub` was already logging `services2 → HTTP 502` well before the switch. A reboot therefore does not take the engine down; it only makes visible that nothing was running it. Check the previous boot's journal and the last pre-reboot `llm-hub` line before treating a 502 as this deploy's doing — and do not start a CUDA engine as a side effect of a NIC repair.

**Recovering a wedged box without a reboot** (kept for the next time one is found already wedged, and the shape a future automatic repair would take): the driver's reset loop cannot clear the state, but a queue re-init can:

```bash
sudo ip link set lan down
sudo ethtool -L lan combined 1     # a full queue re-init; accepted because the device is down
sudo ip link set lan up
```

That was not automated. An unsupervised timer that bounces the only uplink is a decision about this box's availability that belongs to whoever owns it, not to a unit file — and if the pin holds, the trigger never fires.

## Amended 2026-12-09: it shipped inert — an `After=` edge is not an activator

The box was switched, confirmed, rebooted into the generation carrying this module, and **wedged anyway**: `ethtool -l lan` reported the stock `Combined: 2`, the journal logged **103 `NETDEV WATCHDOG … transmit queue 1`** events that boot, and the `DHCPDISCOVER` loop the whole file is about was still running at ~12 cycles/hour. Nothing was red. The module was correct about *ordering* and wrong about *activation*, and the guard was designed to be silent in exactly that case.

**The mechanism.** `wantedBy = [ "network-pre.target" ]` means "start me when that target is reached". `network-pre.target` is a **passive** target: it has no `[Install]` section, so it is only ever reached if some unit pulls it into the transaction with `Wants=`. Nothing did. Measured on the live box:

```text
systemctl show network-pre.target  →  ActiveState=inactive  SubState=dead  Refs=
systemd-networkd.service -p Wants  →  (no network-pre.target; it is in After= only)
lan-single-queue.service -p WantedBy → network-pre.target
```

An unreached target wants nothing, so the unit was never started. This is the same trap `nic.nix`'s own header names for the *device* unit — "ordering alone does not pull the device into the transaction, hence `Requires=`" — reproduced one layer up, against the target.

**How to tell "never ran" from "ran and exited".** A `Type=oneshot` with `RemainAfterExit=true` that executed reports `active (exited)`. One that never executed reports `ActiveState=inactive SubState=dead Result=success` with **`ExecMainStartTimestamp=` empty** — the empty timestamp is the receipt, and `Result=success` is not evidence of anything: it is the default for a unit that had no process to fail.

**Why nothing paged.** `lan-single-queue-check` is gated by `ConditionPathExists=/run/lan-single-queue/attempted`, and that stamp is written by the pin unit's `ExecStartPre` — which never ran. So the guard was **skipped, not failed**, which was the right verdict for "the pin has not been attempted in this boot" (the 2026-12-07 incident below forced that choice: a guard that asserts a post-boot fact must not fail during a `switch`). The blind spot is that "never attempted" has a second cause nobody considered: *the activator is broken*. `systemctl --failed` was empty, `systemctl is-system-running` was fine, and the box kept wedging.

**What shipped to fix it** (`machines/services2/nic.nix`): `systemd.services.systemd-networkd.wants = [ "network-pre.target" ];`. networkd already carries `After=network-pre.target`, so adding the missing `Wants=` makes networkd's own transaction pull the target in — and the target's `WantedBy` reverse-dependency then pulls this unit, which is `Before=` the target, so it still runs with `lan` down and networkd still starts after it. No extra flap, same ordering guarantee, one line.

**Re-verify with** (all on the box): `systemctl show network-pre.target -p ActiveState` → `active`; `systemctl show lan-single-queue.service -p ExecMainStartTimestamp` → **not empty**; `ethtool -l lan` → `Combined: 1`; `systemctl --failed` → empty *and* `lan-single-queue-check` actually ran (a green `--failed` is not proof, since a skipped guard also leaves it empty); `journalctl -b -k | grep -c 'NETDEV WATCHDOG'` → **0**, because removing queue 1 leaves no queue to wedge.

**The general lesson, for any unit ordered before a target it does not own:** `wantedBy = [ "some-passive.target" ]` is inert unless a unit in the boot transaction `Wants=` that target. Prove it with `systemctl show <target> -p ActiveState -p Refs` on a booted box — `Refs=` empty is the signature of a target nothing reaches, and `WantedBy` pointing at one is a unit file that installs, enables, renders, and never executes.
