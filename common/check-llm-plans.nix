# CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws.
#
# The router's menu (`common/llm-plans.nix`) against the three tables that decide whether a
# row can be honoured at all: the machine table, the front door, and the box's own pack file.
# Same three entry points as `common/check-llm-hub-endpoints.nix` — `just check-eval`, the
# flake checks, and the module assertion — for the reason that file states: a guard that
# runs in one place is a guard that is not running. Pure `builtins`, because it must be
# evaluable on the router, which is where it will be typed and where nothing may be built.
#
# What it refuses, in the order the failures get worse:
#
#   * **a row whose `box` is not a machine in `common/hosts.nix`.** The router dials
#     `llm-node@<box>`, so a name absent there is a row that 502s forever with a message
#     about ssh.
#
#   * **a row whose `pack` the box does not declare.** The box's own pack file
#     (`machines/<box>/llm-node-packs.nix`) is the authority on what it can load —
#     `llm-node packs` prints it at run time, and this compares the two at build time. A
#     menu that offers a pack the box refuses is the hand-copied-drift bug in a new costume,
#     and it is the only class of mistake here a human cannot see from the page: the row
#     looks served and every request to it fails.
#
#   * **a switchable row on a box that has no controller, or a non-switchable row on one
#     that does.** "One card, two packs, switched on request" is a property of the box, not
#     of the row; getting it backwards produces a menu that promises a switch nobody can
#     make, or hides one that is available.
#
#   * **a `via` that is not a `*.int` name in `common/int-dns.nix`, not served by
#     `common/front-door.nix`, not pointed at *this* box, or not carrying `strataBearer`.**
#     The last of the four is the quiet one: without the injected header the engine 401s and
#     the router reports the box as broken. The third is the loud one: a row that dials
#     another box's name would serve a different machine from the one the client named,
#     which is the exact failure the no-decisions rule exists to prevent.
#
#   * **a separator inside a `box` or a `pack` id.** The qualified id is
#     `<box>/<pack>` and the router splits on the first `/`; an id containing one makes the
#     split ambiguous, which turns a name with one answer into a name with several. That is
#     the build-time half of the collision rule; the other half (that no qualified id equals
#     a bare id an engine reports) cannot be checked here, because a build must not ask a
#     socket — `crates/llm-hub/src/plan.rs` refuses to route an `unplanned` row instead.
#
# WHAT A PASS DOES NOT PROVE: that a box answers, that its engine reports the pack, or what
# its context window is. That is the prober's job, on a timer, with every answer labelled by
# when it was asked.
let
  PLANS = import ./llm-plans.nix;
  HOSTS = import ./hosts.nix;
  DOOR = import ./front-door.nix {hosts = HOSTS;};
  INT = import ./int-dns.nix;
  zone = (import ./config.nix).LOCAL_DOMAIN; # "int.leighhack.org"

  rows = builtins.map (key: PLANS.combos.${key} // {inherit key;}) PLANS.order;

  # The packs a box declares for itself, or `null` for a box with no controller at all.
  # Read by path because a module cannot be imported here — and that is the point: the
  # declaration a *unit* renders and the declaration this *check* reads are the same file.
  boxPacks = box: let
    path = ../machines + "/${box}/llm-node-packs.nix";
  in
    if builtins.pathExists path
    then (import path).packs
    else null;

  # `<label>` of a `*.int` FQDN, or null.
  labelOf = fqdn:
    if fqdn == null
    then null
    else builtins.head (builtins.match "([^.]+)\\..*" fqdn);

  viaFqdn = via:
    if builtins.match "[^.]+\\.${zone}" via != null
    then via
    else null;

  problems = row: let
    fqdn = viaFqdn row.via;
    label = labelOf fqdn;
    doorRow =
      if fqdn == null
      then null
      else DOOR.names.${fqdn} or null;
    packs = boxPacks row.box;
    boxAddr = HOSTS.${row.box} or null;
    # Each later check reads its own precondition first: a row already reported for one
    # reason must not also be reported four times for `null` lookups.
    badBox = boxAddr == null;
    badDns = fqdn != null && !builtins.elem label INT.names;
    badDoor = fqdn != null && doorRow == null;
    wrongBox =
      fqdn
      != null
      && doorRow != null
      && boxAddr != null
      && builtins.match ".*${boxAddr}.*" (doorRow.upstream or "") == null;
    noKey = fqdn != null && doorRow != null && !(doorRow.strataBearer or false);
    missingPack = packs != null && !(packs ? ${row.pack});
    # `switchable` is a property of the box, not of the row: a box that declares packs has a
    # controller and can be told to load one, and a box that declares none cannot be told
    # anything. So the two must agree, in both directions — a row that promises a switch
    # nobody can make, and a row that hides a switch that is available, are the same bug.
    switchMismatch = (packs != null) != row.switchable;
    # The id halves must not contain the separator, or the router's single split is
    # ambiguous — the build-time half of the collision rule in plan.rs's header.
    sep = builtins.match ".*/.*" row.box != null || builtins.match ".*/.*" row.pack != null;
  in [
    (
      if !badBox
      then null
      else ''row `${row.key}` names box `${row.box}`, which is not in common/hosts.nix; the router would dial a name that resolves nowhere.''
    )
    (
      if !sep
      then null
      else ''row `${row.key}` has a `/` inside its box or pack id; the qualified id is `<box>/<pack>` and the router splits it once.''
    )
    (
      if !missingPack
      then null
      else ''row `${row.key}` offers pack `${row.pack}`, which machines/${row.box}/llm-node-packs.nix does not declare. `llm-node packs` on that box will refuse it.''
    )
    (
      if !switchMismatch
      then null
      else ''row `${row.key}` sets switchable = ${builtins.toString row.switchable} on `${row.box}`, whose controller says otherwise.''
    )
    (
      if fqdn != null
      then null
      else ''row `${row.key}` dials `${row.via}`, which is not a `*.${zone}` name. Every row reaches its engine through the front door, because that is what injects the engine key.''
    )
    (
      if !badDns
      then null
      else ''row `${row.key}` dials `${row.via}`, a name not in common/int-dns.nix — so it does not resolve on the LAN and the router reports the box as down.''
    )
    (
      if !badDoor
      then null
      else ''row `${row.key}` dials `${row.via}`, which common/front-door.nix serves no vhost for: it resolves and then answers nothing.''
    )
    (
      if !wrongBox
      then null
      else ''
        row `${row.key}` is box `${row.box}` (${boxAddr}) but dials `${row.via}`, whose door row
        sends the request somewhere else (`${doorRow.upstream or "?"}`). A row that serves a
        different machine from the one it names is worse than an error.
      ''
    )
    (
      if !noKey
      then null
      else ''row `${row.key}` dials `${row.via}` without `strataBearer = true`: the door would inject no engine key, and the router holds none (rule 31). A 401 here reads as a dead engine.''
    )
  ];

  all = builtins.filter (x: x != null) (builtins.concatLists (builtins.map problems rows));

  # Two rows with one qualified id is one card showing two engines; the attrset cannot hold
  # a duplicate key, but `order` can name a key twice, and that is the same bug.
  dupKeys = builtins.length PLANS.order != builtins.length (builtins.attrNames PLANS.combos);
in
  if all != [] && !dupKeys
  then
    builtins.throw (''
        check-llm-plans: common/llm-plans.nix disagrees with the machine, door or DNS tables.

      ''
      + builtins.concatStringsSep "\n" (builtins.map (p: "  * ${p}") all))
  else if dupKeys
  then builtins.throw "check-llm-plans: common/llm-plans.nix's `order` repeats or omits a combo key, so two rows would share one id."
  else "ok\n"
