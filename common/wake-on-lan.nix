# MODULE — NixOS module: put a machine's NIC back into the state where a magic packet can wake it.
#
# `common/dns-records.nix`'s `wake` field is the address a *remote* NIC compares a
# magic packet against, and this module is the other half of the same fact: the box
# itself has to be listening for one.  `ethtool -i`/`Supports Wake-on` says what the
# silicon can do, `Wake-on:` says what the kernel currently asks it to, and the second
# is **not** derived from the first — a NIC that supports `g` boots with the filter
# off unless something turns it on.  Measured across the fleet on 2026-12-08, the day
# the wake MACs were audited: services1, services3 and services4 all read
# `Supports Wake-on: pumbg` / `Wake-on: g` by luck of their firmware or their BIOS, and
# **aibox read `Wake-on: d`** — off — on both RTL8125B ports, so every packet the
# router's Wake button sent to that box died at the NIC whatever address it carried.
# The decision and the six readings are `docs/ups-and-fleet-shutdown.md` §8's
# "Amended 2026-12-08".
#
# **The setting is a runtime one and does not survive a reboot**, which is the whole
# reason this exists as a unit rather than a line in a networking file: `ethtool -s`
# writes the driver's filter through netlink, nothing persists it, and the state a
# magic packet needs is exactly the state of a machine that has just been powered off
# and on again.  There is no NixOS option for it — `systemd.network.links`/`netdevs`
# set a name and a *MAC*, not a wake filter — so the mechanism is a one-shot unit after
# `network-online.target`, on the interface that carries the address the router
# reserves for this box.
#
# The interface is **read out of the table, not typed here**: a `.nix` file that named
# `lan` on four boxes and something else on the fifth is how the unit would match
# nothing on the fifth and report success (`docs/paper-printers.md` is what that story
# looks like from the other end).  `machines/gw/lib/wake-targets.nix` holds the reading
# — the record for this box's address in `common/dns-records.nix`, by address, because
# `common/hosts.nix` and the records table do not spell the NAS the same way — and
# `./check-network-tables.nix` refuses a record whose `wake` MAC is not one the table
# has measured, which is the assertion that would have caught the deployed half of this
# (a VLAN child's synthetic address sent as a wake target on services1 and aibox).
#
# A machine that **cannot** be woken on the wired NIC — no such port, a management port
# that does not support it, a box that is deliberately never woken — leaves this module
# unimported, and says why in its own header.  What `Supports Wake-on` prints matters
# more than it looks: it is the silicon's answer, and this unit turns on only `g`
# because that is the one bit every NIC in the fleet advertises — a box whose card does
# not list `g` is a box whose `Wake-on` stays off however many times this unit runs,
# and the measurement is `ethtool <iface> | grep 'Supports Wake-on'` on the box
# (2026-12-08: `pumbg` on all four that were readable).
{
  config,
  pkgs,
  ...
}: let
  HOSTS = import ./hosts.nix;
  RECORDS = import ./dns-records.nix;
  WAKE = import ../machines/gw/lib/wake-targets.nix;

  machine = config.networking.hostName;

  # The record for *this* box's address, by address, and its `wake` field.  Either
  # half missing means the unit is not created at all: an `ExecStart` naming
  # `--interface ""` is a unit that fails at boot on the box nobody is watching.
  record = WAKE.recordOf RECORDS HOSTS machine;
  wakeMac =
    if record == null || !(record ? wake)
    then null
    else record.wake;

  # The interface this box's NIC is renamed to, read out of the `.link` rule that owns
  # it rather than assumed to be `lan`: the name is a *consequence* of that file, and
  # the file that would change is the one that says so.  Matched on the rule's
  # `matchConfig.MACAddress`, which is the same measurement the record's `wake` field
  # is — so the assertion below is the check that the two are the same NIC, and a box
  # whose rule matches a different address fails to evaluate instead of arming the
  # wrong port.
  iface = builtins.head (
    builtins.concatMap
    (
      l: let
        matched = (l.matchConfig.MACAddress or null) == wakeMac;
      in
        if matched
        then [l.linkConfig.Name]
        else []
    )
    (builtins.attrValues config.systemd.network.links)
  );
in {
  # A box that turns this on has said it wants to be woken, and the assertion below is
  # what makes that statement mean something on the box rather than in a file.
  assertions = [
    {
      assertion = wakeMac != null;
      message = "${machine} imports common/wake-on-lan.nix, but common/dns-records.nix's record for ${HOSTS.${machine}} has no `wake` field: read the NIC's own MAC off the box (`ip -d link show dev <parent>` prints `permaddr` only when it differs from the address in use) and add it, or do not import this module.";
    }
    {
      assertion = iface != null && iface != "";
      message = "${machine} imports common/wake-on-lan.nix but no systemd.network link matches the wake MAC ${toString wakeMac}: the NIC it would configure does not exist under a name this flake renames, so the unit would match nothing. Add the `.link` rename (match on the MAC, never on the kernel name) or do not import this module.";
    }
  ];

  systemd.services.wake-on-lan = {
    description = "Arm Wake-on-LAN on ${machine}'s NIC (${toString wakeMac})";
    wantedBy = ["multi-user.target"];
    # **Not `INFRA.mkNeverGiveUp`, and that is a measured finding rather than a style
    # choice:** the first deploy of this unit (services2, 2026-12-05) came up
    # `Loaded: bad-setting` with `Service has Restart= set to either always or
    # on-success, which isn't allowed for Type=oneshot services. Refusing.` — systemd
    # rejects the whole unit, so `ethtool` never ran, the unit file was still installed
    # and `enabled`, and every check that reads a *rendered* config or a unit list said
    # the box was armed while the NIC was not.  A oneshot has nothing to restart anyway:
    # `RemainAfterExit` plus `wantedBy` is the retry the setting needs, and a failed
    # run leaves the wake filter off, which the next boot tries again.
    after = ["network-online.target" "systemd-udevd.service"];
    wants = ["network-online.target"];
    serviceConfig = {
      Type = "oneshot";
      RemainAfterExit = true;
      # `ethtool -s` needs CAP_NET_ADMIN; nothing else here does, and a service that
      # only ever writes one driver setting has no business owning a login or a home.
      # One bit only, `g` (magic packet): `p` (wake on phy activity) and `s`/`d`
      # (pattern match, directed or broadcast) would wake this box on traffic it did
      # not ask for, which on a box in a room full of printers is most nights.
      ExecStart = "${pkgs.ethtool}/bin/ethtool -s ${toString iface} wol g";
    };
  };
}
