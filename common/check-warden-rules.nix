# CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws; run
# by `just check-eval` and by `nix flake check`.
#
# `common/night-warden-rules.nix`'s output, refused before it can reach a box.
#
# WHY THIS EXISTS. `crates/night-warden` turns each rule row into a fact with a **state**, and a
# malformed row makes the state wrong rather than making the build fail — which is worse, because the
# page still renders and still says `ok`. `common/check-census-rows.nix` is the same argument for the
# census, and the reason the helper exists as a helper rather than a `let` inside the module: this
# file and `machines/services4/night-warden.nix` must agree on one derivation, byte for byte. The
# runtime loader (`crates/night-warden/src/rules.rs::load`) refuses most of these too — an empty rule
# list, an action that is not a row, a severity the table never declared — and catching them at
# evaluation is the difference between a build that fails and a page that lies.
#
# WHAT IT CHECKS — only the shapes that make a fact impossible, misreadable, or about the wrong box:
#
#   * **a rule that can only answer `ok`.** A rule whose source yields nothing for *this* box — an
#     `llm/*` row on a box with no plan row, a `leases` row on a network with no declared MACs, an
#     `ssh` row on a box with no pinned hosts — reports a clean network forever. This is the most
#     likely failure of a nightly agent, and it is the one an eval can see.
#   * **a URL outside the network.** The pass's blast radius is `localPrefixes`; the module's
#     `IPAddressDeny=any` is what turns it into an errno. A rule URL whose host is not an address in
#     `common/hosts.nix`, not a name in `common/int-dns.nix`, and not inside one of the prefixes is a
#     rule the fence will refuse — and a rule the fence refuses reads as `quiet`, i.e. as a device
#     that chose not to answer. That is rule 24's third class from the wrong side.
#   * **a `file://` rule naming a path nothing renders.** A fact in a file is a fact only while the
#     module renders that file; `/etc/ssh/ssh_known_hosts` is the one this table has, and the guard
#     refuses the rest rather than trusting this file's list.
#   * **a wake row that is not a wake MAC** (`docs/ups-and-fleet-shutdown.md` §8): a reservation's MAC
#     is not a wake MAC, because a VLAN child's address wakes nothing. The guard restates the doc so
#     the derivation is checked rather than the intention.
#   * **a verb with no fence.** A `restart` action whose unit is also on the deny list can never fire:
#     dead config that lies about what the agent can do. A `restart` tier with an empty deny list is a
#     verb with nothing around it. An `escalate` row must reach nothing.
#   * **a rule that grants itself a verb**, a severity or tier the table never declared, a rule with no
#     `source`, a `gate` that is not a bool, a zero budget, an empty rule list.
#   * **a rule that grants itself a verb**, a severity or tier the table never declared, a rule with no
#     `source`, a `gate` that is not a bool, a zero budget, an empty rule list.
#
# The box is named below because `machines/services4/night-warden.nix` names it. A pass that moves to
# another box is a change to both files together, and `common/check-machine-lists.nix` is the guard
# that refuses a machine list which forgot a box — so the move is a two-file change and not a habit.
let
  hosts = import ./hosts.nix;
  records = import ./dns-records.nix;
  vlans = import ./vlans.nix;
  int = import ./int-dns.nix;
  config = import ./config.nix;
  endpoints = import ./llm-endpoints.nix;
  plans = import ./llm-plans.nix;
  health = import ./health-thresholds.nix;
  hostname = "services4";

  R = import ./night-warden-rules.nix {
    inherit hosts records vlans int config endpoints plans health hostname;
  };

  # The paths the module is known to render. A `file://` rule may name only one of these: a rule that
  # reads a file nothing renders is a rule that reads nothing, and it will read nothing forever.
  renderedFiles = ["/etc/ssh/ssh_known_hosts"];

  zoneHost = label: "${label}.${config.LOCAL_DOMAIN}";

  knownHost = host:
    builtins.elem host (builtins.attrValues hosts)
    || builtins.elem host (builtins.map zoneHost int.names)
    || builtins.elem host (builtins.map zoneHost (builtins.attrNames int.answeredBy));

  # Is an address inside one of the network's own prefixes? `IPAddressDeny=any` plus the prefix allow
  # list is what turns `may_dial` into an errno, so a rule URL outside the prefixes is a rule that
  # reads as `quiet` forever — the wrong fact, on a page that looks fine.
  #
  # WHAT THIS CANNOT CHECK: a prefix that is not a whole number of octets. Nix has no bitwise
  # operators, so `10.3.0.0/22` can only be compared octet by octet (here it would compare the first
  # two, which is true but weaker). Every IPv4 prefix in `common/vlans.nix` is a /24 as this runs, so
  # the check is exact for the fleet today and weaker for a future one — which is why it says so.
  octets = a: builtins.match "([0-9]+).([0-9]+).([0-9]+).([0-9]+).*" a;

  # Whole octets only, as the header says. A prefix that is not a whole number of octets has no entry
  # here, so `contains` returns false for it and the guard cannot claim anything about it.
  octetsOfPrefix = {
    "8" = 1;
    "16" = 2;
    "24" = 3;
    "32" = 4;
  };

  contains = p: host: let
    parts = builtins.match "([0-9]+).([0-9]+).([0-9]+).([0-9]+)/([0-9]+)" p;
    k =
      if parts == null
      then 0
      else octetsOfPrefix.${builtins.head (builtins.tail (builtins.tail (builtins.tail (builtins.tail parts))))} or 0;
    h = octets host;
  in
    parts != null && h != null && k > 0 && builtins.length (builtins.filter (i: builtins.elemAt h i == builtins.elemAt parts i) (builtins.genList (i: i) k)) == k;

  insidePrefixes = host: builtins.any (p: contains p host) R.networks;

  # `match` is a whole-string match, so the trailing `.*` is not decoration: without it every URL with
  # a path is "not an http URL", which is the kind of green that reads as a clean table.
  urlHost = url: builtins.match "https?://([^/:]+).*" url;

  # A rule whose source can yield nothing for this box: a statement about the table, not about
  # tonight, and exactly what an eval can prove.
  emptySource = r:
    (r.source == "common/llm-plans.nix" && R.declaredModels == [])
    || (r.source == "common/dns-records.nix" && R.macs == {})
    || (r.source == "common/ssh-known-hosts.nix" && R.hosts == {});

  ruleErrors = r:
    builtins.filter (e: e != "") [
      (
        if r.id == ""
        then "a rule with no id"
        else ""
      )
      (
        if !builtins.elem r.severity R.severities
        then "rule ${r.id}: severity `${r.severity}` is not declared"
        else ""
      )
      (
        if r.action != "observe" && builtins.length (builtins.filter (a: a.id == r.action) R.actions) == 0
        then "rule ${r.id}: action `${r.action}` is not an action row — a rule cannot grant itself a verb"
        else ""
      )
      (
        if r.source == ""
        then "rule ${r.id}: no source; a fact with no table to name cannot be a verdict"
        else ""
      )
      (
        if !builtins.isBool r.gate
        then "rule ${r.id}: gate is not a bool"
        else ""
      )
      (
        if r.cmp == "" || r.threshold == ""
        then "rule ${r.id}: cmp and threshold are both needed"
        else ""
      )
      (
        if emptySource r
        then "rule ${r.id}: ${r.source} yields nothing for ${hostname}, so it can only ever answer ok"
        else ""
      )
    ]
    ++ (
      if r.url == ""
      then []
      else if builtins.match "file://.*" r.url != null
      then
        builtins.filter (e: e != "") [
          (
            if !builtins.elem (builtins.substring 7 (builtins.stringLength r.url - 7) r.url) renderedFiles
            then "rule ${r.id}: `file://${builtins.substring 7 (builtins.stringLength r.url - 7) r.url}` is a path no module renders"
            else ""
          )
        ]
      else if urlHost r.url == null
      then ["rule ${r.id}: url `${r.url}` is not an http(s) URL"]
      else let
        h = builtins.head (urlHost r.url);
      in
        builtins.filter (e: e != "") [
          (
            if !knownHost h
            then "rule ${r.id}: url host `${h}` is not an address in common/hosts.nix or a name in common/int-dns.nix"
            else ""
          )
          (
            if builtins.match "[0-9].*" h != null && !insidePrefixes h
            then "rule ${r.id}: url host `${h}` is outside the network's own prefixes"
            else ""
          )
        ]
    );

  actionErrors = a:
    builtins.filter (e: e != "") [
      (
        if a.id == ""
        then "an action with no id"
        else ""
      )
      (
        if !builtins.elem a.tier R.tiers
        then "action ${a.id}: tier `${a.tier}` is not declared"
        else ""
      )
      (
        if a.tier == "restart" && builtins.elem a.unit R.denyUnits
        then "action ${a.id}: its unit is on the deny list, so it can never fire — dead config"
        else ""
      )
      (
        if a.tier == "escalate" && a.url != ""
        then "action ${a.id}: an escalate row must reach nothing"
        else ""
      )
    ];

  wakeErrors = w:
    if w.mac == builtins.head records.${w.name}.macs && builtins.length records.${w.name}.macs > 1
    then ["wake row ${w.name}: the MAC is `macs[0]`, which is a reservation MAC and not a wake MAC (docs/ups-and-fleet-shutdown.md §8)"]
    else [];

  errors =
    builtins.concatLists (builtins.map ruleErrors R.rules)
    ++ builtins.concatLists (builtins.map actionErrors R.actions)
    ++ builtins.concatLists (builtins.map wakeErrors R.wake)
    ++ builtins.filter (e: e != "") [
      (
        if builtins.length R.rules == 0
        then "no rules: a pass with no rules reports nothing, which is not a network that is fine"
        else ""
      )
      (
        if R.denyUnits == []
        then "no deny list: a restart tier with nothing around it"
        else ""
      )
      (
        if builtins.length (builtins.filter (a: a.tier == "restart") R.actions) > 0 && R.denyUnits == []
        then "a restart action with an empty deny list"
        else ""
      )
      (
        if R.budget.maxLlmCalls < 1
        then "budget.maxLlmCalls is 0"
        else ""
      )
      (
        if R.budget.maxTokens < 1
        then "budget.maxTokens is 0"
        else ""
      )
      (
        if R.budget.maxActionsPerPass < 1
        then "budget.maxActionsPerPass is 0"
        else ""
      )
      (
        if R.budget.maxDays < 1
        then "budget.maxDays is 0; a pass with no history has no baseline"
        else ""
      )
      (
        if R.budget.promptVersion == ""
        then "budget.promptVersion is empty; every narrative must name the prompt it used"
        else ""
      )
      (
        if builtins.length R.networks == 0
        then "no local prefixes: the blast radius is empty and every rule would be refused"
        else ""
      )
      (
        if R.llm.agentOrder == []
        then "no order: the pass cannot choose a route"
        else ""
      )
      (
        if R.llm.bases == {}
        then "no bases: the pass cannot dial a route"
        else ""
      )
      (
        if R.zone == ""
        then "config.nix LOCAL_DOMAIN is empty"
        else ""
      )
      (
        if builtins.attrNames R.hosts == []
        then "no hosts: the address table is empty"
        else ""
      )
    ];

  okIfEmpty = errs:
    if errs == []
    then "ok\n"
    else throw (builtins.concatStringsSep "\n  night-warden-rules: " (["night-warden-rules:"] ++ errs));
in
  okIfEmpty errors
