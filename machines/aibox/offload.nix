# MODULE — this box can park its AI workload while a build runs, and always puts it back.
#
# Why the slice exists (AGENTS rule 22's history, `common/nix-gc.nix`'s header): aibox is
# 12 threads and 59 GiB, and the reason it stopped being the network's builder on 2026-11-23
# was that those 59 GiB belong to the Strata engine — 33–39 GiB of expert arena on a box with
# 8.8 GiB of swap and an iGPU whose pages the kernel will happily move (206 GiB scanned in
# direct reclaim since boot). Two engine deaths, one of them the kernel OOM-killing it, and
# the documented advice before any big compile was `systemctl stop strata` — a habit, typed
# by hand, with nothing that puts the engine back if the compile window is forgotten.
#
# So the AI units get parked by name, and parking them is a verb rather than a habit:
# `infra-offload-run <script>` takes the pause, runs the build, and reverses everything on
# `EXIT` — and `infra-ai-resume-watch.timer` restarts the units anyway if the flag file is
# missing, stale, or left behind by a build that was `kill -9`'d instead of finishing. The
# list of names is `infra.offload.aiUnits`, and the units' own definitions stay in
# `./strata.nix` and `./whisper.nix`, where the memory reservations they set are visible.
#
# There is **no slice here, deliberately** — this nixpkgs (26.11) has no `slice` option on a
# service. Measured 2026-11-29: `systemd.services.llama-server.slice = "infra-ai.slice"`
# fails to evaluate with "The option ... does not exist", and the service submodule
# (`nixos/lib/systemd-types.nix`: `stage2ServiceOptions + unitConfig + stage2ServiceConfig`)
# confirms it — `sliceConfig` exists only on the `slices` and `units` submodules, so the one
# writable-looking alternative, `unitConfig.Slice`, lands in `[Unit]`, where systemd logs
# "unknown key ... ignoring". That is AGENTS rule 12's dead config, in a memory-critical
# place: a slice that looks applied, bounds nothing, and is invisible in `status`. Unit
# membership by name is uglier and is true. If the option comes back, the units to move are
# the ones in `aiUnits`.
#
# What this does **not** change is rule 22: nothing *delegates* here. The box builds what it
# is asked to build, on purpose, by someone who said so — `just cache-warm` and
# `just offload-build` are the only callers, and the cache (`common/build-cache.nix`) is
# what makes the result worth having: a warm hub means no other box compiles it again.
{
  config,
  lib,
  pkgs,
  ...
}: let
  cfg = config.infra.offload;
  flagFile = "/run/infra-offload/active";
  unitList = lib.concatStringsSep " " cfg.aiUnits;
  # `llm-node`'s record of which pack owns the card (./llm-node.nix). The resume watchdog
  # must not restart the unit-provided pack under a pack the controller owns — mid-switch
  # the unit is down *on purpose*, and a watchdog that starts it puts two engines on one
  # card, which is the co-residency this box's OOM history is about (./STRATA.md). The
  # unit-provided pack is the one ./llm-node-packs.nix marks `default`.
  PACKS = import ./llm-node-packs.nix;
  defaultPackId = lib.head (lib.attrNames (lib.filterAttrs (_: p: p.default or false) PACKS.packs));
  nodeStateFile = "/var/lib/llm-node/state.json";
  # Every tool these scripts use, stated. A systemd unit's PATH is not a login shell's: the
  # first `infra-offload-run` died with `dirname`, `mkdir`, `runuser`, `rm` and `tail` all
  # "command not found" — it parked the AI, restored the AI, reported `build rc=127`, and
  # never ran a build. The trap worked; the PATH did not. Anything that runs under systemd
  # says what it needs (`just check-source-size` cannot catch this; only the journal can).
  toolpath = lib.makeBinPath [
    pkgs.bash
    pkgs.coreutils
    pkgs.findutils
    pkgs.gnugrep
    pkgs.gnused
    pkgs.systemd
    pkgs.util-linux
    config.nix.package
  ];
in {
  options = {
    infra.offload = {
      enable =
        lib.mkEnableOption ''
          an AI workload slice that can be parked for a build and always restored'';

      aiUnits = lib.mkOption {
        type = with lib.types; listOf str;
        default = [
          "strata"
          "llama-server"
          "whisper-server"
          "whisper-ws"
        ];
        description = ''
          Units parked while a build runs, and restarted afterwards. Only the watchdog and
          `infra-offload-run` read this list — the units themselves say which slice they are
          in. A name that is not installed is allowed, but it was **not free** until
          2026-12-10: `systemctl stop a b c` fails **atomically** when any one of the named
          units is not loaded — `Failed to enqueue jobs: Unit whisper-server.service not
          loaded.` — and enqueues **none** of the jobs, so the arena was never parked and
          the raise bought nothing. Both call sites now go one unit at a time, and
          `restore` restarts only what it actually stopped (`llama-server` is displaced by
          strata at boot and is normally inactive, so starting the whole list would have
          put a second server on a box with one arena).'';
      };

      staleAfterHours = lib.mkOption {
        type = lib.types.ints.positive;
        default = 6;
        description = ''
          An offload flag older than this is treated as abandoned and the watchdog restarts
          the AI units even though it is still there. Long enough for a whole-fleet
          `just check-build` on this box, short enough that a killed build cannot leave the
          endpoint down until the next reboot.'';
      };

      daemonMemoryMax = lib.mkOption {
        type = lib.types.str;
        default = "44G";
        description = ''
          `nix-daemon`'s MemoryMax for the duration of an offload. The declared numbers on
          this box (12G high / 18G max, `./configuration.nix`) are sized for a build
          competing with a loaded arena; with the arena parked, that ceiling is what makes a
          12-thread rust link fail as a build. Read at runtime and restored by
          `infra-offload-run`, never copied back here.'';
      };

      daemonMemoryHigh = lib.mkOption {
        type = lib.types.str;
        default = "40G";
        description = "`nix-daemon`'s MemoryHigh for the duration of an offload.";
      };
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [
      (pkgs.writeScriptBin "infra-offload-run" ''
        #!${pkgs.bash}/bin/bash
        # Park the AI workload, run one build, restore everything — including on a signal.
        # Runs as root (`sudo -n infra-offload-run <script>`), because stopping services and
        # re-writing a cgroup limit is root's work; the build itself drops to the operator.
        # No `set -e`: a failing build must still reach the restore, and its exit status is
        # the point of the run.
        set -uo pipefail
        export PATH="${toolpath}:''${PATH}"
        script="''${1:-}"
        [ -n "$script" ] && [ -r "$script" ] || { echo "usage: infra-offload-run <build-script>"; exit 2; }
        units="${unitList}"
        stopped=""
        flag=${flagFile}
        mkdir -p "$(dirname "$flag")"; : > "$flag"

        mem_max=$(systemctl show nix-daemon.service -p MemoryMax --value)
        mem_high=$(systemctl show nix-daemon.service -p MemoryHigh --value)

        restore() {
          rc=$?
          rm -f "$flag"
          # One unit per call, and only the ones that were actually stopped — see the park
          # site for the measured reason. Printing `$units` here claimed "parked ->
          # restored" for units that were never parked, which is the receipt a human would
          # trust in the morning.
          for u in $stopped; do systemctl start "$u" 2>&1 | tail -2 || true; done
          systemctl set-property nix-daemon.service "MemoryMax=$mem_max" "MemoryHigh=$mem_high" || true
          printf 'infra-offload: %s parked -> restored; nix-daemon MemoryMax back to %s (high %s); build rc=%s\n' \
            "''${stopped:-none}" "$mem_max" "$mem_high" "$rc"
          exit "$rc"
        }
        trap restore EXIT INT TERM

        printf 'infra-offload: parking %s; nix-daemon cap %s -> %s (high %s -> %s)\n' \
          "$units" "$mem_max" "${cfg.daemonMemoryMax}" "$mem_high" "${cfg.daemonMemoryHigh}"
        # One unit per call, never one multi-unit call. Measured 2026-12-10 on this box:
        # `systemctl stop strata llama-server whisper-server whisper-ws` printed
        # `Failed to enqueue jobs: Unit whisper-server.service not loaded.` and stopped
        # nothing — `strata` kept its 20 GiB resident, the raised nix-daemon cap bought
        # nothing, and the netboot `squashfs` was OOM-killed (exit 137) until the arena was
        # stopped by hand, after which the same build finished in one pass.
        for u in $units; do
          if systemctl stop "$u" 2>/dev/null; then stopped="$stopped $u"; fi
        done
        systemctl set-property nix-daemon.service \
          MemoryMax=${cfg.daemonMemoryMax} MemoryHigh=${cfg.daemonMemoryHigh} || true
        printf 'infra-offload: running %s\n' "$script"
        # The build runs as the operator, in their checkout: `nix` needs their git identity,
        # their flake inputs and their store permissions, and root has none of those here
        # (docs/nix-dev-workflow.md, "the hop is not the operator's ssh").  `env "PATH=$PATH"`
        # because runuser resets PATH to its own default, and a dropped PATH is what killed
        # the first run of this script one line further down.
        runuser -u leigh-admin -- env "PATH=$PATH" bash "$script"
      '')
    ];

    # The safety net, independent of anybody's discipline.
    systemd.services.infra-ai-resume-watch = {
      description = "Restart the AI units if no build is holding them parked";
      serviceConfig = {
        Type = "oneshot";
        ExecStart = pkgs.writeScript "infra-ai-resume-watch" ''
          #!${pkgs.bash}/bin/bash
          set -uo pipefail
          export PATH="${toolpath}:''${PATH}"
          flag=${flagFile}
          probe=$(systemctl is-active --quiet ${lib.head cfg.aiUnits} && echo up || echo down)
          # Whose card is it? The controller's state names the pack that owns the card;
          # empty (no state file, never switched) means the unit-provided pack by default.
          loaded=$(grep -oE '"loaded": *"[^"]*"' ${nodeStateFile} 2>/dev/null | cut -d'"' -f4)
          owned_by_node() { [ -n "$loaded" ] && [ "$loaded" != "${defaultPackId}" ]; }
          resume() {
            printf 'infra-ai: restarting ${unitList} — %s\n' "$1"
            for u in ${unitList}; do systemctl start "$u" 2>&1 | tail -2 || true; done
          }
          if [ ! -e "$flag" ]; then
            if [ "$probe" = down ]; then
              if owned_by_node; then
                printf 'infra-ai: ${lib.head cfg.aiUnits} is down but llm-node state says %s owns the card — the switch belongs to the router\n' "$loaded"
              else
                resume "no offload flag and ${lib.head cfg.aiUnits} is down"
              fi
            fi
            exit 0
          fi
          age=$(( $(date +%s) - $(stat -c %Y "$flag") ))
          if [ "$age" -gt ${toString (cfg.staleAfterHours * 3600)} ]; then
            rm -f "$flag"
            if owned_by_node; then
              printf 'infra-ai: offload flag abandoned; %s owns the card (llm-node state) — not restarting ${lib.head cfg.aiUnits} under it\n' "$loaded"
            else
              resume "offload flag is $(( age / 3600 ))h old — treating it as abandoned"
            fi
          fi
        '';
      };
    };

    systemd.timers.infra-ai-resume-watch = {
      wantedBy = ["timers.target"];
      timerConfig = {
        OnBootSec = "5min";
        OnUnitActiveSec = "10min";
      };
    };
  };
}
