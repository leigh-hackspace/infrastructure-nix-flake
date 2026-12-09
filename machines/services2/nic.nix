# MODULE — NixOS module: keep services2's Intel I211 on **one** combined queue, and keep
# its address across the carrier flap a NIC self-reset causes.
#
# Read `docs/services2-nic-tx-hang-2026-12-07.md` before touching this file. It holds the
# measurements this module is built from, what is ruled out and how, and the one thing a
# future reader is most likely to get wrong (that this is a *per-boot* fault and not a
# configuration one — the same generation produced both healthy and wedged boots).
#
# **The fault, in one paragraph.** On roughly half of boots the box comes up with TX
# queue 1 dead: `igb` never brings that ring up, nothing is ever transmitted on it,
# `netif_xmit_stopped()` stays true, the generic 5 s watchdog fires
# (`NETDEV WATCHDOG: … transmit queue 1 timed out`), and the driver's only recovery is
# `Reset adapter` — which drops carrier, and on a box whose addressing lives entirely on a
# VLAN child *also* drops the DHCP lease. Link returns ~4 s later, the address ~3 s after
# that, the next packet on queue 1 hangs again, and the cycle repeats every ~9.5 s until
# someone reboots. Measured 14 874 times across five boots, and **14 837 of them on queue
# 1**: queue 0 never wedged once. That asymmetry is the whole reason the fix is "stop
# using the second queue" rather than "change how the first one is set up".
#
# **Why this is a unit and not an option.** `ethtool -l lan` on this NIC reports
# `RX: n/a`, `TX: n/a`, `Combined: 2` — igb exposes only a *combined* channel count, so
# `combined` is the only form of the knob this driver accepts. The declarative lever that
# looks like it should do the job is `systemd.network.links.<n>.linkConfig`'s
# `TransmitQueues=`/`ReceiveQueues=` (systemd 248+, and the pinned nixpkgs does expose
# both), but those are the *separate* rx/tx counts, which is not what this driver offers;
# there is no `igb` module parameter for queue count either. So the mechanism is a
# one-shot unit that calls `ethtool -L … combined 1` — the same shape, and for the same
# reason, as `common/wake-on-lan.nix`: a driver setting nothing in NixOS owns.
#
# **Why a unit ordered *before* `networkd`, and not after.** `ethtool -L` changes the
# device's ring geometry, so the interface has to be down when it runs. `systemd-networkd`
# is ordered after `network-pre.target` on this system (`systemctl show
# systemd-networkd.service -p After` lists it), and `network-pre.target` exists for exactly
# this: units that must run before anything configures a link. Running there means the
# queue count is already 1 by the time networkd starts DHCP, so a deployment costs **no
# flap on the wire** — the alternative (a multi-user unit bouncing `lan`) would take the
# address away from the box to fix a problem whose symptom is taking the address away.
#
# `Requires=` on the device unit rather than a bare `After=`: ordering alone does not pull
# the device into the transaction, and this unit running before the NIC exists would mean
# `ethtool` failing at boot on the one box nobody is watching. The `Requires` pulls it in
# and waits; if the device never appears the unit fails, and `networkd` still comes up
# (it only *Wants* `network-pre.target`), which is the failure mode we want — a loud boot,
# not a stalled one.
#
# **`network-pre.target` is a *passive* target, so something has to pull it in — and this is
# the half that was wrong for two days.** `WantedBy = [ "network-pre.target" ]` says "start
# me when that target is reached"; it does nothing at all if the target is never reached, and
# a passive target is only reached if some unit `Wants=` it. On this box none did — measured
# 2026-12-09 on the live box: `systemctl show network-pre.target` reports `ActiveState=inactive
# SubState=dead Refs=` (empty), and `Wants=` for `network-pre.target` is in **no** unit's
# properties, `systemd-networkd.service` among them: it has the target in `After=` only, which
# is an ordering edge and pulls nothing. So the target sat unreached, nothing wanted this unit,
# and `ethtool -L … combined 1` never ran on a box booted into the generation that ships it:
# `lan-single-queue.service` read `ActiveState=inactive SubState=dead Result=success`
# with `ExecMainStartTimestamp=` **empty** — the signature of a unit that was never executed,
# not of one that ran and exited — while `ethtool -l lan` reported the stock `Combined: 2` and
# the journal logged 103 `transmit queue 1` watchdog events. The guard was *skipped*, not
# failed, exactly as designed, because its `ConditionPathExists` stamp is written by
# `ExecStartPre`, which never ran; so `systemctl --failed` was empty and nothing was red.
# This is the same trap this file's own header names for the device unit — ordering is not
# activation — one layer up: the target needed a `Wants=` just as the device did. The fix is
# the `systemd.services.systemd-networkd.wants` line below: `networkd` already orders
# `After=network-pre.target`, so making it *want* the target pulls the target (and so this
# unit, which is `Before=` it) into networkd's own transaction, before the link is configured
# and with no extra flap on the wire.
#
# **Re-verify with:** on the box, `systemctl show network-pre.target -p ActiveState` (`active`,
# not `inactive`), `systemctl show lan-single-queue.service -p ExecMainStartTimestamp` (**not
# empty**), `ethtool -l lan | awk '/Current/{f=1} f&&/Combined/{print}'` (`Combined: 1`),
# `systemctl is-system-running` / `systemctl --failed` (the guard green, nothing red) and
# `journalctl -b | grep -c 'transmit queue'` (**0** — the pin removes queue 1 entirely, so
# there is no queue left to wedge).
{
  config,
  lib,
  pkgs,
  ...
}: let
  MAC = "70:85:c2:53:f1:d4";

  # The interface name is a *consequence* of the `.link` rule in ./networking.nix, so it is
  # read back out of that rule instead of typed a second time. A unit naming a name nothing
  # renames to would match nothing and still report success — `common/wake-on-lan.nix`'s
  # header is that failure measured from the other direction.
  iface =
    (builtins.head (builtins.filter
      (l: (l.matchConfig.MACAddress or null) == MAC)
      (builtins.attrValues config.systemd.network.links)))
    .linkConfig.Name;

  ethtool = "${pkgs.ethtool}/bin/ethtool";

  # The guard is the half that matters after the first deploy. `common/wake-on-lan.nix`
  # records the shape of getting this wrong: a unit file that was installed and enabled on
  # a box where the command never ran, so every check that read a rendered config said the
  # NIC was armed while it was not. A queue count is not visible in any rendered config —
  # it is a driver register — so the only honest check is one that asks the device and
  # **fails** when the answer is not 1. `systemctl --failed` is then the signal, which is
  # the signal this repo already looks at.
  check = pkgs.writeShellScript "lan-single-queue-check" ''
    set -u
    iface=${lib.escapeShellArg iface}
    doc="docs/services2-nic-tx-hang-2026-12-07.md"

    combined=$(${ethtool} -l "$iface" | ${pkgs.gnugrep}/bin/grep '^Combined:' | ${pkgs.coreutils}/bin/tail -n1)
    combined=''${combined//[!0-9]/}
    if [ "$combined" != "1" ]; then
      echo "lan-single-queue-check: $iface is running ''${combined:-unknown} combined queue(s), wanted 1." >&2
      echo "  That is the configuration a wedge was measured on 14 837 times; see $doc." >&2
      echo "  If lan-single-queue.service ran and igb refused the change, this is the receipt." >&2
      exit 1
    fi

    # EEE is reported, never failed on: it is `enabled - inactive` on this link (the partner
    # advertises nothing), so it is a contributor to exclude rather than a thing to depend
    # on, and a NIC whose driver will not take the setting is not an outage.
    eee=$(${ethtool} --show-eee "$iface" 2>/dev/null | ${pkgs.gnugrep}/bin/grep -c 'EEE status: disabled' || true)
    if [ "$eee" != "1" ]; then
      echo "lan-single-queue-check: note: EEE is still enabled on $iface (see $doc)" >&2
    fi
  '';
in {
  # The activator. `network-pre.target` has no `[Install]` section of its own and is not
  # `Wanted=` by anything upstream here, so it is only ever reached when a unit that must run
  # *after* it also asks for it. `networkd` is that unit: it already carries
  # `After=network-pre.target` (this module's whole ordering argument rests on that fact), and
  # `Wants=` turns the ordering edge into a real dependency — which is what makes the target
  # active, and so what makes the `WantedBy` above mean anything.
  systemd.services.systemd-networkd.wants = ["network-pre.target"];

  systemd.services.lan-single-queue = {
    description = "Pin ${iface} to one combined queue before networkd configures it";

    wantedBy = ["network-pre.target"];
    before = ["network-pre.target" "shutdown.target"];
    after = ["sys-subsystem-net-devices-${iface}.device"];
    requires = ["sys-subsystem-net-devices-${iface}.device"];
    # `network-pre.target` is reached before `basic.target`, and the default dependencies
    # (`After=basic.target`) would put this unit on the wrong side of it. Same choice
    # `systemd-networkd.service` itself makes.
    unitConfig.DefaultDependencies = false;

    serviceConfig = {
      Type = "oneshot";
      RemainAfterExit = true;

      # The stamp the guard in the next unit keys on: "the pin was attempted in this boot".
      # It is written **before** the `ethtool` call on purpose — a stamp that meant "the pin
      # succeeded" would silence the guard in exactly the case the guard exists for
      # (`igb` refusing the change). `/run` is tmpfs, so this cannot outlive a boot, which is
      # the other half of the meaning.
      #
      # This exists because the guard ran too early on the first deploy (2026-12-07) and
      # **failed the switch**: `switch-to-configuration` starts every unit newly wanted by an
      # active target, so a `multi-user.target` guard runs during activation — where the pin
      # has legitimately not applied yet, because applying it needs the link down and
      # activation is not a boot. The unit failed, `nixos-rebuild` returned 4, `nixos-confirm`
      # never ran, `system-good` stayed on the old generation and `auto-rollback.timer` was
      # armed to hard-reboot into it. A guard that asserts a *post-boot* fact must not be
      # allowed to run on any other occasion.
      RuntimeDirectory = "lan-single-queue";
      ExecStartPre = "${pkgs.coreutils}/bin/touch /run/lan-single-queue/attempted";

      ExecStart = [
        # `combined` and not `tx`: igb's `ethtool -l` reports RX/TX as `n/a` and a Combined
        # count, so `combined 1` is what takes the second queue — the only queue that has
        # ever wedged — out of the picture entirely.
        "${ethtool} -L ${iface} combined 1"

        # Best effort, and the `-` prefix is load-bearing: `--set-eee` needs driver support
        # this kernel's igb may or may not advertise, and failing the unit over a
        # contributor we are merely excluding would turn the guard in the next unit into
        # noise. If it does work, it is one fewer i210/i211 hang contributor on the link.
        "-${ethtool} --set-eee ${iface} eee off"
      ];
    };
  };

  systemd.services.lan-single-queue-check = {
    description = "Assert ${iface} came up on one combined queue";
    wantedBy = ["multi-user.target"];
    after = ["systemd-networkd.service"];
    # Runs at boot and only at boot. A `switch` starts this unit too (it is newly wanted by an
    # already-active `multi-user.target`) at a moment when the pin cannot have been applied,
    # and without this condition that made every deploy of this module fail and arm the
    # rollback net. `Condition…` makes an unmet guard *skipped*, not failed, which is the
    # honest verdict for "the pin has not been attempted in this boot".
    unitConfig.ConditionPathExists = "/run/lan-single-queue/attempted";
    serviceConfig = {
      Type = "oneshot";
      ExecStart = check;
    };
  };
}
