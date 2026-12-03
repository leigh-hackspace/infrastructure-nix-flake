# CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws; run by
# `just check-eval`.
#
# Every place a machine's *name* is written out by hand must know about every machine.
#
# WHY THIS EXISTS. `common/hosts.nix` is the address table and `flake.nix`'s `nixosConfigurations`
# is the machine list, but the thing that actually makes a machine usable is a pile of
# **hand-maintained enumerations**: the `case` whitelists in three `just` recipes, the `all)` fleet
# loops, the `h.<name>` address list `just known-hosts` keyscans, the `--servers` list the router's
# Servers tab dials, services1's three Prometheus scrape jobs, the hop stanzas in
# `common/ssh-hop.nix`, the `HOSTS.<name>` list inside `machines/gw/lib/check-network-tables.nix`
# itself, and the `Path: machines/<name>` line in `README.md`.  None of them is generated, none of
# them fails when a machine is missing from it, and the symptom is never an error: a box in no
# `case` is a `just deploy` that refuses it, a box not in `--servers` is a Servers-tab row that
# does not exist, and a box missing from that check's own list is an address no assertion covers.
# Adding `services4` on 2026-12-03 meant touching every one of them by hand, which is the moment a
# guard like this has earned its keep.
#
# WHAT IT CHECKS: for every deployable machine, that its name occurs at least once in the shape
# each site below expects, and that the fleet-wide loops name the whole fleet.
#
# WHAT IT CANNOT CHECK — know this before trusting a green run:
#
#   * **Presence is not correctness.** A file that mentions a box once, in the wrong one of its
#     three lists, passes.  This asks "did anybody think about this machine here", not "did they
#     write it into every list in that file" — per-file expected counts would need a schema for
#     each recipe's bash, which is a bigger and more brittle thing than this guard is worth.
#   * A site added tomorrow is not covered until it is added to `sites` below.
#   * The **deliberate** absences are deliberately absent, so no run here can be satisfied by
#     adding a machine to them: `machines/gw/ups.nix`'s `shutdownTargets` (a box joins it when
#     someone has established what that box is plugged into — `docs/ups-and-fleet-shutdown.md`),
#     `common/monitoring-endpoints.nix` (a gatus row is an endpoint someone dials for a verdict,
#     not a box), and `common/int-dns.nix` / `common/front-door.nix` (a `*.int` name is two rows
#     and a decision about the door — AGENTS.md rules 14 and 24).  Those absences are argued where
#     they live, which is the difference between a gap and a hole.
#
# Machine names come from `machineNames` below and are checked against `flake.nix`'s own text, so a
# machine added to the flake without being added here fails the guard rather than going unnoticed.
# They are *not* read out of `common/hosts.nix`, because the two disagree in one known way — the
# table calls the router `router`, the flake calls it `gw`, and `just deploy` carries the same
# mapping — and because `hosts.nix` also carries things that are not machines at all: the NAS and
# the three ProCurve switches, managed over Telnet, which must never appear in a `just deploy`
# whitelist.  `pi-room-sys` is in neither list: it is a configuration that runs on no box, so it is
# in no recipe that sshes anywhere (its `mkSystem` comes from a `let` binding, which is why the
# parse below is a name list rather than a regex over `flake.nix`).
#
# Text, not evaluation: `readFile` over the working tree and `builtins.replaceStrings`, no nixpkgs
# lib and no derivation, so `just check-eval` stays safe on `gw` (AGENTS.md rule 22).
let
  # Substring test without regex: the needles are names and paths, full of regex metacharacters
  # (`.`, `-`).  Same helper as ./check-printer-states.nix and
  # ../machines/gw/lib/check-network-tables.nix, same reason.
  has = sub: src: builtins.replaceStrings [sub] [""] src != src;

  machineNames = [
    "services1"
    "services2"
    "services3"
    "services4"
    "aibox"
    "gw"
  ];

  flakeText = builtins.readFile ../flake.nix;

  # `hosts.nix`'s key for a flake machine's attribute name: `gw` is the hostname, `router` is the
  # table's key for its address.  Everything else is itself.
  hostKey = n:
    if n == "gw"
    then "router"
    else n;

  # Each site: the file, the names of the machines it is *supposed* to enumerate (`skipping` lists
  # the ones whose absence there is correct and must not be "fixed"), and the alternative needles
  # any one of which proves presence.  A needle is deliberately the shortest form that proves the
  # machine is in the **list** rather than merely mentioned in a comment nearby: `"services4|"` is
  # a `case` branch, `h.services4` is an address in a keys-can list, `HOSTS.services4` is a hop
  # stanza or a scrape row.  Two alternatives per whitelist because a `case` pattern has no
  # separator on one side of its first element and no `|` after its last.
  sites = [
    {
      file = ../just/deploy.just;
      label = "just/deploy.just";
      anyOf = n: ["${n}|" "|${n}"];
      why = "the `case` whitelist that makes `just deploy` refuse anything else";
    }
    {
      file = ../just/build.just;
      label = "just/build.just";
      anyOf = n: ["${n}|" "|${n}"];
      why = "`just check-build`'s machine whitelist";
    }
    {
      file = ../just/cache.just;
      label = "just/cache.just";
      anyOf = n: ["${n}|" "|${n}"];
      why = "`just cache-warm`'s and `just check-machines`' whitelists";
    }
    {
      file = ../just/ssh.just;
      label = "just/ssh.just";
      anyOf = n: ["h.${hostKey n}"];
      why = "the address list `just known-hosts` keyscans — i.e. which boxes' pinned host keys can ever be regenerated";
    }
    {
      file = ../machines/gw/network-status.nix;
      label = "machines/gw/network-status.nix";
      anyOf = n: [''"${n}"''];
      skipping = ["gw"];
      why = "the router's Servers-tab `--servers` target list (the router does not dial itself)";
    }
    {
      file = ../machines/services1/services/observability.nix;
      label = "machines/services1/services/observability.nix";
      anyOf = n: ["\${HOSTS.${n}}:"];
      skipping = ["gw"];
      why = "services1's Prometheus scrape rows (the router's metrics come off network-status on :8091, not off a :9100)";
    }
    {
      file = ../common/ssh-hop.nix;
      label = "common/ssh-hop.nix";
      anyOf = n: ["\${HOSTS.${hostKey n}}"];
      why = "the LAN hop's `Host` stanza — without a box there, a job's ssh offers no key and the failure reads as an outage (AGENTS.md rule 32)";
    }
    {
      file = ../machines/gw/lib/check-network-tables.nix;
      label = "machines/gw/lib/check-network-tables.nix";
      anyOf = n: ["HOSTS.${hostKey n}"];
      why = "the hand-written machine list inside the network-table check itself";
    }
    {
      file = ../README.md;
      label = "README.md";
      anyOf = n: ["machines/${n}"];
      why = "this flake's own map of its machines";
    }
  ];

  # The fleet-wide loops, where a missing box silently shrinks a pass instead of refusing, which
  # is worse than the whitelists above.  Written as the whole expected list on purpose: the point is
  # that these loops are the fleet, so a loop that is one box short is a finding even if every
  # individual name still appears somewhere in the file.
  fleetLoops = [
    {
      file = ../just/build.just;
      label = "just/build.just";
      needle = "services1 services2 services3 services4 aibox gw";
      why = "`just check-build`'s `all)` loop";
    }
    {
      file = ../just/cache.just;
      label = "just/cache.just";
      needle = "services1 services2 services3 services4 aibox gw pi-room-sys";
      why = "`just cache-warm`'s and `just check-machines`' `all)` loops";
    }
    {
      file = ../docs/network-upgrade-runbook.md;
      label = "docs/network-upgrade-runbook.md";
      needle = "services1 services2 services3 services4 aibox gw";
      why = "the upgrade runbook's fleet loop (a box not in it is a box nobody upgrades)";
    }
  ];

  findings =
    builtins.concatMap (
      site: let
        text = builtins.readFile site.file;
        wanted = builtins.filter (n: !builtins.elem n (site.skipping or [])) machineNames;
      in
        builtins.map (
          n: {
            path = site.label;
            machine = n;
            why = site.why;
            ok = builtins.any (x: has x text) (site.anyOf n);
          }
        )
        wanted
    )
    sites;

  loopFindings =
    builtins.map (
      p: {
        path = p.label;
        machine = "(the whole fleet)";
        why = p.why;
        ok = has p.needle (builtins.readFile p.file);
      }
    )
    fleetLoops;

  describe = f: "${f.machine} is missing from ${f.path}: ${f.why}";

  need = cond: msg:
    if cond
    then true
    else builtins.throw "check-machine-lists: ${msg}";
in
  assert (
    need
    (builtins.all (n: has "      ${n} = mkSystem {" flakeText) machineNames)
    ''a machine this file lists is not a `mkSystem` entry of flake.nix, so the two have drifted and the guard is checking a machine that does not exist: ${
        builtins.toJSON (builtins.filter (n: !(has "      ${n} = mkSystem {" flakeText)) machineNames)
      }''
  );
  assert (
    need
    (builtins.all (f: f.ok) (findings ++ loopFindings))
    ''machine lists that do not know about a machine: ${
        builtins.toJSON (map describe (builtins.filter (f: !f.ok) (findings ++ loopFindings)))
      } — every site here is hand-maintained; this file's header says what a green run does not prove.''
  ); "ok\n"
