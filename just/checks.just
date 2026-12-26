# JUST — the gate: evaluation, the assertion evals, the file-size rule, the formatter check.
#
# Part of the justfile: the root justfile imports these, so `just` still
# resolves every recipe from the repo root and `just --list` still shows
# them.  Split by job (AGENTS.md rule 26), so no file here is over 1000
# lines, and the guard that enforces that rule now sees justfiles.

# --- checks and the test surface ---

# The markdown linter.  Enforced here rather than by markdownlint for the same reason as the
# assertion evals below — `just check-eval` is the router's gate and must realise no derivation,
# and every linter anyone would otherwise reach for (`markdownlint-cli2` is npm, `mdl` is a gem)
# is a build.  There is deliberately no line-length rule: the wrap column belongs to the viewer,
# and the header of `common/check-markdown.nix` owns what it checks, what it refuses to check,
# and why.  `just check-eval` runs it as a step.
#
# Lint every `*.md`: one line per paragraph, no forced breaks, no glued blocks (AGENTS.md rule 34).
check-md:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "    $(git ls-files '*.md' | wc -l) markdown files linted (there is no line-length rule; see the header)"
    nix eval --impure --raw -f common/check-markdown.nix

# Nix-level checks: the flake evaluates, the machines' option assertions hold, the hand-rolled
# config serializers and the generated printer-state tables match their expectations, and every
# tracked `.nix` file is alejandra-clean.  Fast (no compilation) — except that its `nix flake
# check` step is not eval-only in practice and is skipped on `gw` with the reason printed, so read
# that recipe before assuming what a green `just check` on the router covered.  The rest of the
# test surface: `just test` (cargo tests), `just clippy` (lints), the headless-browser
# suites and `just check-build` (the deploy-readiness build).
#
# The full gate: `check-eval` plus `nix flake check --no-build`, which on `gw` is skipped out loud.
check: check-eval
    #!/usr/bin/env bash
    set -euo pipefail
    if [ "$(hostname)" = "gw" ]; then
        echo "=== nix flake check: SKIPPED on gw"
        echo "    It cannot pass here and pretending otherwise costs a confusing failure:"
        echo "    evaluating the machines reads a derivation (crane stubs each SPA's source tree"
        echo "    at eval time, because a SPA's path dependencies live outside its directory), so"
        echo "    the line needs one trivial source copy and --no-build refuses to do it —"
        echo "    directly or over the hop to aibox.  The router's gate is 'just check-eval',"
        echo "    which just ran; run the full 'just check' on aibox or services1."
        echo "    The class, the two doors still open, and the honest detector:"
        echo "    docs/nix-dev-workflow.md, 'Closed 2026-10-25, one read at a time'."
        exit 0
    fi
    echo "=== nix flake check"
    # Not eval-only in practice: on a flake source nothing has evaluated yet it needs the stub
    # described above, so a fresh worktree or clone fails this line on *any* box, warm store or
    # not, and one full evaluation (or any deploy) writes them and it passes. Which is why
    # `check-eval` exists as the half you can always trust.
    #
    # AGENTS.md rule 9 says a warning is a finding. Until 2026-12-19 `nix flake check` printed
    # them and exited 0, so nothing read them: the class this catches is a nixpkgs module whose
    # *default* changes with no change in this repo (the headplane OIDC block, docs/nix-dev-workflow.md).
    # The baseline is a fact about the lock, not about the tree: re-read it when the pin moves.
    baseline=(
        "stdenv.isAarch64 is deprecated"   # upstream, at nixpkgs dab4bb3
        "stdenv.isDarwin is deprecated"    # upstream, at nixpkgs dab4bb3
        "cudaPackages.cuda_cccl is deprecated" # upstream, from the strata/cuda inputs
        "Git tree"                         # a dirty working tree before a commit is normal here
    )
    flakeRc=0
    checkOutput="$(nix flake check --no-build 2>&1)" || flakeRc=$?
    printf '%s\n' "$checkOutput"
    newWarning=0
    while IFS= read -r line; do
        known=0
        for needle in "${baseline[@]}"; do
            case "$line" in *"$needle"*) known=1; break ;; esac
        done
        if [ "$known" -eq 0 ]; then
            echo "  NEW evaluation warning, not in the baseline: $line" >&2
            echo "  Fix it, or add it to the baseline above with what it is and which pin it came from." >&2
            newWarning=1
        fi
    done <<< "$(printf '%s\n' "$checkOutput" | grep -iE 'warning' || true)"
    if [ "$newWarning" -eq 1 ]; then exit 1; fi
    if [ "$flakeRc" -ne 0 ]; then
        echo "  nix flake check failed (exit $flakeRc). Rule 9: read the error against clean" >&2
        echo "  HEAD before blaming your change; this gate's known non-green baseline is in" >&2
        echo "  docs/nix-dev-workflow.md." >&2
        exit "$flakeRc"
    fi

# The eval-only half of `just check`, and the whole gate on `gw`: none of it evaluates a
# *machine*, so none of it can be made to build something by a crane helper that reads sources at
# eval time — the property that makes this the honest thing to run on the router, where evaluation
# is paid for by the box that answers DNS for the network (AGENTS.md rule 22).
#
# The gate you can always run: assertion evals, markdown lint, file sizes, formatter.
check-eval:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "=== printer-state tables (exporter <-> dashboards/alerts)"
    nix eval --impure --raw -f common/check-printer-states.nix
    # The router's two network tables: common/vlans.nix and common/dns-records.nix
    # generate dnsmasq's conf, nftables' rules and the VLAN devices, so a VLAN id
    # that is not in the first table or an address claimed twice is a client that
    # gets the wrong address rather than a build failure.  The same assertions run
    # as a module (machines/gw/lib/assert-network-tables.nix) and so inside `check`'s
    # `nix flake check` step; this is the version that prints which record is wrong.
    echo "=== router network tables (vlans <-> dns-records <-> ACL)"
    nix eval --impure --raw -f machines/gw/lib/check-network-tables.nix
    # The *machine* lists: `common/hosts.nix` and `flake.nix` know a new box the moment
    # you write it, and nothing else does.  The `case` whitelists in three recipes, the
    # `all)` fleet loops, `just known-hosts`' address list, the router's `--servers`,
    # services1's scrape rows, the hop stanzas and the network-table check's own list are
    # all hand-maintained, and a box missing from one fails silently — a refused
    # `just deploy`, a Servers-tab row that does not exist, an address no assertion
    # covers.  This is the half that runs everywhere; `nix flake check` runs the same
    # import as `machine-lists`.
    echo "=== machine lists (hosts.nix <-> the just whitelists, --servers, scrape rows, the hop)"
    nix eval --impure --raw -f common/check-machine-lists.nix
    # AGENTS.md rules 8 and 21: no `builtins.getFlake` fed a path literal anywhere in the
    # tree's `*.nix`/`*.just` — a `path:` flake reference copies the 7.7 GB working tree into
    # the store while holding the big lock (the measured 2026-12-15 receipt, and the attribute
    # it reached for did not even exist).  The guard's header states what it refuses, why
    # comment lines are exempt, and what a green run does not prove: it cannot police a shell.
    echo "=== eval hygiene (no builtins.getFlake of a path in committed tooling — rule 8)"
    nix eval --impure --raw -f common/check-eval-hygiene.nix
    # The 802.15.4 radios: zigbee2mqtt's coordinator and a Thread border router are
    # two stacks that each get one dongle, and the kernel numbers USB serial ports in
    # plug order, so a reboot can make the Thread radio the Zigbee coordinator — with
    # both units green and every Zigbee device in Home Assistant arriving from a mesh
    # nobody maintains any more. Eval-only over `common/radio-dongles.nix`, so it is in
    # this half rather than left for `check`, which the router cannot finish (the same
    # assertions are module assertions in `machines/services1/services/thread-router.nix`,
    # `machines/services1/services/matter-server.nix` and
    # `machines/services1/services/zigbee2mqtt.nix` — the coordinator's own service is
    # asserted too, because refusing a half-plan is only useful if the stack that is
    # already running is inside the same contract. One implementation, five entry points
    # (this eval, the flake check in `flake.nix`, and the three modules): see
    # ./assert-network-tables.nix's shape for why one table has more than one).
    echo "=== 802.15.4 radio tables (radio-dongles <-> radio-tables <-> the two stacks)"
    nix eval --impure --raw -f common/check-radio-tables.nix
    # The instructions themselves: every `just <name>` in AGENTS.md/README.md/justfile and the
    # `just/` modules the justfile imports is a recipe, every repo path they name exists,
    # every docs/*.md is linked from somewhere, AGENTS.md does not call the router a shadow,
    # and AGENTS.md has not outgrown its line budget (rule 35 — the budget ratchets *down* when
    # the file gets shorter, so "temporarily longer" is not a state it can be in).
    echo "=== doc pointers (recipes, paths, docs, the router's own status, AGENTS.md's budget)"
    nix eval --impure --raw -f common/check-doc-pointers.nix
    # Every `*.md` in the tree is one line per paragraph, with no forced break and no glued
    # block (AGENTS.md rule 34).  Pure eval over the working tree, ~1 s, so it belongs in this
    # half and runs on the router like everything else here.
    echo "=== markdown lint (hard wraps, forced breaks, glued blocks, table shape)"
    nix eval --impure --raw -f common/check-markdown.nix
    # The gatus endpoint guard is a module assertion in
    # machines/gw/gatus.nix now that the checks run on the front door, so `check`'s
    # `nix flake check` step already runs it: every https *.int endpoint in
    # common/monitoring-endpoints.nix must be a vhost the door serves.  Worth naming
    # here because the guard lives on the machine that dials the names, and `just check`
    # skips the flake step on gw — on the router the assertion is reached by the deploy
    # that evaluates gw, not by the gate you can always run.
    # The voice assistant's device boundary: no host, URL, vendor name or child process in
    # the turn logic, and the adapters still there to own those facts instead.  This is what
    # keeps "a new microphone is a new driver, not a refactor" true after the next person
    # finds it easier to test `source.starts_with("rtsp://")` in the loop than to write one
    # (docs/esp32-voice-satellites.md is the contract the boundary is drawn for).
    # The rows the inference inventory asks, against the DNS and front-door tables: a name
    # the router does not answer, or a door row that injects no engine key, is a card on
    # `llm.int` that reads as an engine being down. Eval-only, so the router can run it; the
    # same guard is a module assertion in `machines/gw/llm-hub.nix` and a
    # flake check (`docs/llm-hub.md`).
    echo "=== llm-hub endpoint rows (table <-> int-dns <-> front door)"
    nix eval --impure --raw -f common/check-llm-hub-endpoints.nix
    # The menu, against the same tables plus each box's own `llm-node-packs.nix`: a row the
    # box cannot load, a `switchable` flag the box's controller disagrees with, or a `via`
    # dialling another machine.  `common/check-llm-plans.nix`'s header says `just check-eval`
    # is one of its three entry points and until now it was not — the flake check and the
    # `machines/gw/llm-hub.nix` assertion were, so the router's own gate was the missing one
    # (found 2026-12-06 adding the `services4` row).
    echo "=== llm-hub menu rows (plan <-> box packs <-> door <-> DNS)"
    nix eval --impure --raw -f common/check-llm-plans.nix
    echo "=== voice platform boundary (core <-> drivers)"
    nix eval --impure --raw -f common/check-platform-boundary.nix
    # The document `crates/census` reads when it asks the network its own tables' facts:
    # every `*.int` name has a door row (rules 14 and 24's pair), every `answeredBy`
    # socket name is `exempt` and has a port to dial at, every host-key label names a
    # machine `hosts.nix` answers, `localPrefixes` is non-empty, and both `addn-hosts`
    # bodies parse.  A malformed row makes a verdict *wrong* rather than the build fail,
    # which is why it is refused here and not only by the crate's loader.
    echo "=== census rows (tables -> the document the probe compares against the wire)"
    nix eval --impure --raw -f common/check-census-rows.nix
    # The rule table the nightly pass asks: a rule that can only ever answer `ok` (a source that
    # yields nothing for the box), a URL outside the network's own prefixes, a `file://` rule naming
    # a path no module renders, a wake row that is a reservation MAC rather than a NIC MAC, a restart
    # action whose unit is on its own deny list, a rule that grants itself a verb. These make a state
    # *wrong* rather than the build fail, so they are refused here and not only by
    # `crates/night-warden/src/rules.rs::load`.
    echo "=== night-warden rules (tables -> the rule table and the action table the pass may use)"
    nix eval --impure --raw -f common/check-warden-rules.nix
    # The rows the nightly *audit* asks: the same shapes, refused before they reach a box. This is the
    # investigate-only half, so there is no action table to check and the guard refuses the table that
    # pretends to have one; the pin row's expectation is the pin table's own size, which only an eval
    # can compare with the table, and only a timer can compare with the file on the box (rule 31).
    echo "=== night-audit questions (tables -> the document the nightly investigator reads)"
    nix eval --impure --raw -f common/check-audit-questions.nix
    # A cross-crate call whose argument count no longer matches the `pub fn` that declares it. `cargo
    # check` catches this on a build box, but `gw` has no `cargo` (AGENTS.md rule 22) — so the whole
    # `check-eval` surface would go green and the compile would only fail on the deploy. This reads the
    # shared crates' `pub fn` arities and every native member's call sites from source, so a moved
    # signature is refused here, on the box that cannot compile. Arity only (not types), single-line
    # calls only (a call spread over lines is skipped, not guessed); see the file's header.
    echo "=== shared-crate APIs (pub fn arities -> the call sites in every native member)"
    nix eval --impure --raw -f common/check-crate-apis.nix
    # The netd config gw *would* hand the daemon at the cutover: the renderer drops
    # nothing from common/vlans.nix, common/dns-records.nix or common/int-dns.nix (a
    # VLAN with a range and no pool, a front-door name with no record, a reservation
    # with no identifier).  The daemon's own schema rules are `netd check`, which is
    # build-shaped and therefore not here — this is the projection-only half, and it
    # is eval-only so the router can run it (docs/netd-2026-11-26.md).
    echo "=== netd config render (tables -> the document the daemon would read)"
    nix eval --impure --raw -f machines/gw/lib/check-netd-config.nix
    # AGENTS.md rule 26.  Eval-only — one `wc -l` over the tracked tree — so it is in
    # this half rather than left for `check`, which the router cannot finish: a file
    # is not allowed to grow past 1000 lines on the way past the router.
    # The grep drop-in: what `grep` is on this box's PATH against the gnugrep in the
    # closure, over the invocations the justfile and the guards actually run (common/tools.nix
    # supplies it as a symlink named `grep`, and ugrep's compat mode is keyed to argv[0]).
    # Greps and one `nix-store` query: eval-safe, so it belongs in this half and runs on
    # `gw` too — the box whose `grep -rl '^# PARKED' machines/` is the list of what is not
    # running (AGENTS.md rule 23).
    echo "=== grep drop-in (gnugrep <-> the grep on PATH)"
    just grep-compat
    echo "=== source file sizes (AGENTS.md rule 26)"
    just check-source-size
    echo "=== alejandra --check"
    just fmt-check

# The parity gate for `grep` itself (common/tools.nix installs ugrep under that NAME).
# One rule: **whatever this box's PATH calls `grep` today must agree with the gnugrep
# in the same closure on every invocation this repo runs**, because the swap is
# invisible: agents, this justfile and the guards all call `grep` and none of them ask
# which one they got, so the real grep is read out of the closure by absolute store
# path - after the swap, the word `grep` in a script *is* the thing under test.
# Differences are whitelisted by CLASS rather than by line, and the per-class counts
# are asserted below: a case that starts differing outside the classes is a finding,
# and a class that stops differing makes docs/grep-dropin.md a lie.  Both fail rather
# than quietly re-tune a list someone forgets; the classes and the receipts behind each
# are in that doc.  Greps and one `nix-store` query, so this belongs in the eval-only
# half and runs on `gw` too, whose `grep -rl '^# PARKED' machines/` is the list of what
# is not running (AGENTS.md rule 23).
grep-compat:
    #!/usr/bin/env bash
    set -euo pipefail
    sw=$(readlink -f /run/current-system/sw)
    gnugrep=$(nix-store -q --references "$sw" 2>/dev/null | grep -e 'gnugrep-[0-9]' | grep -v 'info$' | head -1)
    if [ -z "$gnugrep" ] || [ ! -x "$gnugrep/bin/grep" ]; then
        echo "no gnugrep in the closure — the gate has nothing to compare against, and silence is not a pass" >&2
        exit 1
    fi
    real="$gnugrep/bin/grep"
    new=$(command -v grep)
    [ -n "$new" ] || new="$real"
    if [ "$(readlink -f "$new")" = "$(readlink -f "$real")" ]; then
        echo "not deployed on this box: PATH's grep resolves to the same binary as the closure's gnugrep, so a comparison would prove nothing.  For the preview, put a directory holding a \`grep\` symlink to ugrep first on PATH (docs/grep-dropin.md) — that is what the switch will make PATH's grep resolve to."
        exit 0
    fi
    # Ask the binary what it is, do not infer it from store-path identity. Measured 2026-11-29
    # on `gw`, where this gate is supposed to say "not deployed" and exit: PATH's grep was
    # `/nix/store/5sgjjiqn…-gnugrep-3.12` (a gnugrep the toolchain environment ahead of
    # /run/current-system/sw/bin carries) and the closure's was `3fpypqjc…-gnugrep-3.12` — the
    # same engine, two hashes, because the nixpkgs bump re-keyed one and not the other. Identity
    # therefore looked like a swap, the four whitelisted differences "vanished" between two GNU
    # greps, and the gate reported findings about a change that had not happened. `grep
    # --version` is the only question that distinguishes the engines: ugrep keys compat mode to
    # argv[0] and answers `ugrep 7.8.5 (grep compat)`; GNU answers `grep (GNU grep)`.
    #
    # `gw` is the box this bites on, and it is not a fault: `routerModules` deliberately does not
    # import `common/tools.nix` (flake.nix's module-list notes, `machines/gw/configuration.nix`),
    # so the router's `grep` is GNU by design while the other four boxes get the drop-in.
    banner=$("$new" --version 2>/dev/null | head -1 || true)
    case "$banner" in
        *"grep compat"*) engine="the drop-in ($new)" ;;
        *)
            echo "not deployed here (or not first on PATH): \`grep --version\` answers \"${banner:-nothing}\", and the ugrep drop-in answers \"ugrep … (grep compat)\" — comparing GNU against GNU would prove nothing. Expected on \`gw\`, whose module list omits \`common/tools.nix\` by design (flake.nix's routerModules notes, docs/grep-dropin.md)."
            exit 0
            ;;
    esac
    fix=$(mktemp -d)
    printf '  Endpoint: 7\nEndpoint: 8\nnoise\n' > "$fix/f2"
    printf 'a+ here\nplain a plus\naaa+\n' > "$fix/f1"
    printf 'nul\000byte NEEDLE3\nother\n' > "$fix/fbin"
    # Each line: want:::label:::command:::why, with $E where the engine goes and $fix the
    # fixture dir — both expanded at eval time, so the same text runs under both engines.
    # The commands are transcribed from what this repo actually runs: `cam-check`/`cam-set`
    # read an address out of common/dns-records.nix with -A4 and pipe it to -oE; `cam-fw-verify`
    # compares grep -c "^mtd" and grep -c ""; the pbx health line counts -cE through a
    # [[:space:]] class; check-source-size pipes -v ' total$'; a unit's ExecStart asks
    # `grep -qi thingino /etc/os-release`.  `ok` must agree byte-for-byte and on exit
    # status.
    #
    # Retired from this list on 2026-11-25: AGENTS.md rule 23's `grep -rl '^# PARKED
    # machines/'` used to be an `order` case, but services3's wired module came out of
    # parking that day and left exactly **one** parked file in the tree, and a one-path
    # list has no order to change — so the arm stopped differing and the gate called that
    # a finding, which is the point of the counts below. The order class is still covered
    # by the two recursive arms; park a second module and the arm is worth restoring.
    # docs/grep-dropin.md owns the classes and their receipts.
    # The rest are the differences the docs name, and the counts are asserted
    # below: a case that starts differing that the whitelist does not name is a finding,
    # and a whitelisted case that stops differing makes the doc a lie — both fail.
    cases="
    order:::recursive needles (the shape agents type):::\$E -rn dnsmasq common/:::
    order:::path order in a recursive grep:::\$E -rn dnsmasq docs/ common/:::GNU gives readdir order, compat mode sorts by path — same lines, different order
    first:::head -1 of a multi-file grep:::\$E -rh dnsmasq docs/ common/ | head -1:::a recipe taking head -1 of a multi-file grep names a different file
    notice:::the binary-file notice:::printf x | \$E -n NEEDLE3 \"$fix/fbin\":::GNU writes it to stderr, ugrep writes \`Binary file … matches\` to stdout
    rc2:::a directory without -r:::\$E -q nosuchneedle docs/:::GNU errors (rc 2, \`Is a directory\`); compat mode recurses (rc 1)
    ok:::address window (-A4, cam-check's read):::\$E -A4 '^  cam5 = {' common/dns-records.nix:::
    ok:::address extraction (-A4 | -oE chain):::\$E -A4 '^  cam5 = {' common/dns-records.nix | \$E -oE '10\\.3\\.[0-9]+\\.[0-9]+' | head -1:::
    ok:::line count (grep -c \"\", cam-fw-verify):::\$E -c '' just/checks.just:::
    ok:::POSIX class (-cE, the pbx health line):::\$E -cE '^[[:space:]]+Endpoint:' \"$fix/f2\":::
    ok:::invert over a pipe (-v, check-source-size):::printf 'a total\\nb\\nc total\\n' | \$E -v ' total$':::
    ok:::quiet, no match (rc only):::\$E -q nosuchneedle just/checks.just:::
    ok:::count, no match (stdout + rc 1, the set -e shape):::\$E -c nosuchneedle docs/follow-ups.md:::
    ok:::BRE stays BRE (grep 'a+' is literal):::\$E -n 'a+' \"$fix/f2\":::compat mode keeps GNU's BRE default: + is not a quantifier
    ok:::the unit ExecStart shape (-qi on os-release):::\$E -qi thingino /etc/os-release:::
    "
    fails=0
    got_ok=0
    got_order=0
    got_notice=0
    got_rc2=0
    got_first=0
    want_first=0
    want_order=0
    want_notice=0
    want_rc2=0
    while IFS= read -r line; do
        line=${line#"${line%%[![:space:]]*}"}
        [ -n "$line" ] || continue
        want=${line%%::*}
        rest=${line#*:::}
        label=${rest%%::*}
        rest=${rest#*:::}
        cmd=${rest%%::*}
        why=${rest#*:::}
        case "$want" in
        order) want_order=$((want_order + 1)) ;;
        notice) want_notice=$((want_notice + 1)) ;;
        rc2) want_rc2=$((want_rc2 + 1)) ;;
        first) want_first=$((want_first + 1)) ;;
        esac
        rc1=0
        rc2v=0
        E="$real"
        eval "$cmd" > "$fix/o1" 2> "$fix/e1" || rc1=$?
        E="$new"
        eval "$cmd" > "$fix/o2" 2> "$fix/e2" || rc2v=$?
        same=diff
        if cmp -s "$fix/o1" "$fix/o2" && [ "$rc1" = "$rc2v" ]; then
            same=same
        elif cmp -s <(sort "$fix/o1") <(sort "$fix/o2") && [ "$rc1" = "$rc2v" ] && [ -s "$fix/o1" ]; then
            same=reorder
        elif [ -n "$why" ]; then
            same=diff-explained
        fi
        case "$want/$same" in
        ok/same)
            printf '  ok    %-48s rc=%s\n' "$label" "$rc1"
            got_ok=$((got_ok + 1))
            ;;
        order/reorder)
            printf '  order %-48s %s\n' "$label" "$why"
            got_order=$((got_order + 1))
            ;;
        first/diff-explained|first/same)
            printf '  first %-47s the first line of a multi-file grep is a different file (and the exit status a closed pipe reports differs)\n' "$label"
            got_first=$((got_first + 1))
            ;;
        notice/diff-explained)
            printf '  notice %-47s GNU->stderr, %s->stdout: a `| wc -l` over a NUL-bearing log gains a phantom line\n' "$label" "$engine"
            got_notice=$((got_notice + 1))
            ;;
        rc2/diff-explained)
            printf '  rc     %-47s GNU[%s] vs %s[%s]: %s\n' "$label" "$rc1" "$engine" "$rc2v" "$why"
            got_rc2=$((got_rc2 + 1))
            ;;
        *)
            printf '  FAIL  %s — expected %s, got %s\n' "$label" "$want" "$same"
            printf '        GNU[%s]: %s\n' "$rc1" "$(head -2 "$fix/o1" | tr '\n' ' ')"
            printf '        NEW[%s]: %s\n' "$rc2v" "$(head -2 "$fix/o2" | tr '\n' ' ')"
            fails=$((fails + 1))
            ;;
        esac
    done <<< "$cases"
    rm -rf "$fix"
    if [ "$fails" != 0 ] || [ "$got_order" != "$want_order" ] || [ "$got_notice" != "$want_notice" ] || [ "$got_rc2" != "$want_rc2" ] || [ "$got_first" != "$want_first" ]; then
        echo "$fails finding(s); whitelisted differences seen: $got_order order, $got_first first-line, $got_notice notice, $got_rc2 rc — expected $want_order/$want_first/$want_notice/$want_rc2 (docs/grep-dropin.md owns what each one means)" >&2
        exit 1
    fi
    echo "grep parity ok: $engine agrees with gnugrep on $got_ok invocation(s), and the only differences are the $((want_order + want_first + want_notice + want_rc2)) named in docs/grep-dropin.md"

check-source-size:
    #!/usr/bin/env bash
    # AGENTS.md rule 26: no source file over 1000 lines unless it can be helped.
    # Four files are already over and are named here rather than hidden — a new one
    # fails, and if one of these gets shorter the guard says so, because a baseline
    # nobody prunes is a baseline nobody trusts.  Generated and machine-owned trees
    # are skipped: `*/dist/*` is a minified bundle.  Prose is not source, and a Nix
    # data table is NOT exempt — `monitoring-dashboards.nix` is on the baseline.
    #
    # `justfile` and `just/*.just` are on the list because the rule was blind to them for
    # a year: `git ls-files` here was given extensions only, and a bare `justfile` has no
    # extension, so the file that broke rule 26 was the one file rule 26's own guard could
    # not see — 2338 lines, and nothing said so.
    set -euo pipefail
    baseline="crates/switch-gui/src/switch.rs crates/switch-gui/src/shadow.rs machines/services1/services/monitoring-dashboards.nix"
    over=$(git ls-files 'justfile' '*.just' '*.rs' '*.nix' '*.ts' '*.tsx' '*.sh' '*.cjs' '*.py' '*.js' '*.css' \
        | grep -v '/dist/' \
        | xargs -r wc -l 2>/dev/null \
        | grep -v ' total$' \
        | awk '$1 > 1000 { print $2 }' | sort)
    offenders=""
    for f in $over; do
        case " $baseline " in
            *" $f "*) ;;
            *) offenders="$offenders $f" ;;
        esac
    done
    for f in $baseline; do
        if [ ! -f "$f" ]; then
            echo "  gone from the tree, drop it from the baseline: $f" >&2
        elif [ "$(wc -l < "$f")" -le 1000 ]; then
            echo "  under 1000 now, drop it from the baseline: $f ($(wc -l < "$f"))" >&2
        fi
    done
    if [ -n "$offenders" ]; then
        echo "over 1000 lines and not on the baseline — split it (AGENTS.md rule 26):" >&2
        for f in $offenders; do echo "  $(wc -l < "$f") $f" >&2; done
        exit 1
    fi
    echo "source sizes ok: $(echo "$over" | grep -c . || true) file(s) over 1000, all on the baseline"
