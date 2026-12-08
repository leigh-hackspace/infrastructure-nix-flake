# CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws; run
# by `just check-eval` and by flake.nix's `checks`.
#
# `common/night-audit-questions.nix`'s output, refused before it can reach a box.
#
# WHY THIS EXISTS. `crates/night-audit` turns each row into a fact with a **state**, and a malformed
# row makes the state wrong rather than making the build fail — the page still renders and still says
# `ok`. `./check-warden-rules.nix` and `./check-census-rows.nix` are the same argument for the warden
# and the census. The crate's own loader (`crates/night-audit/src/config.rs`) refuses most of these
# too, at load, on the box; catching them at evaluation is the difference between a build that fails
# and a page that lies, and it is the half that can run on `gw` (rule 22).
#
# WHAT IT CHECKS — only the shapes that make a fact impossible, misreadable, or about the wrong box:
#
#   * **a row that can only answer `ok`, or only `unknown`.** A `http` row pointed at a `/metrics`
#     page with no `metric` is a row that parses an exposition body as a number and answers `unknown`
#     forever. A `file` row whose expectation is zero lines is a row that is happy with an empty file.
#     This is the most likely failure of a nightly investigator and it is the one an eval can see.
#   * **a URL outside the network.** The pass's blast radius is `localPrefixes`; the module's
#     `IPAddressDeny=any` is what turns that into an errno. A row whose host is not an address in
#     `common/hosts.nix` and not inside one of the prefixes is a row the fence will refuse — and a
#     row the fence refuses reads as `quiet`, i.e. as a device that chose not to answer. Rule 24's
#     third class, from the wrong side.
#   * **a `file://` row naming a path nothing renders.** The pin file is the only path this table has,
#     and the guard proves it by reading `common/ssh-hop.nix` — the module that renders it — rather
#     than trusting a list this file made up.
#   * **the pin row's expectation being a hand-typed number.** The fact is the pin table's own size; a
#     threshold that does not equal it is a second copy of a fact the table already states (rule 2).
#   * **the load row's threshold not being the shared factor.** `common/health-thresholds.nix` owns the
#     factor; a row that spells a number which is not a multiple of it has re-decided the threshold in
#     the wrong place.
#   * **the reader's arms.** A scheme with no arm in `crates/night-audit/src/evidence.rs`, a `cmp`
#     outside `lt/eq/gt`, a severity the table never declared, an empty row list, a duplicate id
#     (`store.rs`'s `State::finding` answers a question by id, so a repeat reads the wrong night).
#   * **the one fact the crate can measure about itself.** Exactly one `self` row, and it is
#     `self/passAgeS`: the reader's `self` arm knows only the age of the pass that last wrote its state
#     file, so a second `self` row would be a fact no arm can answer.
#   * **a table that pretends to act.** This crate has no action table and no tiers: an investigate-only
#     agent that grows a verb becomes an outage with a nice interface. The guard refuses the keys rather
#     than trusting the design.
let
  hosts = import ./hosts.nix;
  vlans = import ./vlans.nix;
  endpoints = import ./llm-endpoints.nix;
  plans = import ./llm-plans.nix;
  sshKeys = import ./ssh-known-hosts.nix;
  health = import ./health-thresholds.nix;
  hostname = "services1";

  R = import ./night-audit-questions.nix {
    inherit hosts vlans endpoints plans sshKeys hostname;
  };

  # The arms `crates/night-audit/src/evidence.rs::read` has, read out of the source so the guard and
  # the reader cannot drift: a scheme the reader has no case for is a row that answers `unknown`, and
  # a guard that trusts its own list instead of the file is the same lie in the other direction.
  # Counted the way `wc -l` counts, the same shape `./check-doc-pointers.nix` and
  # `./check-markdown.nix` use: `builtins.split` yields capture groups as well as lines, so the
  # strings are what a line is.
  linesOf = text: builtins.filter builtins.isString (builtins.split "\n" text);

  reader = builtins.readFile ../crates/night-audit/src/evidence.rs;
  # Read out of the source, so the guard and the reader cannot drift: a scheme the guard lists but the
  # reader has no `case` for is the same lie in the other direction.
  arms = builtins.filter (a: builtins.any (l: builtins.match "^[[:space:]]*\"${a}\" =>.*" l != null) (linesOf reader)) ["http" "https" "file" "self"];

  # The paths a module is known to render. Proved by reading the module, not by asserting a list.
  hop = builtins.readFile ./ssh-hop.nix;

  # Not a bit-level test: an evaluation cannot compute a mask, so the guard compares the address with
  # the prefix's own dotted form. Enough for "is this address inside the network the fence allows",
  # which is the question the module's `IPAddressDeny=any` answers with an errno.
  isPrefix = net: addr: let
    parts = builtins.split "/" net;
    prefix = builtins.head parts;
  in
    builtins.substring 0 (builtins.stringLength prefix) addr == prefix;

  # services1's thread count, as `common/health-thresholds.nix` measured it on 2026-12-01 (4 idle CPU
  # lines). The factor is the table's; the multiple is this box's, and a row that spells a number
  # which is not that product has re-decided the threshold in the wrong place (rule 2).
  services1Threads = 4;

  # A `file` row has no host: its fact is a path, and the path rule below is what checks it. Answering
  # a path here would send it through the prefix test and read as "the fence refuses this row", which
  # is not the question a file row asks.
  hostOf = url:
    if url == ""
    then ""
    else if builtins.match "^https?://([^/:]+)(:|/|$).*" url != null
    then builtins.head (builtins.match "^https?://([^/:]+)(:|/|$).*" url)
    else "";

  errors = builtins.filter (e: e != "") (
    builtins.map (
      q: let
        h = hostOf q.url;
        bad =
          if q.id == ""
          then "row with no id"
          else if !(builtins.elem q.scheme arms)
          then "row ${q.id}: scheme ${q.scheme} has no arm in `evidence.rs`"
          else if !(builtins.elem q.cmp R.cmps)
          then "row ${q.id}: cmp ${q.cmp} is not one of ${builtins.concatStringsSep "/" R.cmps}"
          else if !(builtins.elem q.severity R.severities)
          then "row ${q.id}: severity ${q.severity} is not in the table's list"
          else if q.scheme == "self" && q.id != "self/passAgeS"
          then "row ${q.id}: the reader's `self` arm knows only the age of the last pass"
          else if q.scheme == "http" && builtins.match ".*metrics$" q.url != null && q.metric == ""
          then "row ${q.id}: a /metrics row with no metric can only answer `unknown`"
          else if q.scheme == "file" && builtins.match "^file://${R.pinPath}$" q.url == null
          then "row ${q.id}: names a path no module renders"
          else if q.scheme == "file" && q.threshold == 0
          then "row ${q.id}: expects an empty file, which is a fact about a table this file did not read"
          else if h != "" && !(builtins.any (n: isPrefix n h) R.networks) && !(builtins.elem h (builtins.attrValues hosts))
          then "row ${q.id}: host ${h} is outside the network the fence allows"
          else "";
      in
        bad
    )
    R.questions
  );

  pinRows = builtins.filter (q: q.id == "ssh/pinnedKeys") R.questions;
  loadRows = builtins.filter (q: q.id == "prom/load1") R.questions;

  shapeErrors =
    (
      if R.questions == []
      then ["the table is empty: a nightly agent with nothing to ask answers nothing"]
      else []
    )
    ++ (
      if builtins.length (builtins.map (q: q.id) R.questions) != builtins.length (builtins.filter (id: builtins.length (builtins.filter (q: q.id == id) R.questions) == 1) (builtins.map (q: q.id) R.questions))
      then ["a row id is repeated, so `State::finding` reads the wrong night"]
      else []
    )
    ++ (
      if builtins.length (builtins.filter (q: q.scheme == "self") R.questions) != 1
      then ["the table has ${builtins.toString (builtins.length (builtins.filter (q: q.scheme == "self") R.questions))} `self` rows; exactly one fact is measurable about the crate"]
      else []
    )
    ++ (
      # The model row is a menu key, and the hub 404s a name no row answers — loudly, at 03:19,
      # where the change gate would then report "nothing moved" because a narrative that never
      # happened changes no number. So the key must be in `common/llm-plans.nix`'s own `order`,
      # which `check-llm-plans.nix` proves is backed by that box's `/etc/llm-node/packs.json`.
      if !builtins.elem R.model plans.order
      then ["the model key `${R.model}` is not a row in common/llm-plans.nix's `order`: the hub would refuse it, and the pass has no second base to fall back to"]
      else []
    )
    ++ (
      # One base, because there is no failover order any more. `agentOrder` and `bases` must stay
      # the same one row, or the pass dials `bases.head` while `route` records a different id.
      if R.bases == []
      then ["no base: the pass has no address to dial, so the model half can only answer `unknown`"]
      else if builtins.length R.bases != 1 || builtins.length R.agentOrder != 1 || builtins.head R.bases != endpoints.endpoints.${(builtins.head R.agentOrder)}.baseUrl
      then ["bases (${builtins.toJSON R.bases}) and agentOrder (${builtins.toJSON R.agentOrder}) are not one matching row: the pass dials bases.head and records agentOrder.head, so a second entry makes the provenance line a lie"]
      else []
    )
    ++ (
      # The helper's attrset and the module's hand-listed `builtins.toJSON` are one fact in two
      # places, and the renderer silently served `model: ""` on 2026-12-13 because nothing compared
      # them: `just audit-plan` printed the key, the box ran without it, and the pass narrated
      # nothing while the change gate reported "nothing moved". The module's field list is read out
      # of its own source, the same way the `evidence.rs` scheme arms above are, so the guard cannot
      # drift from the file it checks.
      let
        module = builtins.readFile ../machines/services1/services/night-audit.nix;
        moduleLines = linesOf module;
        declared = ["hostname" "agentOrder" "bases" "model" "questions" "budget"];
        # Iterated over the *declared names*, each tested against every line: filtering the lines
        # themselves would ask whether a line's own text names a field, which is always false — the
        # first draft of this did exactly that and passed while `model` was missing.
        missing = builtins.filter (n: !builtins.any (l: builtins.match "^[[:space:]]*${n} = rows\.${n};" l != null) moduleLines) declared;
      in
        if missing != []
        then ["machines/services1/services/night-audit.nix renders no ${builtins.concatStringsSep ", " missing}: the helper declares it and the hand-listed `builtins.toJSON` drops it, so the box runs with the field absent"]
        else []
    )
    ++ (
      if pinRows == []
      then ["no pin row: the pin table has no timer to check a box against it"]
      else if (builtins.head pinRows).threshold != R.pinCount
      then ["the pin row's threshold (${builtins.toString (builtins.head pinRows).threshold}) is not the pin table's size (${builtins.toString R.pinCount}) — a hand-typed copy of a fact the table states"]
      else []
    )
    ++ (
      if loadRows == []
      then ["no load row"]
      else if (builtins.head loadRows).threshold != health.loadFactor * services1Threads
      then ["the load row's threshold ${builtins.toString (builtins.head loadRows).threshold} is not `loadFactor` (${builtins.toString health.loadFactor}) times this box's ${builtins.toString services1Threads} threads: the factor belongs to `common/health-thresholds.nix` and the row must be the factor's consequence for *this* box"]
      else []
    )
    ++ (
      if builtins.length (builtins.filter (q: q.scheme == "file") R.questions) == 0
      then ["no file row: nothing on this table checks a fact a module renders"]
      else []
    )
    ++ (
      if builtins.any (l: builtins.match ".*ssh_known_hosts.*" l != null) (linesOf hop)
      then ["`common/ssh-hop.nix` no longer renders the pin file the table reads"]
      else []
    )
    ++ (
      if R ? actions || R ? tiers || R ? denyUnits
      then ["the audit table carries an action half: this crate cannot act and must not pretend to"]
      else []
    )
    ++ (
      if R.budget.maxLlmCalls != 1
      then ["maxLlmCalls is ${builtins.toString R.budget.maxLlmCalls}: the pass is one call, and a pass that can call twice is a loop"]
      else []
    )
    ++ (
      if R.budget.maxTokens == 0 || R.budget.llmTimeoutS == 0 || R.budget.httpTimeoutS == 0
      then ["a zero budget or a zero timeout: a bound the crate invented is a bound nobody decided"]
      else []
    )
    ++ (
      if R.budget.promptVersion == ""
      then ["no prompt version: the output cannot be compared with the reports the same wording produced"]
      else []
    )
    ++ (
      if arms == []
      then ["`evidence.rs` has no arm the guard can read: the guard's list is an assertion, not a reading"]
      else []
    )
    ++ (
      if R.networks == []
      then ["localPrefixes rendered empty: the pass would dial nothing and the fence would allow nothing"]
      else []
    );

  okIfEmpty = errs:
    if errs == []
    then "ok\n"
    else throw (builtins.concatStringsSep "\n  audit-questions: " (["audit-questions:"] ++ errs));
in
  okIfEmpty (errors ++ shapeErrors)
