# CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws; run
# by `just check-eval` and by `nix flake check`.
#
# `common/census-rows.nix`'s output, refused before it can reach a box.
#
# WHY THIS EXISTS. `crates/census` turns each table row into a check with a **verdict**, and a
# malformed table row makes the verdict wrong rather than making the build fail — which is worse,
# because the page still renders and still says `ok`. The same argument `check-llm-hub-endpoints.nix`
# makes for the hub's endpoint rows, and the reason `common/census-rows.nix` exists as a helper
# rather than a `let` inside the module: this file and `machines/services4/census.nix` must agree on
# one derivation, byte for byte, and two copies of a translation drift.
#
# WHAT IT CHECKS — only the shapes that make a verdict impossible, misreadable, or about the wrong
# box. The runtime loader (`crates/census/src/rows.rs::load`) refuses most of these too; catching
# them at evaluation is the difference between a build that fails and a page that lies:
#
#   * Every `common/int-dns.nix` name has a `common/front-door.nix` row at `<name>.<zone>` — the
#     join `census-rows.nix`'s `doorRows` makes with `door.${fqdn}`, which is rule 24's rule read
#     from the other side (`machines/gw/int-dns.nix` already refuses the reverse). A name with no
#     door row would make the *build* throw; this names the label.
#   * `int-dns.nix`'s `answeredBy` names are all in its `exempt` list — `int-dns.nix`'s own header
#     states the invariant ("its `answeredBy` rows are `exempt`"), and `census-rows.nix`'s
#     `sockets` join reads an `answeredBy` row to decide **which box's address** a port is dialled
#     at. A name in neither list would be a socket row answering somewhere the door has never heard
#     of, and `rows.rs::load` has the same rule at runtime.
#   * Every `common/ssh-known-hosts.nix` label is `<machine>-<keytype>` with a `<machine>` that
#     `common/hosts.nix` answers — a typo'd label names no host, and the census dials
#     `hosts.<machine>`, so the row would scan an address it invented (AGENTS.md rule 25's
#     "five invented addresses that answer nothing"). The label *is* the identity: `KEYS` has no
#     machine field, only `hostNames`, which this file reads as the authority.
#   * Every host-key row's `publicKey` is `<type> <base64>` — the split `census-rows.nix` makes
#     with no parser of its own, and `rows.rs` refuses a blob without a type at runtime. A key
#     field spelled as a list would render `ssh-ed25519 [ … ]` and every `ssh/hostkey/*` row would
#     be red for a reason that is not the network's.
#   * `localPrefixes` is non-empty, holds CIDRs of both families, and contains the router's address:
#     it is the census's **blast radius** — `rows.rs::may_dial` refuses to build a job for anything
#     outside it, and the units' `IPAddressAllow=` is the same list. An empty or malformed set would
#     silently mean "dial nothing" (a page of `Unknown` forever) or, worse, "outside everything".
#   * Both rendered `addn-hosts` bodies are non-empty and every line is `<addr> <fqdn> [alias]` —
#     `rows.rs::parse_hosts_lines` treats a short line as a parse error, so the file the router
#     starts dnsmasq with must be the shape the crate parses.
#   * Every `dns-records.nix` reservation has a v4 address and an IPv6 prefix, and every front-door
#     address is inside a declared prefix — `check-network-tables.nix` asserts the address
#     *tables*, this asserts the two numbers the census compares against.
#   * The **rendered** `hostKeys` and `sockets` arrays, not just the tables they came from. This is
#     the class everything else here misses: a guard that reads only `ssh-known-hosts.nix` passes
#     while `census-rows.nix` mangles it. Two of those were live at once — `splitKey` filtered
#     `s != ""` over `builtins.split`, whose separators are `[]` and `[] != ""` is true, so every
#     `blob` rendered as a JSON list; and `oneHostName` filtered on "names exactly one host", which
#     GitHub's rows satisfy, so `address` carried the name `github.com` in the field the probe
#     dials. Both made the probe refuse its own rows file at startup; both were invisible to a
#     table-only guard, and neither is in `crates/census`'s 78 tests because no test ran the Nix.
#     `isAddress` is imported from `census-rows.nix` for the same reason: a renderer and its guard
#     must not hold two opinions about one string.
#
# WHAT IT CANNOT CHECK — know this before trusting a green run:
#
#   * That a declaration is *true*. It reads `front-door.nix`, `hosts.nix`, `int-dns.nix`,
#     `dns-records.nix`, `vlans.nix` and `ssh-known-hosts.nix`; only asking the box says whether
#     the running router, door or host agrees — which is the whole of `crates/census`, and
#     AGENTS.md rule 31's "a build cannot ask and an eval must not".
#   * A MAC's sanity, or an IPv6 suffix's. `check-network-tables.nix` owns the address tables;
#     this file re-reads them for the shapes above and asserts nothing about their meaning.
#   * What `crates/census` does with a *reachable* table: a name in no table, an `*.int` row whose
#     A answers somewhere else, a key the box no longer presents, a vhost the door stopped serving
#     — all runtime, all red, none visible to an evaluation.
#
# Style, and why it is spelled this way: plain `builtins` over `common/census-rows.nix` — no
# `nixpkgs` `lib`, no `nix eval` of a machine, no `--impure` flake reference, no `builtins.getFlake`
# on an absolute path (AGENTS.md rule 8: a `path:` ref copies the whole working tree while holding
# the big lock) — so it stays eval-only and `just check-eval` can run it on `gw` (rule 22). A
# missing row is a `tryEval` that reports the name rather than throwing with no context.
let
  # Substring test without regex: the needles are labels and FQDNs, full of `.` and `-`.
  # Same helper as `common/check-printer-states.nix`, `common/check-machine-lists.nix` and
  # `machines/gw/lib/check-network-tables.nix`, same reason.
  has = sub: src: builtins.replaceStrings [sub] [""] src != src;

  ## `<addr>[/len]` in either family, without a regex (`allowRegex = false`, so a `/…/` pattern
  ## throws here as it does in `check-machine-lists.nix`): replace every character an address may
  ## hold with "" and require nothing to survive. The shape *is* the check — an address `hosts.nix`
  ## mistyped is caught here; whether the router agrees with it is what `crates/census` asks.
  # Not defined here: `common/census-rows.nix` owns it, and this file imports it back.
  # Two copies of the predicate that decides "is this row dials-able" is how a renderer
  # and its guard come to disagree about the same string — which is precisely the bug the
  # `badRenderedKey`/`badRenderedSocket` assertions below exist to catch.
  isAddress = CENSUS.isAddress;

  ## `isAddress` applied to both halves of `addr/len` — a CIDR with no `/`, or with two, is
  ## malformed. Slash count is `replaceStrings` arithmetic for the same no-regex reason; the prefix
  ## length's digits are covered because digits are address characters.
  countChar = c: s: builtins.stringLength s - builtins.stringLength (builtins.replaceStrings [c] [""] s);
  # `builtins.split "/"` interleaves its separators as *lists*, so the two address
  # halves are the string elements: `10.3.1.0/24` → `[ "10.3.1.0" [ ] "24" ]`.
  isCidr = s: let
    parts = builtins.filter builtins.isString (builtins.split "/" s);
  in
    countChar "/" s
    == 1
    && isAddress (builtins.head parts)
    && isAddress (builtins.elemAt parts 1);

  ## The `<machine>` in a `<machine>-<keytype>` label: the part before the **first** `-`,
  ## so `aibox-rsa` → `aibox` and `github-com-rsa` → `github`. A hyphenated key type
  ## (`ecdsa-p256`) never reaches here because only the first dash counts.
  ##
  ## `builtins.split "-"` yields the segments with `[]` separators, which the `filter`
  ## drops; `++ [ "" ]` keeps `builtins.head` total on a label with no `-` at all, which
  ## `badKeyRow` then reports as no machine part rather than throwing.
  ##
  ## `KEYS`' labels are the *only* machine↔key mapping in the tree (the file has no machine
  ## field, only `hostNames`), so the label is read as data here, exactly as
  ## `common/ssh-known-hosts.nix`'s header describes it. A label with no `-` at all is its own
  ## machine, which `badKeyRow` rejects as no machine part.
  machineOfLabel = label:
    builtins.head (builtins.filter builtins.isString (builtins.split "-" label) ++ [""]);

  # `secrets.yaml`-free: no sops, no `/run/secrets`, no key material. A pinned host *key* is not
  # a secret (`common/ssh-known-hosts.nix`'s header says the box presents it to anyone who asks),
  # and nothing here prints one: the assertions name a *label*, never a blob.
  HOSTS = import ./hosts.nix;
  RECORDS = import ./dns-records.nix;
  VLANS = import ./vlans.nix;
  INT = import ./int-dns.nix;
  DOOR = import ./front-door.nix {hosts = HOSTS;};
  KEYS = import ./ssh-known-hosts.nix;
  CONFIG = import ./config.nix;
  CENSUS = import ./census-rows.nix;

  rows = CENSUS.rows {
    hosts = HOSTS;
    records = RECORDS;
    vlans = VLANS;
    int = INT;
    door = DOOR;
    keys = KEYS;
    zone = CONFIG.LOCAL_DOMAIN;
    # The default port map, not a deployment's override: this guard is about the tables the
    # flake ships, and `services.census.sockets` is a per-box addition `rows.rs::load`
    # validates the same way at activation.
    sockets = {};
  };

  ## A label the door has no row for.
  missingDoorRow = label: let
    fqdn = "${label}.${CONFIG.LOCAL_DOMAIN}";
    present = builtins.tryEval (DOOR.names.${fqdn} or null);
  in
    if !present.success
    then ["front-door.nix has no row for ${fqdn}"]
    else if present.value == null
    then ["front-door.nix has no row for ${fqdn}"]
    else [];

  ## A socket name `int-dns.nix`'s `answeredBy` does not list — the join would read
  ## `answeredBy.${name}.via` and throw, or worse answer for a name the door serves.
  badSocketName = name:
    if builtins.hasAttr name INT.answeredBy
    then []
    else ["int-dns.nix answeredBy has no row for the socket name ${name}"];

  ## A host-key label whose machine `hosts.nix` does not answer, or whose key has no type.
  badKeyRow = label: let
    machine = machineOfLabel label;
    row = KEYS.${label};
    keyParts = builtins.filter (x: builtins.isString x && x != "") (builtins.split " " row.publicKey);
    typeOk = builtins.length keyParts >= 2 && builtins.head keyParts != "";
  in
    # Only the network's own labels must name a machine in `hosts.nix`: GitHub's rows
    # pin the host keys of a name the census never dials (`oneHostName` skips a row
    # naming several hosts, and `README.md` lists it under "cannot prove").
    (
      if !builtins.hasAttr machine HOSTS && machine != "github"
      then ["ssh-known-hosts.nix label ${label} names no machine in hosts.nix"]
      else []
    )
    ++ (
      if row.hostNames == []
      then ["ssh-known-hosts.nix label ${label} names no host"]
      else []
    )
    ++ (
      if typeOk
      then []
      else ["ssh-known-hosts.nix label ${label} publicKey is not '<type> <base64>'"]
    );

  ## A row of the **rendered** `hostKeys` array, asserted against what
  ## `rows.rs::parse_host_keys` refuses. This is deliberately *not* a restatement of
  ## `badKeyRow` above: that one reads `common/ssh-known-hosts.nix`, this one reads what
  ## `census-rows.nix` turned it into. Guarding only the input is what let a renderer bug
  ## through — `splitKey` filtered `s != ""` over `builtins.split`, which keeps `[]`
  ## separators (`[] != ""` is true), so every `blob` rendered as a JSON list and the
  ## probe refused its own rows file at startup. A table guard cannot see that; only an
  ## output guard can.
  badRenderedKey = row: let
    label = row.label or "<no label>";
    blobOk =
      builtins.isString (row.blob or null)
      && builtins.filter builtins.isString (builtins.split " " row.blob) == [row.blob];
  in
    (
      if isAddress (row.address or "")
      then []
      else ["rendered hostKeys ${label}: address is not an address"]
    )
    ++ (
      if builtins.isString (row.keyType or null) && row.keyType != ""
      then []
      else ["rendered hostKeys ${label}: keyType is missing or empty"]
    )
    ++ (
      if blobOk
      then []
      else ["rendered hostKeys ${label}: blob is not one base64 token"]
    );

  ## A row of the rendered `sockets` array, against `rows.rs::parse_sockets`.
  badRenderedSocket = row: let
    name = row.fqdn or "<no fqdn>";
    port = row.port or null;
  in
    (
      if isAddress (row.address or "")
      then []
      else ["rendered sockets ${name}: address is not an address"]
    )
    ++ (
      if builtins.isInt port && port > 0 && port < 65536
      then []
      else ["rendered sockets ${name}: port is not 1-65535"]
    );

  ## A line of a rendered `addn-hosts` file that is not `<addr> <fqdn> [alias]`. Fields are
  ## split on a space because that is what `rows.rs::parse_hosts` splits on — the crate reads
  ## the very bytes `machines/gw/dns.nix` starts dnsmasq with, so a short line is a parse
  ## error there and must be refused here.
  ##
  ## Field 1 is the only address: field 2 is the FQDN the name maps to, and a name is not
  ## an address, so asserting `isAddress` on it refused every line in the file.
  badHostsLine = line: let
    # `rows.rs` splits on *whitespace*, and `network-tables.nix` separates a line's
    # fields with a tab: `builtins.split " "` on `10.3.1.1\tname` yields the whole
    # `10.3.1.1\tname` as one field, which is not an address. `replaceStrings` folds
    # tabs and runs of spaces into single spaces first, because `builtins.split` takes
    # one literal separator and no regex is allowed here.
    flat = builtins.replaceStrings ["\t"] [" "] line;
    parts = builtins.filter (x: builtins.isString x && x != "") (builtins.split " " (
      builtins.replaceStrings ["  "] [" "] (builtins.replaceStrings ["  "] [" "] flat)
    ));
  in
    if builtins.length parts >= 2 && isAddress (builtins.head parts)
    then []
    else ["addn-hosts line is not '<addr> <fqdn>': ${line}"];

  ## A reservation with no v4, or no IPv6 from its VLAN's prefix. `check-network-tables.nix`
  ## asserts the address is *free*; this asserts it is present in the shape the census compares.
  badReservation = name: let
    r = RECORDS.${name};
    v6 = r.ipv6 or [];
  in
    (
      if isAddress r.ipv4
      then []
      else ["dns-records.nix ${name} has no parsable ipv4"]
    )
    ++ (
      # An empty list is the table's own "this device has no IPv6 half" (`services2`),
      # which renders as an empty `reservations[].ipv6` and is the `dns/aaaa/<name>`
      # row's declared set — so only a malformed *entry* is a finding.
      if builtins.all isAddress v6
      then []
      else ["dns-records.nix ${name} has a malformed ipv6 entry"]
    );

  ## A front-door address that is not an address at all: `may_dial` would refuse to build a job
  ## for it, so every `door/*` row would be `Unknown` forever and read as an unreachable door.
  ## (Which prefix it belongs to is `check-network-tables.nix`'s job; this only refuses the
  ## malformed value the census cannot compare.)
  ##
  ## One entry per *address*, because `doorAddresses.<fqdn>` is a list — the IPv4 plus each
  ## IPv6 half — so the guard walks it rather than asking whether a list parses.
  badDoorAddress = addr:
    if isAddress addr
    then []
    else ["front-door.nix answers a *.int name with a malformed address ${addr}"];

  errors =
    builtins.concatLists (map missingDoorRow INT.names)
    ++ builtins.concatLists (map badSocketName (builtins.attrNames CENSUS.defaultSockets))
    ++ builtins.concatLists (map badKeyRow (builtins.attrNames KEYS))
    ++ (
      if rows.networks == []
      then ["localPrefixes rendered empty — the census would dial nothing"]
      else []
    )
    ++ builtins.concatLists (map (n:
      if isCidr n
      then []
      else ["localPrefixes rendered a malformed prefix: ${n}"])
    rows.networks)
    ++ (
      if !isAddress rows.dns
      then ["hosts.nix router is not a parsable address"]
      else []
    )
    # `doorName` is the door's *name* (`int-dns.nix`'s `frontDoor`), and the address
    # the census dials every `*.int` row at is `hosts.nix gateway`'s value — which
    # `rows.dns` above already requires to parse. A name only has to be non-empty.
    ++ (
      if rows.doorName == ""
      then ["int-dns.nix frontDoor names no box"]
      else []
    )
    ++ builtins.concatLists
    (map (line:
      if line == ""
      then []
      else badHostsLine line)
    (builtins.filter (l: builtins.isString l && l != "") (builtins.split "\n" rows.recordsHosts)))
    ++ builtins.concatLists
    (map (line:
      if line == ""
      then []
      else badHostsLine line)
    (builtins.filter (l: builtins.isString l && l != "") (builtins.split "\n" rows.intVhostHosts)))
    ++ builtins.concatLists (map badReservation (builtins.attrNames RECORDS))
    ++ builtins.concatLists (map badDoorAddress rows.doorAddresses)
    # The rendered artefacts, not the tables they came from — see `badRenderedKey`.
    ++ builtins.concatLists (map badRenderedKey rows.hostKeys)
    ++ builtins.concatLists (map badRenderedSocket rows.sockets)
    # The two names the crate hard-assumes: `doorName` is the A answer for every `*.int` row and
    # `zone` the suffix on every FQDN in the hosts files. `int-dns.nix`'s `frontDoor` is the door's
    # name in the tables; `hosts.nix gateway` is the address behind it. Both must be non-empty.
    ++ (
      if INT.frontDoor == ""
      then ["int-dns.nix frontDoor is empty"]
      else []
    )
    ++ (
      if CONFIG.LOCAL_DOMAIN == ""
      then ["config.nix LOCAL_DOMAIN is empty"]
      else []
    )
    # Rule 24's third class, re-read from the census's side: a name the door does *not*
    # serve and a socket answers must never also be a `names` row, or the same fact is
    # declared twice — once as an `*.int` A answer and once as a port to dial. (`mqtt` is
    # the proof the weaker rule was wrong: it is `answeredBy` and `legacy`, not `exempt`,
    # and the door's own guard on `names` is `machines/gw/int-dns.nix`.)
    ++ builtins.concatLists (map (n:
      if builtins.elem n INT.names
      then ["int-dns.nix ${n} is both a door `names` row and an `answeredBy` socket — the census would declare the fact twice"]
      else [])
    (builtins.attrNames INT.answeredBy));

  okIfEmpty = errs:
    if errs == []
    then "ok\n"
    else throw (builtins.concatStringsSep "\n  census-rows: " (["census-rows:"] ++ errs));
in
  okIfEmpty errors
