/*
CHECK — plain-eval assertion file: `nix eval --impure --raw -f` prints ok or throws; run by
`just check-md`, by `just check-eval`, and by flake.nix's `checks`.

The markdown linter.  Every `*.md` in this tree is linted here:

    nix eval --impure --raw -f common/check-markdown.nix

It prints "ok" or throws with every finding as `path:line: rule — message`.

WHY AN EVALUATOR AND NOT MARKDOWNLINT (the argument ./check-doc-pointers.nix makes for itself,
restated because this is the file a reader asks the question of): the gate has to run as a step of
`just check-eval`, which is the router's whole gate, and `gw` builds nothing (AGENTS.md rule 22 —
evaluation there is paid for by the box that answers DNS for the network).  A linter that must be
compiled or installed before it can check anything is not a gate, it is a build: `markdownlint-cli2`
is npm, `mdl` is a gem, and neither is in the pinned nixpkgs as a substitutable binary.  Every rule
below is regex work over text, `builtins.match` does all of them, and it costs ~1 s with no
derivation realised, so it is safe on `gw` by construction.  If the rules ever outgrow
`builtins.match`, the binary is still the right call, as `just docs-lint`, guarded like the other
build-shaped recipes with this evaluator covering what has to run everywhere.

THE RULE THAT MATTERS — `hard-wrap`: one line per paragraph, no exceptions.  Hand-wrapped markdown
is the same text reflowed differently in every file, and the reflow is invisible in a diff, so a
one-word edit costs a whole-paragraph diff, and every tool that reads *lines* — git's `-U3`, the
`grep -n` a doc tells you to run, this repo's own `check-doc-pointers` findings, which are
`file:line` — reports a location nobody can point at.  Soft wrap is the viewer's job, so the source
carries no opinion about a column count, and `.editorconfig` says the same thing to editors.  The
two-space and trailing-backslash "hard break" syntaxes are banned by the same rule: they are
wrapping with a hidden dependency on a wrap column.

THE SECOND LENGTH RULE — `doc-length`: a file's line count, which is a different axis from the line
length above.  A document that grows past a few hundred lines has stopped being a doc and started
being a log — the same signal `just check-source-size` gives a source file over 1000 lines and the
AGENTS.md budget gives the rules file.  The cap is 600 lines; the files already over it are named in
`docLengthBaseline` below, and that baseline can only go down, the shape `just check-source-size`
uses.  This is not a wrap column and not an opinion about how long a sentence runs: it counts lines,
and a finding means the file should be split by topic.

What it deliberately does NOT check:

  * **line length.**  No cap, and no rule will add one: a maximum is the same mistake as a
    minimum, measured against a wrap column that is a property of whoever is looking.  These lines
    are long on purpose.  (File *length* — the number of lines — is the different axis `doc-length`
    checks; the two are not the same thing.)
  * **fence info strings.**  ~250 fenced blocks here have no language tag, and adding 250 tags in
    one commit is a diff nobody can review — some of them wrong.  A new fenced block should still
    name its language (`bash`, `nix`, `text`).
  * **prose style** — sentence spacing, mood, heading capitalisation.  Not measurable by a regex,
    and the parts that are measurable are not findings.  `docs/simplified-technical-english.md` owns
    prose style (AGENTS.md rule 36), so its measurable part — words per sentence — is not checked
    here either.  The tree is not compliant yet, so a style gate is red on the first run and reads as
    noise.  It becomes a gate as a named baseline that can only go down, the shape
    `just check-source-size` uses, once the count is low enough for a finding to mean something.
  * **anything inside** a fenced block: it is a transcription of a terminal, and reformatting one
    falsifies the receipt.  Every rule skips fenced regions.
*/
let
  root = ../.;

  # ---------------------------------------------------------------- the file list
  #
  # A recursive walk of the flake source, so a markdown file anywhere is linted without anyone
  # remembering to register it.  `readDir`/`readFile` read the *working tree* directly — no store
  # copy, nothing built — the same property ./check-printer-states.nix and ./check-doc-pointers.nix
  # rely on, and the reason rule 8 ("never evaluate this repo through a path literal") does not
  # bite here: nothing in this file puts a path into a derivation.
  #
  # Pruned by directory *name* rather than by `.gitignore`, because `readDir` does not read
  # `.gitignore` (rule 8's other half) and the tree that must not be walked is the one the build
  # tools leave behind: `crates/target` (a vendored crate's README by the thousand), each SPA's
  # `node_modules`/`dist`, and `junk/` — untracked scratch that would otherwise make the gate red
  # over files that are not even in the repo.
  skipDir = name:
    builtins.elem name [
      ".direnv"
      ".venv"
      "__pycache__"
      "dist"
      "junk"
      "node_modules"
      "target"
      "tmp"
      "vendor"
    ]
    || hasPrefix "result" name
    || hasPrefix "initrd" name
    || hasPrefix "." name;

  mdFiles = let
    walk = rel: let
      dir = builtins.readDir (root + "/${rel}");
      full = n:
        if rel == ""
        then n
        else "${rel}/${n}";
    in
      builtins.concatLists (map (
        n:
          if dir.${n} == "directory" && !skipDir n
          then walk (full n)
          else if dir.${n} == "regular" && hasSuffix ".md" n
          then [(full n)]
          else []
      ) (builtins.attrNames dir));
  in
    walk "";

  # ---------------------------------------------------------------- the doc-length budget
  #
  # A ceiling on how many lines a `.md` may hold, and a named baseline for the files already over
  # it.  The baseline is a ratchet: a ceiling may only be lowered, never raised, so an over-long file
  # that is split has its ceiling brought down in the same pass.  Cap and baseline live together so a
  # reader sees the offenders next to the number.
  docLengthCap = 600;
  docLengthBaseline = {
    "machines/services2/STRATA.md" = 1021;
    "machines/aibox/STRATA.md" = 880;
    "docs/nix-dev-workflow.md" = 645;
  };

  # ---------------------------------------------------------------- builtins-only helpers
  #
  # No `lib`: this file is evaluated with `-f` and nothing else (the same constraint as
  # ./check-printer-states.nix), and each of these is three lines of builtins.
  hasPrefix = pre: s: builtins.substring 0 (builtins.stringLength pre) s == pre;

  hasSuffix = suf: s: let
    ls = builtins.stringLength s;
    lf = builtins.stringLength suf;
  in
    ls >= lf && builtins.substring (ls - lf) lf s == suf;

  has = sub: s: builtins.replaceStrings [sub] [""] s != s;

  optional = cond: msg:
    if cond
    then [msg]
    else [];

  # builtins has no `init` and no `reverseList` to build one with, and every line number below
  # assumes exactly one thing is removed from the end of a split: the empty element a final
  # newline produces.
  dropLast = xs: let
    go = acc: rest:
      if builtins.length rest <= 1
      then acc
      else go (acc ++ [(builtins.head rest)]) (builtins.tail rest);
  in
    go [] xs;

  m = re: s: builtins.match re s != null;

  # A finding, formatted the way ./check-doc-pointers.nix formats them: a place and a rule, and
  # the rule name is the thing a reader greps for.
  at = rel: n: rule: msg: "${rel}:${toString n}: ${rule} — ${msg}";

  # Nix's regex is anchored at both ends, and `builtins.match` yields [] (truthy, not `true`) on a
  # groupless match — hence `m`.
  # `{3,}` rather than ``` ``` ```: this engine refuses " *(```|~~~)([^`]*)" against a
  # four-backtick fence (it is a legal markdown close, and it exists in this tree as a typo), and
  # a fence is exactly the thing a linter must not mis-count — one missed delimiter and every rule
  # below it is skipped or applied backwards.
  RE_FENCE = " *(`{3,}|~{3,})([^`~]*)";
  RE_BLANK = "[ \t]*";
  RE_HEAD = " *(#+)(.*)";
  RE_HEAD_SPACED = " *(#+) +.*";
  RE_HEAD_CLOSED = " *(#+) +[^#]*[ \t]+#+[ \t]*";
  RE_HR = " *(-{3,}|\\*{3,}|_{3,})[ \t]*";
  RE_TABLE = " *[|].*";
  RE_QUOTE = " *>.*";
  RE_HTML = " *</?[A-Za-z!].*";
  RE_ITEM = " *([-*+][ \t]+|[0-9]+[.)][ \t]+).*";
  # Note on escaping, since this engine (POSIX ERE, the one nix links) rejects `\]`: a literal
  # `]` is written bare outside a bracket, and `[^]]` is the class "not a ]".
  RE_FOOT = "\\[\\^[^]]+]:.*";
  RE_SEP = " *[|: -]*";
  # Two anti-patterns this tree has already paid to remove, kept as rules so they cannot creep
  # back: `## X — opened <date>, <doc> owns it` puts the day a section was written into the one
  # line every scanner reads first, and `**Blocks:** nothing today` is a backlog row pointing at
  # a day nobody can recover. Both state the fact better without the date.
  RE_HEAD_OPENED = " *#+ .*[—-] opened [0-9]{4}-[0-9]{2}-[0-9]{2}[,;].*";
  RE_NOTHING_TODAY = ".*[Bb]locks:\\*\\* nothing today.*";
  RE_TRAIL = ".*[ \t]";
  RE_TAB = ".*\t.*";
  RE_BSCONT = ".*[^\\]\\\\|\\\\$";

  kind = line: let
    x = builtins.match RE_FENCE line;
  in
    if x != null
    then "fence"
    else if m RE_BLANK line
    then "blank"
    else if m RE_HEAD line
    then "head"
    else if m RE_HR line
    then "hr"
    else if m RE_TABLE line
    then "table"
    else if m RE_QUOTE line
    then "quote"
    else if m RE_HTML line
    then "html"
    else if m RE_ITEM line
    then "item"
    else if m RE_FOOT line
    then "foot"
    else "prose";

  indentOf = line: let
    x = builtins.match "( *)[^ ].*" line;
  in
    if x == null
    then 0
    else builtins.stringLength (builtins.head x);

  headLevel = line: let
    x = builtins.match RE_HEAD line;
  in
    if x == null
    then 0
    else builtins.stringLength (builtins.head x);

  # A cell may hold an escaped pipe; counting one as a column would be a false finding.
  pipeCount = line:
    builtins.length (builtins.filter builtins.isString (builtins.split "[|]" (builtins.replaceStrings ["\\|"] [" "] line))) - 1;

  isSeparator = line: m RE_SEP line && has "-" line && has "|" line;

  # A citation of the form `docs/<name>.md:<digits>` into a file this repo stores as prose is a
  # pointer the next paragraph edit moves — the exact failure the `hard-wrap` rule exists to stop,
  # one layer up, so it is refused here too.  Naming the section it lives under cannot rot.  Only
  # a path that *exists here* counts: `docs/release-notes-0.2.7.md:3` in `machines/services2/STRATA.md`
  # is a receipt about upstream's file, whose line numbers are upstream's to keep.
  lineCitations = line: let
    after = builtins.concatLists (map (d: map (s: d + s) (builtins.tail (builtins.filter builtins.isString (builtins.split d line)))) ["cameras/" "common/" "crates/" "docs/" "machines/" "radios/"]);
    cited = matched (map (builtins.match "([A-Za-z0-9._/-]+\\.md):[0-9]+.*") after);
  in
    builtins.filter (p: builtins.pathExists (root + "/${p}")) cited;

  matched = ls:
    builtins.filter (x: x != null && x != []) (map (x:
        if x == null
        then null
        else builtins.head x)
      ls);

  # The kinds a following line may *continue*.  A heading, table row, fence or html tag starts a
  # block of its own, so a line of one of those kinds is never a hard wrap; `blank` ends a chunk.
  continuable = k: builtins.elem k ["prose" "item" "quote" "foot"];

  # A hard wrap is a continuable line under a continuable line with no blank between, unless it is
  # indented deeply enough to be a block of its own: 4+ spaces after prose is an indented code
  # block, and under a list item only a *deeper* indent is a continuation of that item.  This
  # predicate is the whole `hard-wrap` rule.
  isWrap = st: k: ki: (continuable st.k && (k == "prose" || k == "quote")) && (ki < 4 || ki > st.anchor);

  # The editor half of `hard-wrap`, asserted: an editor that re-flows prose at 80 undoes the rule
  # one save at a time, and nothing in `just check` can see an editor. What *is* visible is the
  # file the editors read, so the gate refuses a tree that has quietly lost it — the same shape as
  # every other "the config that protects you is itself protected" guard in this repo.
  editorconfigFindings =
    optional (!builtins.pathExists (root + "/.editorconfig")) ".editorconfig: editorconfig — absent, so nothing tells an editor to leave markdown unwrapped (AGENTS.md rule 34)"
    ++ optional (builtins.pathExists (root + "/.editorconfig") && !has "max_line_length = off" (builtins.readFile (root + "/.editorconfig"))) ".editorconfig: editorconfig — no `max_line_length = off` for markdown, so an editor may re-wrap the source (AGENTS.md rule 34)";

  # ---------------------------------------------------------------- one file
  lint = rel: let
    text = builtins.readFile (root + "/${rel}");

    # A trailing newline makes `split` emit one final empty element and `dropLast` removes exactly
    # that, so the numbers below are the line numbers an editor shows.  The EOF rules read `text`,
    # since that is the thing whose last byte matters.
    lines =
      if text == ""
      then []
      else dropLast (builtins.filter builtins.isString (builtins.split "\n" text));

    eofFindings =
      optional (text != "" && !hasSuffix "\n" text) "${rel}: eof-newline — no newline at end of file"
      ++ optional (hasSuffix "\n\n" text) "${rel}: eof-blank — blank line at end of file";

    firstLine =
      if lines == []
      then null
      else builtins.head lines;

    go = n: st: rest:
      if rest == []
      then
        st.findings
        ++ optional st.inFence (at rel st.fenceLine "fence-unclosed" "this block is never closed")
      else let
        line = builtins.head rest;
        tl = builtins.tail rest;
        next =
          if tl == []
          then null
          else builtins.head tl;
        nextKind =
          if next == null
          then "eof"
          else kind next;
        raw = kind line;
        # Inside a fence nothing is classified at all, so a `#` comment in a shell block is not a
        # heading and a blank line in one is not a blank run.
        k =
          if st.inFence && raw != "fence"
          then "code"
          else raw;
        ki = indentOf line;
        wrap = isWrap st k ki;

        # ---- a fence delimiter: the only thing linted inside a fenced region
        fenceState = let
          x = builtins.match RE_FENCE line;
          mark =
            if x == null
            then "```"
            else builtins.head x;
          opening = !st.inFence;
        in
          st
          // {
            k = "fence";
            ki = 0;
            anchor = 0;
            anchorLine = n;
            cols = null;
            rows = 0;
            blankRun = 0;
            inFence = opening;
            fenceLine =
              if opening
              then n
              else 0;
            fenceMark =
              if opening
              then mark
              else "";
            findings =
              st.findings
              ++ optional (opening && st.k != "blank" && st.k != "fence") (at rel n "fence-blank" "a fenced block needs a blank line before it (line ${toString (n - 1)} is ${st.k})")
              ++ optional (!opening && mark != st.fenceMark) (at rel n "fence-style" "closes a ${st.fenceMark} block opened at line ${toString st.fenceLine} with ${mark}")
              ++ optional (!opening && nextKind != "blank" && nextKind != "eof") (at rel n "fence-blank" "a closed fence needs a blank line after it (next line is ${nextKind})");
          };

        # ---- a blank line: resets the chunk, and only `blank-run` applies
        blankState =
          st
          // {
            k = "blank";
            ki = 0;
            anchor = 0;
            anchorLine = n;
            cols = null;
            rows = 0;
            blankRun = st.blankRun + 1;
            findings = st.findings ++ optional (st.blankRun >= 1) (at rel n "blank-run" "more than one blank line in a row");
          };

        # ---- a line inside a fence: untouched, and it ends no chunk in a way anything reads
        codeState =
          st
          // {
            k = "code";
            blankRun = 0;
            anchor = 0;
            anchorLine = n;
          };

        # ---- an ordinary line, one conjunct per rule
        stepState =
          st
          // {
            inherit k ki;
            anchor =
              if wrap
              then st.anchor
              else ki;
            anchorLine =
              if wrap
              then st.anchorLine
              else n;
            prevNonBlank = st.k;
            blankRun = 0;
            level =
              if k == "head"
              then headLevel line
              else st.level;
            cols =
              if k == "table"
              then
                (
                  if st.cols == null
                  then pipeCount line
                  else st.cols
                )
              else null;
            tableLine =
              if k == "table" && st.cols == null
              then n
              else st.tableLine;
            rows =
              if k == "table"
              then st.rows + 1
              else 0;
            findings =
              st.findings
              # the headline rule
              ++ optional wrap (at rel n "hard-wrap" "this line continues the paragraph opened at line ${toString st.anchorLine}: markdown soft-wraps, so put the whole paragraph on one line")
              ++ optional (m RE_TRAIL line) (at rel n "trailing-space" "remove it — two trailing spaces are a forced line break, which is hard-wrapping in disguise")
              ++ optional (m RE_TAB line) (at rel n "tab" "spaces, not tabs")
              # a backslash outside a fence forces a break, i.e. wrapping that only works at the
              # column the author had in mind
              ++ optional (k == "prose" && m RE_BSCONT line) (at rel n "hard-break" "a line ending in a backslash forces a break outside a code block; fold it into the paragraph")
              ++ optional (k == "head" && headLevel line > 6) (at rel n "heading-format" "more than six levels of heading")
              ++ optional (k == "head" && !m RE_HEAD_SPACED line) (at rel n "heading-format" "a heading needs a space after its hashes")
              ++ optional (k == "head" && m RE_HEAD_CLOSED line) (at rel n "heading-format" "no closing hashes on an ATX heading")
              ++ optional (k == "head" && st.k != "blank") (at rel n "heading-blank" "a heading needs a blank line before it")
              ++ optional (k == "head" && nextKind != "blank" && nextKind != "eof") (at rel n "heading-blank" "a heading needs a blank line after it (next line is ${nextKind})")
              ++ optional (k == "head" && st.level > 0 && headLevel line > st.level + 1) (at rel n "heading-skip" "level ${toString st.level} jumps to ${toString (headLevel line)}")
              # the day a section was created is not a property of the item the heading names
              ++ optional (k == "head" && m RE_HEAD_OPENED line) (at rel n "head-diary" "a heading names the item and the doc that owns it, not the day the section was opened")
              # a row read months later cannot recover which day its 'today' meant
              ++ optional (m RE_NOTHING_TODAY line) (at rel n "deictic" "a backlog row is read as 'now': write `**Blocks:** nothing` and let the `Re-verify with:` verb carry the date")
              # A list glued to a paragraph is CommonMark lazy-continuation bait: the first item
              # renders as part of the sentence above it.  A *nested* list (previous line already an
              # item) is deliberately not flagged — tight nesting is what these docs use, and a
              # blank line there would make every bullet list loose.
              ++ optional (k == "item" && st.k == "prose") (at rel n "list-blank" "a list needs a blank line before it, or its first item is a continuation of the paragraph above")
              # Indented code outside a list is a fenced block someone forgot to fence, and indented
              # code is the one construct a soft-wrapped view renders badly.
              ++ optional (k == "prose" && ki >= 4 && st.k == "blank" && st.prevNonBlank != "item") (at rel n "indented-code" "4+ spaces of indent outside a fence renders as a code block; use a ``` block")
              ++ optional (k == "table" && st.cols == null && st.k != "blank") (at rel n "table-blank" "a table needs a blank line before it")
              ++ optional (k == "table" && st.rows == 1 && !isSeparator line) (at rel n "table-shape" "a table needs a | --- | separator row under its header (line ${toString st.tableLine})")
              ++ optional (k == "table" && st.cols != null && pipeCount line != st.cols) (at rel n "table-shape" "${toString (pipeCount line)} columns here, the header row (line ${toString st.tableLine}) has ${toString st.cols}")
              # …and one per `docs/x.md:123` citation of a file this repo reflows.
              ++ map (p: at rel n "md-line-citation" "names a line of ${p}; the next edit to that file moves it — cite the section heading instead") (lineCitations line);
          };
      in
        if raw == "fence"
        then go (n + 1) fenceState tl
        else if k == "code"
        then go (n + 1) codeState tl
        else if k == "blank"
        then go (n + 1) blankState tl
        else go (n + 1) stepState tl;

    initial = {
      k = "blank";
      ki = 0;
      anchor = 0;
      anchorLine = 0;
      prevNonBlank = "blank";
      cols = null;
      tableLine = 0;
      rows = 0;
      inFence = false;
      fenceLine = 0;
      fenceMark = "";
      level = 0;
      blankRun = 0;
      findings = optional (lines != [] && (kind firstLine != "head" || headLevel firstLine != 1)) (at rel 1 "first-line-h1" "a document starts with a single # heading");
    };
  in let
    lineCount = builtins.length lines;
    ceiling =
      if builtins.hasAttr rel docLengthBaseline
      then docLengthBaseline.${rel}
      else docLengthCap;
  in
    (go 1 initial lines)
    ++ eofFindings
    ++ optional (lineCount > ceiling) (at rel 1 "doc-length" "${toString lineCount} lines, over the ceiling of ${toString ceiling}: a doc this size is a log, not a doc — split it by topic, or keep it named in `docLengthBaseline` with the reason it must stay long")
    ++ optional (builtins.hasAttr rel docLengthBaseline && lineCount * 5 < ceiling * 4) (at rel 1 "doc-length" "${toString lineCount} lines is now more than a fifth under its baseline ceiling of ${toString ceiling}: lower the ceiling to ${toString lineCount}, or the baseline is a number nobody maintains");
in
  if mdFiles == []
  then throw "check-markdown: found no .md files, so the walk is broken — a gate that checks nothing is not a gate"
  else let
    findings = builtins.concatLists (map lint mdFiles) ++ editorconfigFindings;
  in
    if findings == []
    # The seam every hand-written checker shares: flake.nix's `asCheck` asserts the value *is*
    # `"ok\n"`, so the file count lives in `just check-md`'s own header line rather than here.
    then "ok\n"
    else
      throw ''
        check-markdown: ${toString (builtins.length findings)} finding(s) over ${toString (builtins.length mdFiles)} files:
          - ${builtins.concatStringsSep "\n  - " findings}''
