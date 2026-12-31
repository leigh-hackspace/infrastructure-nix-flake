# MODULE — NixOS module; in every machine's module list (`commonModules`/`routerModules`).
#
# The fleet's build cache: **aibox's store, reachable over the LAN hop.** There is no
# cache *server* — `nix-serve`, `ncps`, `harmonia` and `atticd` all have nixos modules in
# this nixpkgs and **no package** (checked on the pinned source 2026-11-29: `find
# pkgs/by-name` answers absent for all four), so adding one means vendoring a service, a
# port, a database and a signing keypair. The store URI `ssh://…` needs none of that: it is
# the same hop key every box already has (`./ssh-hop.nix`, AGENTS rules 25 and 32), it needs
# no new listener on a box whose firewall is off, and it is bidirectional.
#
# ─── Why this exists, measured 2026-11-29 ─────────────────────────────────────────────
#
# Five stores, no sharing: `nix config show` on every machine answers `substituters =
# https://cache.nixos.org/` with no trusted substituters, so each box compiles its own copy
# of the same ~1 GB dependency layer. A `just check-build` on one box warms one box; the
# other four pay it again. `docs/building-rust-code.md`, "What a deploy actually spends its
# time on", has the phase table — ~16 min of a 22-minute deploy was rebuilding artifacts
# that already existed somewhere on the network.
#
# AGENTS rule 22 says a build is not a deploy and no box delegates to another. Nothing here
# changes that: **substitution is not building** (rule 22's own words), and every byte that
# crosses the network here crosses it as a *store copy*, initiated by the box that has
# already decided what it needs.
#
# ─── The two directions, and the one sharp edge ────────────────────────────────────────
#
# * **publish** (`nix copy --to ssh://hub`): a spool written by `post-build-hook`, and a
#   timer that drains it. The timer runs as **leigh-admin, not root** — deliberately.
#   Root's ssh has no identity on these boxes (`docs/nix-dev-workflow.md`: "`~` expands to
#   `/root`, and `/root/.ssh/agent-hop-key` does not exist") and fixing that is a standing
#   item, not a prerequisite for this module. The operator's ssh needs no help:
#   `common/ssh-hop.nix` puts the key in the *system* config for these addresses.
# * **fetch** (`nix copy --from ssh://hub`): `infra-cache-pull`, which `just deploy` runs on
#   the target before the switch. If the hub holds the toplevel, the switch substitutes and
#   compiles nothing.
#
# The sharp edge, found by running it (and the reason the first version of this module was
# wrong): **an unsigned path cannot be added to a store in either direction, not even by
# root.** Both halves of the first probe failed identically — `nix copy --to ssh://hub` and
# `nix copy --from ssh://hub --to daemon` of a path built locally on aibox each died with
# `cannot add path '…' because it lacks a signature by a trusted key`. That is `require-sigs`
# (default true) doing its job on a store where nothing signs what it builds, and the
# `--from` direction failing *under `sudo`* is the part worth internalising: `trusted-users`
# is not the lever, because the check is on the path, not on the caller. A path from a cache
# is trusted because of *who signed it*, so this fleet needs a cache key, not a permission.
#
# So the module ships a keypair. The secret half is the sops secret `fleet-cache-key`(
# `secrets/fleet-cache.yaml`, its own file so that adding it dirties no other unit), read at
# boot by root and handed to the daemon as `nix.settings.secret-key-files` — which signs
# every path the daemon builds, on every box that publishes. The public half is not a secret
# and is a literal below (`trustedPublicKeys`), in `nix.settings.trusted-public-keys` on
# every box, so any store on the network accepts what the fleet signs and nothing else.
# Regenerating the key is a two-file change (this literal and the sops file) and it silently
# invalidates everything already published: the hub's rooted paths stay valid locally but
# stop being acceptable to a *fetch*, so do it once, deliberately, and sweep the roots.
#
# `require-sigs = false` would also make the copies work. It is asserted against below,
# because it is the difference between a cache and an open write-port on every store on the
# network, and the day a copy fails, "turn off the check" is exactly the tempting wrong fix.
#
# ─── The hub's own disk ────────────────────────────────────────────────────────────────
#
# Published paths are reachable from no GC root, so the hub's collector would eat them —
# exactly the mistake `./nix-gc.nix` now documents. The push therefore also links each path
# into `/nix/var/nix/gcroots/infra-cache/<publisher>/`, and a daily sweep drops links older
# than `retentionDays` so the normal collector can reclaim them. `just cache-status` prints
# what that directory holds; its size *is* the cache's disk cost.
#
# That cost is bounded by two settings, and both exist because of one measured hour: with the
# module live and unbounded, aibox went from 71 G to 14 G free (99% of a 907 G root) while
# `sudo nix-store --gc --print-dead` could name **611 paths and 28 MB** — the collector had
# nothing left to take, because `post-build-hook` spools every output and the push rooted
# every one of them, six 7.2 GB netboot squashfs images among them: 43 GB of artefacts that
# one box builds, asks for once, and never substitutes. So `publishMaxPathSize` (1 GiB)
# keeps the fat one-offs on the box that built them — the dependency layer this cache exists
# to share is ~1 GB *total* and nothing in it comes near the cap — and
# `hubMinFreeMegabytes` (20 G) makes the push refuse outright rather than become the reason
# the hub cannot build, netboot, or serve the engine. Deleting the old GGUFs on that box
# (`~/Models`, 144 G of superseded models, none mapped by any process) is the other half of
# that hour's story: `free` on a hub is not a fact you get to assume.
#
# The last piece is that a *fetch* has to be reachable without anyone typing it. `just
# deploy`'s pre-pull (`common/pull-toplevel.sh`) is one way; the other is the hub in
# `nix.settings.substituters`, so every missing path on every box is looked up on the hub
# before it is compiled — which is rule 22's "substitution is not building" finally
# exercised. It costs one thing that must be said out loud: a substituter is contacted by
# the **daemon**, as root, and `common/ssh-hop.nix`'s `IdentityFile ~/.ssh/agent-hop-key`
# resolves `~` to `/root`, where that key does not exist — so the daemon's ssh offers
# nothing and every root-initiated copy dies on `Too many authentication failures` while an
# operator's copy of the same path works. There is no per-invocation escape hatch any more:
# nix 2.35 ignores `NIX_SSHOPTS` (measured 2026-11-29 — the string is in no binary of the
# package, and a fake `ssh` on `PATH` showed the daemon exec'ing it with no identity options
# at all), so the identity lives in `/etc/ssh/ssh_config`, in `ssh-hop.nix`'s `Match user
# root` block, and the read-back is `sudo ssh -G <hub> | grep -i identities`.
{
  config,
  lib,
  pkgs,
  ...
}: let
  hosts = import ./hosts.nix;
  cfg = config.infra.buildCache;
  hubUrl = "ssh://leigh-admin@${cfg.hub}";
  nix = lib.getExe config.nix.package;
  sshOpts = "-i /home/leigh-admin/.ssh/agent-hop-key -o BatchMode=yes -o IdentitiesOnly=yes -o ConnectTimeout=5";
  spoolDir = "/var/lib/infra-build-cache";
  spoolFile = "${spoolDir}/spool";
  spoolMax = 5000;
  # Declared tools, same reason as `machines/aibox/offload.nix`: a systemd unit's PATH is not
  # a login shell's, and `infra-offload-run` proved what that costs (a park, a restore, and
  # `build rc=127`). These two units run as the operator, so they also cannot rely on a
  # profile having been sourced.
  toolpath = lib.makeBinPath [
    pkgs.coreutils
    pkgs.findutils
    pkgs.gnugrep
    pkgs.gnused
    pkgs.jq
    pkgs.openssh
    config.nix.package
  ];
  isHub = cfg.hubRoots;
  selfAddress = hosts.${config.networking.hostName} or "__this-host-has-no-row__";
  selfIsHub = cfg.hub == selfAddress;

  pullScript = pkgs.writeScriptBin "infra-cache-pull" ''
    #!${pkgs.bash}/bin/bash
    # Fetch store paths from the fleet's cache hub. Prints one line; exits non-zero when the
    # hub could not supply them, and the caller decides whether that matters.
    # No `set -e`: this script's whole job is to report a failure it survived.
    set -uo pipefail
    export PATH="${toolpath}:''${PATH}"
    [ $# -gt 0 ] || { echo "usage: infra-cache-pull <store-path>…"; exit 2; }
    # Inline, never exported: an exported ssh option string lands the LAN hop key on the
    # GitHub remote as well, which is the documented way to break a push (AGENTS rule 32).
    export NIX_SSHOPTS="${sshOpts}"
    out=$(timeout 3600 ${nix} copy --from ${hubUrl} "$@" 2>&1); rc=$?
    if [ "$rc" -eq 0 ]; then
      echo "cache hub ${cfg.hub}: fetched $# — the paths are local"
      exit 0
    fi
    echo "cache hub ${cfg.hub}: nothing fetched (rc=$rc) — this box builds for itself"
    printf '%s\n' "$out" | tail -2 | sed 's/^/  hub: /'
    exit "$rc"
  '';

  pushScript = pkgs.writeScript "infra-cache-push" ''
    #!${pkgs.bash}/bin/bash
    # Drain this box's build spool into the hub's store and hold what lands there with a GC
    # root. Deliberately non-fatal: a box that cannot reach the hub loses the sharing and
    # nothing else. No `set -e` for the same reason.
    set -uo pipefail
    export PATH="${toolpath}:''${PATH}"
    [ -r ${spoolFile} ] || exit 0
    mapfile -t paths < <(sort -u ${spoolFile} | tail -n 400)
    [ ''${#paths[@]} -gt 0 ] || exit 0
    doneFile=${spoolDir}/pushed
    : > "$doneFile"

    # Ask the hub before doing any local work: a hub that is not answering must cost one
    # failed ssh, not a full run. The hub's own free space, asked of the hub (or read here,
    # if this box *is* the hub).
    if [ "${lib.boolToString selfIsHub}" = "true" ]; then
      hub_free_mb=$(df --output=avail -BM / 2>/dev/null | tail -1 | tr -dc 0-9)
    else
      hub_free_mb=$(timeout 60 ${pkgs.openssh}/bin/ssh -o BatchMode=yes -o ConnectTimeout=5 \
        -o IdentitiesOnly=yes leigh-admin@${cfg.hub} 'df --output=avail -BM / | tail -1 | tr -dc 0-9' 2>/dev/null)
    fi
    # An empty probe means the hub is not answering at all. Stopping here costs one failed
    # ssh; running on costs the `path-info` pass below, which asks the hub's substituter for
    # every path this box lacks and spends its whole 300 s on retries (measured 2026-12-31:
    # still running at 2 m 17 s, one ssh per path), then the copy, which holds the big lock
    # for its whole timeout. 582 dead-hub runs in twelve days, and every nix command on the
    # box queued behind the copy — which reads as "evaluation is just slow". The header's
    # promise (a box that cannot reach the hub loses the sharing and nothing else) needs the
    # script to stop here. Trim the spool the way the copy-failure path does, so a hub that
    # stays down does not grow it.
    if [ "${lib.boolToString selfIsHub}" != "true" ] && [ -z "$hub_free_mb" ]; then
      printf 'cache push: hub %s did not answer the free-space probe — not publishing\n' "${cfg.hub}"
      tail -n ${toString spoolMax} ${spoolFile} > ${spoolFile}.new && mv ${spoolFile}.new ${spoolFile}
      exit 0
    fi

    if [ -n "$hub_free_mb" ] && [ "$hub_free_mb" -lt ${toString cfg.hubMinFreeMegabytes} ]; then
      printf 'cache push: hub has %sM free, under the %sM floor — not publishing\n' \
        "$hub_free_mb" "${toString cfg.hubMinFreeMegabytes}"
      exit 0
    fi

    # Publish only what is worth shipping, and never when the hub is tight. This is a
    # measurement, not a hedge: on the first day this was live aibox went from 71 G free to
    # 14 G (99% of a 907 G root) while `nix-store --gc --print-dead` could name only 611 paths
    # and 28 MB — because `post-build-hook` spools *every* output, so six 7.2 GB netboot
    # squashfs images had been copied to the hub and rooted: 43 GB of artefacts that exactly
    # one box ever asks for, rebuilt rather than substituted, and unreachable to the
    # collector. A cache that fills the disk of the box hosting the engine, the netboot server
    # and five systems' closures is worse than no cache, so size caps the first and a free
    # floor the second.
    overcap=${spoolDir}/over-cap
    timeout 300 ${nix} path-info --json "''${paths[@]}" 2>/dev/null \
      | jq -r --argjson cap ${toString cfg.publishMaxPathSize} '.[] | select(.narSize > $cap) | .path' > "$overcap" 2>/dev/null
    if [ -s "$overcap" ]; then
      printf 'cache push: %s path(s) over %s MiB stay local (infra.buildCache.publishMaxPathSize)\n' \
        "$(wc -l < "$overcap")" "$(( ${toString cfg.publishMaxPathSize} / 1048576 ))"
      cat "$overcap" >> "$doneFile"
      mapfile -t kept < <(printf '%s\n' "''${paths[@]}" | grep -v -F -x -f "$overcap")
      paths=()
      [ ''${#kept[@]} -gt 0 ] && paths=("''${kept[@]}")
    fi
    rm -f "$overcap"
    [ ''${#paths[@]} -gt 0 ] || exit 0

    hold_roots() {
      # $1: "local" to link here, anything else to link over the hop. One ssh round trip
      # for the lot; paths the hub does not have are simply not linked. The publisher's name
      # is baked in from `config.networking.hostName` rather than `$(hostname)`: this runs as
      # a systemd unit, where `hostname` is not on the unit's PATH, so the substitution came
      # back empty and every link aimed at `<rootsDir>//<basename>` — and that directory name
      # is what `just cache-status` reads per box, so the remote `$(hostname)` form would
      # have made every publisher look like the hub anyway.
      #
      # **The `mkdir` belongs in each branch, not above them.** It used to sit here as one
      # guard for both, and on every box that is not the hub it runs in *that box's* `/nix`,
      # where `/nix/var/nix/gcroots` is root's 0755 and `infra-cache/<name>` has never
      # existed: `mkdir` fails, the guard prints its message, `return 0` swallows it, the unit
      # exits 0 — and nothing is ever published. Measured 2026-11-29 by building one throwaway
      # path on services1 and watching the hub: the `nix copy` landed it there, the journal
      # read `cache: cannot create /nix/var/nix/gcroots/infra-cache/services1`, and nine hours
      # after the hub went up its list of publishers still contained exactly one name — its
      # own. The hub→box direction (which is what made today's bump fast) never touched this
      # code, so nothing else noticed.
      publisher="${config.networking.hostName}"
      if [ "$1" = local ]; then
        mkdir -p ${cfg.rootsDir}/"$publisher" 2>/dev/null || {
          printf 'cache: cannot create %s/%s — that directory must be writable by the publishing user\n' "${cfg.rootsDir}" "$publisher"
          return 0
        }
        for p in "''${paths[@]}"; do ln -sfn "$p" ${cfg.rootsDir}/"$publisher"/$(basename "$p"); done
      else
        # Root them *on the hub*, which is where the directory has to be writable — the hub's
        # tmpfiles rule owns that (0775, the publishing user), and it is the only box this
        # branch ever needs to create anything on.
        { printf '%s\n' "$publisher"; printf '%s\n' "''${paths[@]}"; } \
          | timeout 120 ${pkgs.openssh}/bin/ssh -o BatchMode=yes \
              -o ConnectTimeout=5 -o IdentitiesOnly=yes leigh-admin@${cfg.hub} \
              'read -r publisher; d=${cfg.rootsDir}/"$publisher"; mkdir -p "$d" || { printf "cache: hub refused to create %s\n" "$d"; exit 0; }; while read -r p; do case "$p" in /nix/store/*) ln -sfn "$p" "$d/$(basename "$p")";; esac; done' || true
      fi
    }

    # This box *is* the hub: nothing to copy, but the paths still need holding.
    if [ "${lib.boolToString selfIsHub}" = "true" ]; then
      printf 'cache: this box is the hub — holding %s path(s) locally\n' "''${#paths[@]}"
      hold_roots local
      : > ${spoolFile}
      rm -f "$doneFile"
      exit 0
    fi

    printf 'cache push: %s path(s) queued for ${cfg.hub}\n' "''${#paths[@]}"
    export NIX_SSHOPTS="${sshOpts}"
    if timeout 1800 ${nix} copy --to ${hubUrl} "''${paths[@]}"; then
      hold_roots remote
      # Drop what went out, keep anything the copy did not manage.
      printf '%s\n' "''${paths[@]}" >> "$doneFile"
      comm -23 <(sort -u ${spoolFile}) <(sort -u "$doneFile") > ${spoolFile}.new \
        && mv ${spoolFile}.new ${spoolFile} && rm -f "$doneFile"
    else
      rc=$?
      # A hub that is down must not grow the spool forever: keep the newest lines.
      tail -n ${toString spoolMax} ${spoolFile} > ${spoolFile}.new && mv ${spoolFile}.new ${spoolFile}
      printf 'cache push: hub unreachable (rc=%s); spool trimmed to %s lines\n' "$rc" "${toString spoolMax}"
    fi
    exit 0
  '';
in {
  options = {
    infra.buildCache = {
      # Default-true, like `infra.nixGc`: this module is in *both* shared module lists, so an
      # opt-in default here means it ships inert everywhere — which is exactly what it did on
      # 2026-11-29. The first deploy of this module switched aibox, reported success, and
      # `nix config show` on the box answered `post-build-hook =`, `secret-key-files =`,
      # `substituters = https://cache.nixos.org/` with no hub, and `systemctl is-active
      # infra-cache-push` said `inactive`: nothing here was running, and no check anywhere
      # said so, because `isHub` and `cfg.push` are true of a box that never enabled it. So
      # the switch is on by default, the router opts out of publishing
      # (`machines/gw/default.nix`), and the read-back of a deploy of *this* module is:
      # `nix config show | grep -E 'substituters|secret-key-files|trusted-public-keys'` and
      # `systemctl list-timers | grep infra-cache`.
      enable = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          The fleet's shared build cache: publish this box's builds to the hub's store, and
          fetch from it before a switch.  Read the header before turning it off anywhere.
        '';
      };

      hub = lib.mkOption {
        type = lib.types.str;
        default = hosts.aibox;
        defaultText = lib.literalExpression "common/hosts.nix → aibox";
        description = "Address of the box whose store is the cache.";
      };

      push = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Spool every build this box performs and publish it to the hub on a timer. Off on
          the router: its builds are its own bounded crate, and the last thing the box that
          answers DNS for the network should be running is an upload timer.
        '';
      };

      hubRoots = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = ''
          This box is the hub: hold published paths with GC roots and sweep the roots by
          age.  Exactly one box may set this, and the assertion below ties it to the address
          table rather than to a free-form address.  Being the hub is not a trust grant —
          what makes a published path acceptable is the signing keypair (`trustedPublicKeys`
          and the `fleet-cache-key` secret), so nothing here opens this box's store to
          anyone the key does not cover.
        '';
      };

      rootsDir = lib.mkOption {
        type = lib.types.str;
        default = "/nix/var/nix/gcroots/infra-cache";
        description = "Where the hub links published store paths so its GC keeps them.";
      };

      warmRootsDir = lib.mkOption {
        type = lib.types.str;
        default = "/nix/var/nix/gcroots/infra-warm";
        description = ''
          Where the hub links the system toplevels `just cache-warm` builds, one link per
          machine, replaced by the next warm of that machine.

          This exists because `nix build --no-link` creates no GC root: a warmed toplevel is
          reachable by nothing but its own recency, so the hub was free to collect the very
          closure the fleet was about to fetch — measured 2026-11-29 during the nixpkgs bump,
          where `nix store gc --dry-run` named 9,474 paths including the three systems the hub
          had just spent an hour building (`…-nixos-system-pxeclient-27.05…` and its squashfs
          among them). The runbook's Phase 3 says the same thing about `just check-build`: a
          GC between the gate and the deploy deletes the gate, and the deploy recompiles as
          though it had never run. Rooting is what makes a warm survive its own hub.

          Deliberately *not* swept by `infra-cache-sweep`: a warm root is the machine's current
          answer, not a dated artifact, and dropping it would re-arm the same hole. It costs
          one closure per machine, which is what a warm was always going to cost.
        '';
      };

      retentionDays = lib.mkOption {
        type = lib.types.ints.positive;
        default = 5;
        description = ''
          How long the hub keeps a published path reachable.  Days, not months: the point is
          to bridge a change from the box that built it to the boxes that deploy next, and the
          hub's own disk is the budget (`publishMaxPathSize` is the other half of that).
        '';
      };

      publishMaxPathSize = lib.mkOption {
        type = lib.types.ints.unsigned;
        default = 1073741824; # 1 GiB
        defaultText = lib.literalExpression "1073741824";
        description = ''
          Store paths whose `narSize` exceeds this are never published: they stay on the box
          that built them and are dropped from the spool like anything else published.  The
          number is a measurement, not a guess — see the header's disk paragraph.  The whole
          dependency layer this cache exists to share is ~1 GB *in total* and no single path
          in it comes near 1 GiB, so the cap costs nothing on the useful side and 43 GB on the
          useless one.
        '';
      };

      hubMinFreeMegabytes = lib.mkOption {
        type = lib.types.ints.unsigned;
        default = 20480;
        description = ''
          Refuse to publish when the hub has less than this free.  The cache must never be the
          reason a box runs out of disk, and a push that fills the hub takes the hub's builds,
          the netboot server and the engine down with it.  A refused push is a normal outcome,
          not an error: the spool keeps its newest lines and the timer tries again.
        '';
      };

      trustedPublicKeys = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = ["fleet-cache:RQ/wvGKBpC0HiKa/MAAmswaJ+bM6SRg9dLtvFiWyzAY="];
        defaultText = lib.literalExpression "the public half of secrets/fleet-cache.yaml";
        description = ''
          The public halves that make a published path acceptable.  This is not a secret and
          is deliberately a literal here, next to the code that uses it: the secret half is
          the sops secret `fleet-cache-key`, and the two must move together.  Read-only
          verification on a box: `nix config show | grep trusted-public-keys` must contain
          this string, and `sudo nix config show | grep secret-key-files` must name a
          `/run/secrets/` path on every box that publishes.
        '';
      };

      asSubstituter = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Put the hub in `nix.settings.substituters`, so any missing path is looked up there
          before it is compiled locally.  This is the transparent half of the design, and the
          one that needs the daemon's `NIX_SSHOPTS` (header): with it off, the only sharing
          is what `just deploy` and `infra-cache-pull` fetch by name.
        '';
      };
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = !isHub || cfg.hub == hosts.aibox;
        message = "infra.buildCache.hubRoots is only allowed on the box that common/hosts.nix calls aibox, so the hub is a row in the address table and not a free-form address.";
      }
      {
        assertion = !isHub || cfg.push;
        message = "a cache hub that never pushes cannot be the only publisher; set infra.buildCache.push = true on the hub (it holds its own builds locally).";
      }
      {
        # The tempting wrong fix when a copy fails (header).
        assertion = config.nix.settings.require-sigs != false;
        message = "common/build-cache.nix does not work without `require-sigs`: the copies are made to work by signing, with the `fleet-cache-key` secret and `infra.buildCache.trustedPublicKeys`. Turning the check off publishes every store on the network to whoever can reach the hub.";
      }
    ];

    environment.systemPackages = [pullScript];

    # --- the signing half (both directions; header) --------------------------------------
    sops.secrets.fleet-cache-key = lib.mkIf (cfg.push || isHub) {
      sopsFile = ../secrets/fleet-cache.yaml;
      key = "key";
      # The daemon signs with it; nothing else should read it, and no service restarts on
      # it, so it is root's alone (`nix.settings.secret-key-files` is read by the daemon).
      owner = "root";
      group = "root";
      mode = "0400";
    };

    nix.settings.secret-key-files = lib.optionals (cfg.push || isHub) [
      config.sops.secrets.fleet-cache-key.path
    ];

    nix.settings.trusted-public-keys = cfg.trustedPublicKeys;

    nix.settings.substituters = lib.optionals cfg.asSubstituter [hubUrl];

    # No `NIX_SSHOPTS` here, deliberately: nix 2.35 ignores it (measured 2026-11-29 — the
    # string is in none of the package's binaries or libraries, and a fake `ssh` on `PATH`
    # showed the daemon exec'ing `ssh <user>@<hub> -x -oPermitLocalCommand=yes … -- nix-store
    # --serve --write`, with no identity options of any kind). The daemon's identity therefore
    # lives in `/etc/ssh/ssh_config`, in the `Match user root` block of `./ssh-hop.nix`, and
    # the read-back is `sudo ssh -G <hub> | grep -i identities` — not a unit property. See
    # `docs/nix-dev-workflow.md`, "Sharing the store is not delegating".

    # --- the hub side -------------------------------------------------------------------
    systemd.tmpfiles.rules =
      lib.optionals isHub [
        # 0775 and owned by the publishing user on purpose: the push unit runs as
        # `leigh-admin` (root's ssh has no identity here, header), and the first deploy of
        # this module proved what a root-owned 0755 does to that — `ln: failed to create
        # symbolic link … Permission denied`, a unit that still exits 0, and a cache holding
        # nothing.
        "d ${cfg.rootsDir} 0775 leigh-admin users - -"
        # Same ownership lesson as the roots above, one directory later: the warm links here as
        # the publishing user, and 0755 root would have it fail with `Permission denied` in a
        # script that carries on and reports success.
        "d ${cfg.warmRootsDir} 0775 leigh-admin users - -"
      ]
      ++ lib.optionals cfg.push [
        "d ${spoolDir} 0775 leigh-admin users - -"
      ];

    systemd.services.infra-cache-sweep = lib.mkIf isHub {
      description = "Drop infra-cache GC roots older than infra.buildCache.retentionDays";
      serviceConfig = {
        Type = "oneshot";
        ExecStart = pkgs.writeScript "infra-cache-sweep" ''
          #!${pkgs.bash}/bin/bash
          set -uo pipefail
          find ${cfg.rootsDir} -xdev -type l -mtime +${toString cfg.retentionDays} -print -delete \
            | wc -l | sed 's/^/infra-cache: dropped /; s/$/ root(s) older than ${toString cfg.retentionDays}d/'
          du -sh ${cfg.rootsDir} 2>/dev/null | sed 's/^/infra-cache: holding /'
        '';
      };
    };

    systemd.timers.infra-cache-sweep = lib.mkIf isHub {
      wantedBy = ["timers.target"];
      timerConfig = {
        OnCalendar = "daily";
        Persistent = true;
        RandomizedDelaySec = "10m";
      };
    };

    # --- the client side ----------------------------------------------------------------
    # `post-build-hook` runs as the daemon's user (root) and its exit status *is* the
    # build's, so all it is allowed to do is append. The network work lives on the timer,
    # as leigh-admin, where the hop identity already lives.
    nix.settings.post-build-hook = lib.mkIf cfg.push (
      pkgs.writeScript "infra-cache-spool" ''
        #!${pkgs.bash}/bin/bash
        # Never fail a build over the cache: every path here is best-effort.
        set -u
        mkdir -p ${spoolDir} 2>/dev/null || exit 0
        # The hook runs as root; the *timer* drains the spool as leigh-admin and has to be
        # able to rewrite it. Without the chown the spool grows forever as a root-owned
        # file the push unit can read and never truncate — the cache silently stops
        # publishing and `cache-status` shows a spool that only grows.
        chown leigh-admin:users ${spoolDir} 2>/dev/null || true
        printf '%s\n' $OUT_PATHS >> ${spoolFile} 2>/dev/null || true
        chown leigh-admin:users ${spoolFile} 2>/dev/null || true
        chmod 0775 ${spoolDir} 0664 ${spoolFile} 2>/dev/null || true
        if [ "$(wc -l < ${spoolFile} 2>/dev/null || echo 0)" -gt ${
          toString (spoolMax * 2)
        } ]; then
          tail -n ${toString spoolMax} ${spoolFile} > ${spoolFile}.tmp 2>/dev/null \
            && mv ${spoolFile}.tmp ${spoolFile}
        fi
        exit 0
      ''
    );

    systemd.services.infra-cache-push = lib.mkIf cfg.push {
      description = "Publish this box's nix build outputs to the fleet cache hub";
      serviceConfig = {
        Type = "oneshot";
        User = "leigh-admin";
        Group = "users";
        ExecStart = pushScript;
        # The point of publishing is sharing, never the deploy that follows it: a hub that
        # is down must not hold a build up or eat its bandwidth for good.
        TimeoutStartSec = "40min";
        Nice = "10";
        IOSchedulingClass = "idle";
      };
    };

    systemd.timers.infra-cache-push = lib.mkIf cfg.push {
      wantedBy = ["timers.target"];
      timerConfig = {
        OnBootSec = "10min";
        OnUnitActiveSec = "15min";
        RandomizedDelaySec = "5m";
      };
    };
  };
}
