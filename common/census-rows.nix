# HELPER — a function modules call; not a module (defines no options) and not a table
# (it decides nothing about the network, it *translates*).
#
# The flake's DATA tables turned into the one JSON document `crates/census` reads.
#
# Why a file rather than a `let` inside `machines/services4/census.nix`: two consumers
# must agree on it byte for byte — the module that renders it into a store path, and
# `./check-census-rows.nix`, which refuses a document that cannot support a verdict.
# That is the same reason `../machines/gw/lib/network-tables.nix` exists for dnsmasq and
# nftables (its header states it: "a VLAN tag spelled one way in dnsmasq's conf and
# another way in nftables' rules is a device that gets an address and no routing"), and
# it is why the row set is *derived* here rather than written out per consumer.
#
# What each half of the document is, and which table owns it:
#
#   * `recordsHosts` / `intVhostHosts` — the **declared** side, and not this file's
#     reading of the tables: `network-tables.nix` renders the two `addn-hosts` files
#     `machines/gw/dns.nix` starts dnsmasq with. So the census compares the router's own
#     words against the router's own answers, and a red `dns/a/…` row means the box
#     answering DNS is not running the evaluation this box was built from
#     (AGENTS.md rule 20's divergence, seen from a client) rather than that two hand
#     copies of a table drifted.
#   * `doorAddresses` — same derivation, so an `*.int` name's expected A answer is the
#     door's address as the router computes it. `common/int-dns.nix` explicitly refuses
#     to spell those addresses out; this file does not either.
#   * `networks` — `localPrefixes`, the one list that says what counts as inside the
#     network. It is the census's blast radius: `rows.rs::may_dial` refuses to build a
#     job for an address outside it, which is what lets the units carry
#     `IPAddressDeny=any` and mean it. `network-status` reads the same list for the same
#     reason (`../machines/gw/network-status.nix`).
#   * `sockets[].port` — the **only number here that is not in a shared table**, because
#     no shared table carries a port for a name. `defaultSockets` below owns it, and
#     `crates/census/src/rows.rs::load` refuses a socket whose name `int-dns.nix` does
#     not list in `answeredBy`, so the port cannot float free of the row it qualifies.
#   * `hostKeys[]` — `common/ssh-known-hosts.nix`, split into `keyType` + `blob`. Only
#     rows naming exactly one host are emitted: a row naming several (GitHub's published
#     list) has no single address to scan, and the census dials addresses, never names.
#   * `reservations[]`, `doorRows[]` — the two tables whose rows are keyed by name,
#     emitted in name order (`builtins.attrValues` of a `mapAttrs` is attribute order,
#     which is sorted, so the job list the crate builds from them is deterministic).
let
  TABLES = import ../machines/gw/lib/network-tables.nix;

  # The port each `answeredBy` name's socket is dialled on. One pair per name, and the
  # reason it lives here is the reason `common/int-dns.nix` cannot carry it: that table's
  # own header says the caller dials "a **socket** on that box, not HTTP", and a socket
  # needs a port — but the table is guarded as *exactly* the names the door does not
  # serve, so adding a field no consumer needs would be a new fact to guard.
  defaultSockets = {
    mqtt = 1883;
  };

  # `ssh-ed25519 AAAAC3…` → the two fields `ssh-keyscan -t` and the comparison need.
  #
  # The filter is `builtins.isString`, **not** `s != ""`: `builtins.split` interleaves its
  # separators as `[]` elements, and `[] != ""` is true, so the emptiness filter kept the
  # separator and `blob` rendered as a JSON list — which `rows.rs::parse_host_keys` then
  # refused, i.e. every host-key row on a real box. The rendered artefact is asserted in
  # `common/check-census-rows.nix` for exactly this reason.
  splitKey = publicKey: let
    parts = builtins.filter builtins.isString (builtins.split " " publicKey);
  in {
    keyType = builtins.head parts;
    blob = builtins.elemAt parts 1;
  };

  # A row's default ACL, as `common/front-door.nix` states it: "lan" for `*.int`, and
  # every name the census asks about is `*.int` (`common/int-dns.nix`'s `names`).
  defaultAcl = "lan";

  # HELPER — one definition, used by the renderer below *and* by
  # `common/check-census-rows.nix`, which imports it back rather than keeping a second
  # copy (AGENTS.md rule 31's reasoning applies to a guard and its subject too).
  #
  # A string is an address if nothing but address characters survive: plain `builtins`
  # has no regex, so both lists are written out and every character an address may hold
  # is replaced with "". The shape *is* the check — `lib.strings.isIPv4*` is not available
  # here and a hand-rolled parse would be a second thing to trust.
  #
  # This is deliberately *not* a claim that the address is sensible or reachable: it
  # separates "a literal address" from "a hostname", which is the distinction a row that
  # the census dials has to get right (`crates/census/README.md`: it dials addresses,
  # never a name, because a probe that resolves the name it is checking has started a
  # loop).
  addressChars = ["0" "1" "2" "3" "4" "5" "6" "7" "8" "9" "." ":" "a" "b" "c" "d" "e" "f" "A" "B" "C" "D" "E" "F"];
  # `builtins.replicate` is `lib`, and `replaceStrings` needs one replacement per needle.
  addressBlanks = ["" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" "" ""];
  isAddress = s:
    s != "" && builtins.replaceStrings addressChars addressBlanks s == "";

  ## The labels in `keys` whose row names exactly one **address**.
  ##
  ## `common/ssh-known-hosts.nix` keys rows as `<machine>-<keytype>` with `hostNames =
  ## [HOSTS.<machine>]`, so every machine row is single-named and emitted; GitHub's rows
  ## name the hostnames it publishes (`github.com`), which have no single address to scan
  ## and are skipped — the census dials addresses inside `networks`, never a name (see
  ## `crates/census/README.md`, "What it cannot prove").
  ##
  ## Requiring an address and not merely *one* name is the whole point: `github-com-*`
  ## has exactly one `hostName`, so a length-only filter emitted it and the row carried
  ## `address = "github.com"` — a name in the field the probe dials. `countChar`/`isAddress`
  ## are the same helpers `common/check-census-rows.nix` asserts with.
  oneHostName = labels: keys:
    builtins.filter (l:
      builtins.length keys.${l}.hostNames == 1 && isAddress (builtins.head keys.${l}.hostNames))
    labels;
in {
  inherit defaultSockets TABLES isAddress;

  ## The whole document.
  ##
  ## `zone` is `CONFIG.LOCAL_DOMAIN` — the suffix on every FQDN in the two hosts files,
  ## which `machines/gw/dns.nix` says is decided in one place. A table that spelled it
  ## out per name would be two facts about one name (its own header's words).
  rows = {
    hosts,
    records,
    vlans,
    int,
    door,
    keys,
    zone,
    sockets ? {},
  }: {
    inherit zone;
    dns = hosts.router;
    doorName = int.frontDoor;
    doorAddresses = TABLES.doorAddresses records hosts vlans int.frontDoor;
    networks = TABLES.localPrefixes vlans;

    # The router's own `addn-hosts` files, as text: `<addr> <fqdn> [alias]` per line.
    recordsHosts = TABLES.recordsHosts zone records;
    intVhostHosts = TABLES.intHosts zone records hosts vlans int;

    reservations = builtins.map (name: {
      inherit name;
      vlan = records.${name}.vlan;
      ipv4 = records.${name}.ipv4;
      ipv6 = records.${name}.ipv6 or [];
    }) (builtins.attrNames records);

    # Every name `int-dns.nix` says the door answers, with the door's own row beside
    # it. `check-census-rows.nix` refuses the disagreement this line would otherwise
    # silently paper over (`door.${fqdn}` throwing is the loud version of the same
    # fact, and the check names the label).
    doorRows =
      builtins.map (label: let
        fqdn = "${label}.${zone}";
        row = door.names.${fqdn};
      in {
        inherit fqdn;
        acl = row.acl or defaultAcl;
        sso = row.sso or false;
        anubis = row.anubis or false;
        upstream =
          if row ? page
          then "local"
          else row.upstream or "";
      })
      int.names;

    hostKeys = builtins.map (label:
      {
        inherit label;
        address = builtins.head keys.${label}.hostNames;
      }
      // splitKey keys.${label}.publicKey) (oneHostName (builtins.attrNames keys) keys);

    sockets = builtins.map (name: {
      fqdn = "${name}.${zone}";
      address = hosts.${int.answeredBy.${name}.via};
      port = (defaultSockets // sockets).${name};
    }) (builtins.attrNames (defaultSockets // sockets));
  };
}
