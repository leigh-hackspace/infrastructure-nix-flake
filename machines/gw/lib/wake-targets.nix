# HELPER — pure functions over the network tables, no options and no derivation.
# Read by `machines/gw/network-status.nix` (which turns the result into `--wake`
# pairs) and by `./check-network-tables.nix` (which asserts the same reading), so
# there is one answer to "which MAC does this box answer a magic packet on" rather
# than two that can disagree.
#
# WHY THIS IS A FILE AND NOT THREE LINES IN THE MODULE: the answer turned out to be
# two facts, not one, and the wrong one was deployed.  A wake target wants the MAC of
# the **physical NIC** — the board's own burned-in address, the one a sleeping NIC
# compares a magic packet against — while `common/dns-records.nix`'s `macs` is the
# list of addresses *this router* will hand the box, which on services1 and aibox
# begins with a VLAN child's synthetic address.  Taking `macs[0]` therefore addressed
# the packet at an address no silicon owns, on two of six rows, while the button
# reported success (`docs/ups-and-fleet-shutdown.md` §8's 2026-12-08 amendment holds
# the measurement; `common/dns-records.nix`'s `wake` field header holds how to read
# one correctly).
#
# The join is by **address** rather than by name, which is a decision and not a
# convenience: `common/hosts.nix` calls the NAS `nas` and `common/dns-records.nix`
# calls the same record `nas2`, so a name-based join drops the NAS's row and the one
# box whose power state nobody can read loses its button.
#
# Takes **no arguments**, like `./network-tables.nix` beside it and unlike a NixOS
# module, because `./check-network-tables.nix` is evaluated as a bare expression
# (`nix eval -f`) and a `{lib}:` parameter would only work inside a module.
let
  # The record for an address, or `null` when no record claims it.  The whole record
  # rather than a MAC, so a caller can name which half is missing.
  recordOf = records: hosts: name: let
    byIp =
      builtins.filter (r: (r.ipv4 or null) == hosts.${name})
      (builtins.attrValues records);
  in
    if byIp == []
    then null
    else builtins.head byIp;

  # The MAC to wake a name on, or `null`.  `null` is the whole design: `wake.rs`
  # answers a name with no target `404 no --wake` and the SPA prints the reason,
  # where a placeholder (`00:00:00:00:00:00`) would send a packet to an invented
  # address and report success — the exact failure `wake` was added to end, one layer
  # down.
  wakeMacOf = records: hosts: name: let
    r = recordOf records hosts name;
  in
    if r == null || !(r ? wake)
    then null
    else r.wake;

  # `--wake <name>=<mac>`, one pair per name that has one, and **nothing at all** for
  # a name that has not.  A box nobody has read a MAC off is a missing button, not a
  # guessed one; the row names the missing fact.
  wakeFlags = records: hosts: names:
    builtins.concatLists
    (map
      (
        n: let
          mac = wakeMacOf records hosts n;
        in (
          if mac != null
          then ["--wake" "${n}=${mac}"]
          else []
        )
      )
      names);
in {
  inherit recordOf wakeMacOf wakeFlags;
}
