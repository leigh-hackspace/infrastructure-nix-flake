/*
CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws; run by
`just check-eval` and by flake.nix's `checks`.

The cross-crate argument-count guard: every call to a `common-rs` helper in every native workspace
member must pass the number of arguments that helper's own declaration takes.

    nix eval --impure --raw -f common/check-crate-apis.nix

WHY THIS EXISTS, and why an evaluation. `crates/night-warden` was written against `common-rs` APIs it
could not compile against — there is no `cargo` on `gw` and rule 22 refuses a build there — so its
call sites were audited by hand. The audit found the real ones: `state.counts()` called on a `Json`
where `counts` is a `State` method, `j.as_u64()` assigned to a plain `u64`, `Response::ok()` given an
argument, `value_of(j.as_u64())` where the parameter was `Option<u64>`. Each is a compile error on
`aibox`, and each is invisible to every gate this box can run: the type mismatch is *why* the count is
wrong, and the count is visible in the text.

That is the same trade `check-census-rows.nix` and `check-doc-pointers.nix` make and for the same
reason (rule 22): a binary must be compiled before it can check anything, the one thing these recipes
promise never to do, so a finding here costs nobody a build and the router can run it. If the rules
outgrow `builtins.match`, the binary is still the right call, as `just docs-lint`.

WHAT IT CHECKS. For each `common-rs/<lib>`, `src/lib.rs` declares `pub fn name(a, b, c)`; the arity is
the number of top-level commas in the parameter list plus one, counting a `&self` receiver. Then every
native member's files under `src/` are scanned for `alias::name(...)` — where `alias` is resolved from
that file's own `use common_json as json;` line, never assumed — and the argument count of the call is
compared with every declaration of that name. A call whose count matches no declaration is a finding,
with `file:line`.

WHAT IT CANNOT CHECK — know this before trusting a green run:

  * **Types, only counts.** `j.as_u64()` into a plain `u64` is a *type* error with the right count;
    this cannot see it. Neither can it see a wrong order, a wrong unit, or a method called on the
    wrong receiver (`state.counts()` on a `Json` — `counts` exists, with that arity, on `State`). It
    catches the arity class, which is the one the text can prove, and it is a substitute for `cargo
    check`, not a replacement for it.
  * **Single-line declarations and single-line calls only.** `pub fn request(` in `common-http`
    spreads its parameters over eight lines, and a call may too. The split joins nothing, so those
    declarations contribute no arity and those calls are skipped rather than guessed — a skipped call
    is a false negative, which is why this list says so. Multi-line declarations are counted as the
    header line's opening paren with no arguments only when the closing paren is on the same line; a
    declaration whose paren is unclosed on its line is skipped, not parsed as zero.
  * **`impl Trait<A, B>` and `(String, Json)` are not commas-at-top-level** — the split tracks `<>`,
    `()`, `[]` and `{}`, so those nested commas do not inflate a count. `-> Result<T, E>` is after the
    return type, which the split stops at.
  * **`pub fn` in an `impl` block and a free `pub fn` are one arity table per crate.** Two `pub fn
    get` in one crate (a free `http::get` and `Json::get`) merge into one set of allowed counts, which
    is *permissive*: a call matching either declaration passes. That is deliberate — the alternative
    is tracking which `impl` each declaration sits in, a real parser, and a build.
  * A helper in a submodule (`http::stream::read`) is not covered; only `src/lib.rs` is read.
  * A crate with no `src/` (the wasm SPAs, `common-rs/ui`) is not scanned; only native members listed
    in `crates/Cargo.toml`'s `members` are.
*/
let
  root = ../.;

  read = path: builtins.readFile path;

  # `split` interleaves its separators as `[]` elements, and `[] != ""` is *true* — so the emptiness
  # filter must be `isString`, not `!= ""`. This is the exact trap `common/census-rows.nix`'s header
  # records (`splitKey` kept the separator and rendered `blob` as a list); the same rule applies here.
  linesOf = text: builtins.filter builtins.isString (builtins.split "\n" text);

  # Every native workspace member: `crates/Cargo.toml`'s `members` list, minus `common-rs/*`. The
  # list is the authority for what is a program (rule 31's shape — one declaration, read here), and
  # the SPAs and `common-rs/ui` drop out with it rather than being excluded by name.
  workspaceText = read ./../crates/Cargo.toml;
  memberLines = builtins.filter (l: builtins.match ''[[:space:]]*"([^"]*)".*'' l != null) (linesOf workspaceText);
  allMembers = builtins.concatMap (l: builtins.match ''[[:space:]]*"([^"]*)".*'' l) memberLines;
  # A member is a native program when its `members` entry contains no `/`. `splitVersion` does **not**
  # split on `/` — `splitVersion "common-rs/json" == ["common" "rs/json"]` and `splitVersion "a/b" ==
  # ["a/b"]` (measured), so `elem "/"` never matches and the slash must be matched on the raw string.
  hasSlash = m: builtins.match ".*/.*" m != null;
  members = builtins.filter (m: !hasSlash m) allMembers;
  # `common-rs/` is 10 characters, so the prefix test is `substring 0 10` — an 11 would demand the
  # first character of the crate name and match nothing (measured: `substring 0 11 "common-rs/json"`
  # is `common-rs/j`, never `== "common-rs/"`).
  libDirs = builtins.filter (m: builtins.substring 0 10 m == "common-rs/" && builtins.pathExists (root + "/crates/${m}/src/lib.rs")) allMembers;
  # Bare crate name (`common-rs/json` -> `json`), the key the arity table and a caller's
  # `common_<name>` alias use.
  libNames = builtins.map (m: builtins.substring 10 (builtins.stringLength m - 10) m) libDirs;

  # The shared crates are the `common-rs/<name>` entries above; `libDirs` keys the arity table, and
  # the alias every caller spells (`common_json as json`) is resolved per file below.

  # --- the arity table -----------------------------------------------------------
  #
  # A top-level comma count with `<>`, `()`, `[]` and `{}` tracked, so `impl IntoIterator<Item =
  # Json>` and `object(pairs: impl IntoIterator<Item = (String, Json)>)` count as ONE argument. The
  # split stops at the parameter list's closing paren, so `-> Result<Json, String>` after it never
  # contributes.
  splitTop = s: let
    chars = builtins.stringLength s;
    go = i: depth: count: acc: let
      c = builtins.substring i 1 s;
      opens = builtins.elem c ["(" "[" "{" "<"];
      closes = builtins.elem c [")" "]" "}" ">"];
      nextDepth =
        depth
        + (
          if opens
          then 1
          else if closes
          then -1
          else 0
        );
      nextCount =
        count
        + (
          if c == "," && depth == 0
          then 1
          else 0
        );
    in
      if i >= chars
      then {
        depth = nextDepth;
        count = nextCount;
      }
      else go (i + 1) nextDepth nextCount acc;
  in
    go 0 0 0 [];

  # `pub fn name(<params>)` on one line, as `{ name; arity }`. A declaration whose opening paren is
  # never closed on that line (`pub fn request(`) is skipped — see the header. An *empty* parameter
  # list is arity 0, not 1: `splitTop ""` yields 0 commas and `+1` would claim one argument, which
  # would reject the legitimate zero-argument `json::null()` and `ctime::now_unix()` (measured:
  # `splitTop "" == 0`). A `&self` receiver is a parameter, so `as_str(&self)` is arity 1 and a
  # method call passes 0 — the guard below accepts both `{arity - 1, arity}`.
  declArity = params:
    if builtins.stringLength params == 0
    then 0
    else (splitTop params).count + 1;
  decls = file:
    builtins.concatMap (l: let
      m = builtins.match ''[[:space:]]*pub[[:space:]]+fn[[:space:]]+([a-zA-Z_][a-zA-Z_0-9]*)\(([^)]*)\).*'' l;
    in
      if m == null
      then []
      else [
        {
          name = builtins.head m;
          arity = declArity (builtins.elemAt m 1);
        }
      ])
    (linesOf (read file));

  # A table: lib name -> { fn name -> [arity ...] }. A `&self` receiver is the first parameter, so it
  # is counted; a method called as `x.f()` passes zero arguments and a free `f(a)` passes one, and the
  # guard accepts either by allowing both counts for the same name.
  arities = builtins.listToAttrs (builtins.map (
      n: {
        name = n;
        value =
          builtins.foldl'
          (acc: d: acc // {"${d.name}" = (acc."${d.name}" or []) ++ [d.arity];})
          {}
          (decls (root + "/crates/common-rs/${n}/src/lib.rs"));
      }
    )
    libNames);

  # --- the call sites ------------------------------------------------------------
  #
  # `use common_json as json;` — so a `json::string(...)` call resolves to `common_json`, and an
  # assumed alias would miss every call in a crate that renames it.
  # `use common_json as json;`, `use common_json;`, and the brace-grouped
  # `use common_json::{self as json, Json};` — the last is the crate's dominant form (measured in
  # `store.rs`), and a regex that missed it left `aliases."json"` null so every `json::` call in the
  # file was silently skipped. `self` names the crate itself; `Json` (no `common_` prefix) is not a
  # shared-crate alias. Only the `self`/`self as x` item binds an alias; the other braces are types.
  aliasMap = text: let
    go = acc: lines:
      if lines == []
      then acc
      else let
        l = builtins.head lines;
        # `use common_json::{self as json, …}` / `use common_json::{self, …}`. Group 1 is the crate
        # name (`json`), group 3 the `self as x` alias if present (else the name is the crate). ERE
        # has no `(?:…)`, so the optional `as x` is a capturing group tested for null below.
        mb = builtins.match ''[[:space:]]*use[[:space:]]+common_([a-z_0-9]+)::\{[[:space:]]*self([[:space:]]+as[[:space:]]+([a-z_0-9]+))?[[:space:]]*[,}].*'' l;
        # `use common_json as json;` (single item, renamed).
        m = builtins.match ''[[:space:]]*use[[:space:]]+common_([a-z_0-9]+)[[:space:]]+as[[:space:]]+([a-z_0-9]+)[[:space:]]*;.*'' l;
        # `use common_json;` (single item, default alias = the crate name).
        m2 = builtins.match ''[[:space:]]*use[[:space:]]+common_([a-z_0-9]+)[[:space:]]*;.*'' l;
        acc' =
          if mb != null
          then let
            crate = builtins.head mb;
            own = builtins.elemAt mb 2;
          in
            acc
            // {
              "${
                if own == null
                then crate
                else own
              }" =
                crate;
            }
          else if m != null
          then acc // {"${builtins.elemAt m 1}" = builtins.head m;}
          else if m2 != null
          then acc // {"${builtins.head m2}" = builtins.head m2;}
          else acc;
      in
        go acc' (builtins.tail lines);
  in
    go {} (linesOf text);

  # --- the call sites ------------------------------------------------------------
  #
  # `alias::name(` on one line, with the argument text up to the first `)`. A line whose `(` has no
  # closing `)` after it (a call spread over lines, or an argument containing `)`) is skipped, not
  # guessed — see the header's "single-line only" caveat. `splitTop` then counts the top-level commas,
  # so `object(vec![(a, b), (c, d)])` is 1 argument even though `vec![…]` holds commas and brackets.
  callSites = file: text: let
    aliases = aliasMap text;
    ls = linesOf text;
    numbered = builtins.genList (i: {
      line = i + 1;
      text = builtins.elemAt ls i;
    }) (builtins.length ls);
    # From the character *after* an opening `(`, walk to its matching `)` (tracking `()[]{}`, as
    # `splitTop` does for a declaration) and count the top-level commas. This is what a regex cannot
    # do: `json::string(x.clone(), "y")` has a `)` inside `clone()`, so `[^)]*` would stop there and
    # the whole call would fail to match and be silently skipped (measured — a planted 2-argument
    # `json::string(…, …)` returned `ok` until the args were scanned by depth, not by regex).
    scanArgs = s: i: depth: count: lastQuote: escape: let
      len = builtins.stringLength s;
      c = builtins.substring i 1 s;
      opens = builtins.elem c ["(" "[" "{" "<"];
      closes = builtins.elem c [")" "]" "}" ">"];
      # `escape` is the *backslash* state (was the previous char a `\`); `lastQuote` is the
      # *string* state. Conflating them — `escape' = ... else isQuote` — fed quote state into the
      # escape flag, so a string's closing `"` was read as an escape and the call's first `)` at
      # depth 0 was skipped, miscounting `pg::col("id")` as 2 arguments (measured: `end` landed on
      # the line's trailing `)` at index 17, not the real one at 4).
      isQuote = c == "\"" && !escape;
      escape' =
        if escape
        then false
        else c == "\\";
      depth' =
        if escape || lastQuote
        then depth
        else
          depth
          + (
            if opens
            then 1
            else if closes
            then -1
            else 0
          );
      count' =
        if escape || lastQuote
        then count
        else
          count
          + (
            if c == "," && depth == 0
            then 1
            else 0
          );
      lastQuote' =
        if escape
        then lastQuote
        else if isQuote
        then !lastQuote
        else lastQuote;
    in
      if i >= len
      then {
        incomplete = true;
        count = count';
        depth = depth';
      }
      else if c == ")" && depth == 0 && !escape && !lastQuote
      then {
        incomplete = false;
        count = count';
        end = i;
      }
      else scanArgs s (i + 1) depth' count' lastQuote' escape';
    one = e: let
      # Only the `alias::name(` head is matched by regex; the arguments are scanned by depth above.
      # POSIX ERE has no `\b`, so the alias is captured as the maximal `[a-z_]` run that follows a
      # non-identifier char (measured: a bare `.*` prefix greedily stole `jso` from `json`, yielding
      # alias `n`). `alias` must be one this file's `use` lines named and `name` a function that
      # crate declares, so a local `foo::bar` in the member itself is not a shared-helper call.
      m = builtins.match ''.*[^a-zA-Z0-9_]([a-z_][a-z_0-9]*)::([a-z_][a-z_0-9]*)[(](.*)'' e.text;
    in
      if m == null
      then []
      else let
        alias = builtins.head m;
        fn = builtins.elemAt m 1;
        rest = builtins.elemAt m 2;
        lib = aliases."${alias}" or null;
        table = arities."${lib}" or {};
        allowed = table."${fn}" or null;
        # `lib == null` (an unknown alias) or `allowed == null` (that crate declares no such `pub
        # fn` — so this is not a shared helper the guard owns) are both skipped.
        scanned = scanArgs rest 0 0 0 false false;
      in
        # `scanned.incomplete` (the `(` never closes on this line — a call spread over lines) is
        # skipped, not guessed: the header's "single-line only" caveat, stated as code.
        if lib == null || allowed == null || scanned.incomplete
        then []
        else let
          # Same rule as a declaration's `declArity`: an argument list is *commas + 1*, and an
          # empty one is 0 — comparing the raw comma count to a declaration's `count + 1` is
          # what let a 2-argument call (1 comma) slip past as arity 1 (measured: a planted
          # `json::string(x.clone(), "y")` returned `ok` until the call side added +1 too).
          # `emptyArgs` tests the text before `)` is all whitespace via `match` — `filter` needs
          # a list and `stringToCharacters` is not in this Nix.
          head = builtins.substring 0 scanned.end rest;
          emptyArgs = builtins.match ''[[:space:]]*'' head != null;
          count =
            if emptyArgs
            then 0
            else scanned.count + 1;
          # A method's `&self` is a declared parameter, so `x.f()` passes 0 and a free `f(a)`
          # passes 1; accept `count` against any declared arity or that arity minus the receiver.
          ok = builtins.any (a: count == a || count == a - 1) allowed;
        in
          if ok
          then []
          else ["${file}:${toString e.line}: ${alias}::${fn}(…) passes ${toString count} argument(s), but common-${lib} declares ${fn} with ${builtins.toJSON allowed}"];
  in
    builtins.concatMap one numbered;

  # Every `.rs` under a member's `src/`, discovered on the filesystem so a new module file is covered
  # without editing this guard. Directory-ness is read from `readDir`'s value (`"directory"`), not from
  # `pathExists (p + "/.")` — the latter throws on a file (`…/check.rs` is not a directory).
  rustFiles = member: let
    dir = root + "/crates/${member}/src";
    walk = d:
      builtins.concatMap (
        n: let
          p = d + "/${n}";
          kind = (builtins.readDir d)."${n}";
        in
          if kind == "directory"
          then walk p
          else if builtins.match ".*\.rs" n != null
          then [p]
          else []
      ) (builtins.attrNames (builtins.readDir d));
  in
    if builtins.pathExists dir
    then walk dir
    else [];

  findings = builtins.concatMap (m: builtins.concatMap (f: callSites (toString f) (read f)) (rustFiles m)) members;

  okIfEmpty = errs:
    if errs == []
    then "ok\n"
    else throw (builtins.concatStringsSep "\n  crate-apis: " (["crate-apis:"] ++ errs));
in
  okIfEmpty findings
