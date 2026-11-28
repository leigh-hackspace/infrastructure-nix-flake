# CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws.
#
# The rows `llm-hub` asks (`common/llm-hub-endpoints.nix`), checked against the two
# tables that decide whether asking is possible at all. Three entry points, one
# implementation — `just check-eval` (so the router can run it), `flake.nix`'s `checks`,
# and the module assertion in `machines/services1/services/llm-hub.nix` — which is the
# `common/radio-tables.nix` shape and its reason: a guard that runs in one place is a
# guard that is not running. Pure `builtins` for the same reason `common/check-printer-states.nix`
# is: `nix eval` must not need `<nixpkgs>` or a build to answer.
#
# What it refuses, and why each is worth an eval rather than a red card on a page:
#
#   * **a row whose host is not a `<label>.<zone>` name in `common/int-dns.nix`.** That
#     table is what the router renders into dnsmasq, so a name absent from it does not
#     resolve on the LAN and the hub's `curl` fails at DNS. On the page that is
#     indistinguishable from an engine that is down — a card with no answer either way.
#     `docs/router-and-dns.md` owns why the table, not a hosts file, is the fact.
#   * **a row the door does not serve at all.** A name in the DNS table and not in the
#     door table resolves and then answers nothing. Note what this is *not*: the three
#     Strata rows are `direct` door rows (`upstream = "http://<engine box>:8080"`), not
#     `origin` ones, and that is right — the row describes where the **door** sends the
#     request, not where the hub runs. The hub's own name, `llm.int`, is the one that must
#     be an origin row, and `machines/services1/int-dns.nix` already asserts that side
#     (rule 24: a vhost move is a guard move, and that guard is where it is).
#   * **a row whose door row does not inject the engine key.** The hub holds no LLM
#     credential — rule 31's security half, and the reason `common/llm-endpoints.nix`
#     lists URLs with no key beside them. A row without `strataBearer` does not fail
#     loudly: it 401s, which reads as an engine that has stopped answering.
#   * **a duplicate `id`, or one `baseUrl` twice.** The id joins a card to its state and
#     its page row (`crates/llm-hub/src/snapshot.rs`), so two rows with one id are one
#     card showing one of two engines; and two cards for one engine over-report what the
#     fleet can answer, which is the opposite of what an inventory is for.
#
# WHAT A PASS DOES NOT PROVE: that an endpoint is up, that it reports a model, or what
# its context window is. That is the daemon's job, on a timer, with every answer labelled
# by when it was asked (`crates/llm-hub/src/snapshot.rs`); a build that asked a socket
# would be rule 22's forbidden eval-and-build, and would also mean this file could not
# run on the router.
let
  TABLE = import ./llm-hub-endpoints.nix;
  DOOR = import ./front-door.nix {hosts = import ./hosts.nix;};
  INT = import ./int-dns.nix;
  zone = (import ./config.nix).LOCAL_DOMAIN; # "int.leighhack.org"

  rows = builtins.map (id: TABLE.endpoints.${id} // {inherit id;}) TABLE.hubOrder;

  hasSuffix = suffix: s: let
    ls = builtins.stringLength s;
    lx = builtins.stringLength suffix;
  in
    ls >= lx && builtins.substring (ls - lx) lx s == suffix;

  # The `<label>.<zone>` a row dials, out of its URL, or null when its host is not such a
  # name at all (an address, a public host, a name in another zone).
  fqdnOf = url: let
    m = builtins.match "https?://([^/]+)(/.*)?" url;
    host =
      if m == null
      then null
      else builtins.head (builtins.match "([^:]+)(:[0-9]+)?" (builtins.head m));
  in
    if host == null || !hasSuffix ".${zone}" host
    then null
    else host;

  rowProblems = row: let
    fqdn = fqdnOf row.baseUrl;
    label =
      if fqdn == null
      then null
      else builtins.head (builtins.match "([^.]+)\\..*" fqdn);
    doorRow =
      if fqdn == null
      then null
      else DOOR.names.${fqdn} or null;
    # Each later check reads `fqdn == null` first: a row with no zone-shaped host has
    # already been reported once, and falling through would ask dnsmasq about `null`.
    badDns = fqdn != null && !builtins.elem label INT.names;
    badDoor = fqdn != null && doorRow == null;
    noKey = fqdn != null && doorRow != null && !(doorRow.strataBearer or false);
  in [
    (
      if fqdn != null
      then null
      else ''
        row `${row.id}` dials `${row.baseUrl}`, whose host is not a `*.${zone}` name.
        Every hub row is a front-door LAN name, because that is what injects the engine
        key and what the LAN can reach: an address or a public host here is a row the
        router's DNS table has never heard of.
      ''
    )
    (
      if !badDns
      then null
      else ''
        row `${row.id}` dials `${fqdn}`, which is not a label in common/int-dns.nix.
        The router will not answer that name on the LAN, so this card can never show an
        engine — it is a card about DNS, wearing a card's clothes.
      ''
    )
    (
      if !badDoor
      then null
      else ''
        row `${row.id}` dials `${fqdn}`, and common/front-door.nix serves no such name.
        It resolves (the DNS table says so) and then answers nothing: the move is one
        row in the door table, plus the `upstream` that names the box if the app lives
        elsewhere — docs/router-front-door-migration.md.
      ''
    )
    (
      if !noKey
      then null
      else ''
        row `${row.id}` dials `${fqdn}`, whose door row does not inject the engine key
        (`strataBearer = true`). `llm-hub` holds no LLM credential of its own
        (AGENTS.md rule 31), so every endpoint it asks must be a name the door
        authorises on the LAN's behalf — otherwise the card reads as an engine that has
        stopped answering when it is really a 401.
      ''
    )
  ];

  dupProblems = let
    ids = builtins.map (row: row.id) rows;
    urls = builtins.map (row: row.baseUrl) rows;
    dupes = builtins.filter (x: builtins.length (builtins.filter (y: y == x) ids) > 1) ids;
    dupeUrls = builtins.filter (x: builtins.length (builtins.filter (y: y == x) urls) > 1) urls;
  in [
    (
      if dupes == []
      then null
      else ''
        duplicate hub ids: ${builtins.toJSON dupes}. The id joins a card to its state
        and its page row, so two rows with one id are one card showing one of two
        engines — and merging cards is the mistake this hub exists to prevent: the same
        model id legitimately answers on two endpoints at different context windows
        (measured 2026-11-28: 262144 on services2, 131072 on services3).
      ''
    )
    (
      if dupeUrls == []
      then null
      else ''
        the same endpoint listed twice: ${builtins.toJSON dupeUrls}. Two cards for one
        engine is a page that over-reports what the fleet can answer.
      ''
    )
  ];

  problems = builtins.filter (p: p != null) ((builtins.concatLists (map rowProblems rows)) ++ dupProblems);
in
  if problems == []
  then "ok\n"
  else
    builtins.throw (''
        check-llm-hub-endpoints: common/llm-hub-endpoints.nix disagrees with the tables
        that make asking possible:
      ''
      + builtins.concatStringsSep "\n" (map (p: "\n - ${p}") problems)
      + "\n")
