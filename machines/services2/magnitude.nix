# MODULE — Magnitude on services2: the per-user CLI as a service, pinned to the card, and
# the box's inference default. `machines/services2/llm-node.nix` declares the pack that
# starts this unit; `common/llm-plans.nix` declares the row the router serves it under.
#
# ## Why a home-directory binary is in a nix module
#
# Magnitude ships no nixpkgs package and no flake input: `install.sh` writes a launcher into
# `~/.magnitude/cli/<version>/` (with `current` a symlink) and the engine into
# `~/.magnitude/releases/artifacts/<version>/…`, updated by the app itself. Wrapping that in
# a derivation would fork the updater from the thing being run, so this module owns the one
# thing the app cannot: **the unit, the driver, and the GPU's ownership.**
#
# The consequence to keep in view: `just deploy services2` neither installs nor pins
# Magnitude. `~/.magnitude` is state, like `/var/lib`, and `magnitude update` inside it
# changes what the unit runs. The version this row was measured against is **0.3.20**
# (2026-12-08, `machines/services2/STRATA.md`); a version bump is re-measured, not assumed.
#
# ## The driver shim, and why it is not optional
#
# First start, 2026-12-08 — `magnitude hardware` answered
#
#     GPU unavailable: cuda: device unavailable: CUDA driver unavailable:
#     libcuda.so.1: cannot open shared object file: No such file or directory
#
# and every request silently ran **on the CPU**: 1 MiB of VRAM in use, ~3 tok/s, nothing
# wrong in any response. Two facts meet: the engine is an FHS binary whose RPATH is
# `$ORIGIN/../runtime`, and the service hands its worker an **empty** `LD_LIBRARY_PATH`
# (read out of `/proc/<worker>/environ`), so a NixOS box that keeps its driver at
# `/run/opengl-driver/lib` is invisible to it. The driver's libraries in that `runtime/`
# directory made it answer `NVIDIA GeForce RTX 3060 · 12 GB VRAM · CUDA acceleration · in
# use`, and the same model went from ~3 tok/s to 23-43 (prefill ~1,340) — the entire
# difference between "Magnitude is a CPU engine" and what this box now serves. It is
# `strata`'s `lib_dirs = [ "/run/opengl-driver/lib" ]` in another dialect.
#
# The symlinks are rebuilt on every start because the directory holds the release's hash and
# moves on update, and because `/run` is rebuilt each boot. `ls -l` on one of them checks it.
#
# ## The key, and where it is allowed to live
#
# With `network.enabled` the app requires an `apiKey` (verified: 401 with none and 401 with a
# wrong one), and the door's row for `magnitude.int` injects **the fleet's one engine key**
# (`strata_api_key`, `common/front-door.nix`'s `strataBearer`). A second key would 401
# everything through the door and read as a dead engine. It is written into
# `~/.magnitude/config.json` at start rather than interpolated into a store file: the app
# rewrites that file itself, and this module's job is to leave it correct, not to own it.
# That file is `0600` in one user's home — the same key already rides in the world-readable
# `llm-node-qwen4-*.json` store paths, so this is not a new exposure class.
#
# ## What this unit does not own
#
# Arbitration. One card cannot hold two engines: the other packs in
# `machines/services2/llm-node.nix` carry `stopUnits = [ "magnitude.service" ]`, so starting
# one of them frees the card first, and `llm-node ensure qwen4-35b-a3b-nvfp4` starts this
# unit again (`unit`-provided, not argv-run) and records that the card moved.
{
  config,
  pkgs,
  lib,
  ...
}: let
  # The engine's own model id, and the join key in `common/llm-plans.nix` — which is why
  # that row can be named `services2/qwen4-35b-a3b-nvfp4` while the engine calls it an HF
  # path: the plan row's `pack` is the join, and its key is what a client dials.
  modelId = "hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf";
  home = "/home/leigh-admin";
  cli = "${home}/.magnitude/cli/current/magnitude";
  keyPath = config.sopsSecretText "strata_api_key";
in {
  # **Linger, because `magnitude serve` calls `systemctl --user` while it starts** (it sets up
  # its own background service, which is also what `magnitude docs headless` recommends) and
  # dies with `Failed to connect to user scope bus … $XDG_RUNTIME_DIR not defined` when there
  # is no user manager — measured from a system unit on 2026-12-08, exit 1, five restarts.
  # `common/pi-agent.nix` argues the other way for its own module (a root oneshot writing a
  # dotfile needs no session); here the *program* does, so the session is the fix rather than
  # a shim around it, and the unit stays a system unit so `machines/services2/llm-node.nix`'s
  # `stopUnits` can stop it with a plain `systemctl stop`.
  users.users.leigh-admin.linger = true;

  systemd.services.magnitude = {
    description = "Magnitude inference engine (Qwen4-35B-A3B NVFP4 on the RTX 3060)";
    wantedBy = ["multi-user.target"];
    wants = ["network-online.target"];
    after = ["network-online.target"];
    # The app is its own supervisor; this unit is what survives it. An idle model is
    # unloaded after an hour by the app, and the next request loads it again.
    serviceConfig = {
      Type = "simple";
      User = "leigh-admin";
      Group = "users";
      WorkingDirectory = home;
      Environment = [
        "HOME=${home}"
        "RUST_LOG=info"
        # The linger above is what makes this directory exist at boot; `systemctl --user`
        # finds the user manager through it and through nothing else.
        "XDG_RUNTIME_DIR=/run/user/1234"
      ];
      # `+` because step 0 is `llm-node stop`, which is root's: the controller's state file
      # is root-owned and its engine is a root child. Measured without the prefix on
      # 2026-12-08: the stop is refused, the refusal goes to a log nobody reads, and both
      # engines stay resident on one card. The rest of the script is user-level and runs
      # fine with the privileges it is given.
      ExecStartPre = "+${
        pkgs.writeShellScript "magnitude-pre" ''
          set -eu
          # 0. Free the card from the other engine first. `machines/services2/llm-node.nix`'s
          #    `stopUnits` covers the direction where the controller starts a pack and finds
          #    `magnitude.service`; this is the reverse, and it cannot be a `Conflicts=` line
          #    because the controller's engine is not a unit — it is a child the controller
          #    owns and records in `/var/lib/llm-node/state.json`. Measured 2026-12-08, without
          #    this: both engines resident on one 12 GiB card, 11.1 GiB in use by whichever
          #    allocated first. `llm-node stop` is the controller's own verb and keeps the
          #    record of what ran.
          /run/current-system/sw/bin/llm-node stop >/dev/null 2>&1 || true
          # The controller's stop settles for a few milliseconds, not seconds; the engine's
          # VRAM is only released when the process is gone, and a load that races it is the
          # same out-of-memory as two models. Bounded on purpose.
          for _ in $(seq 1 40); do
            /run/current-system/sw/bin/llm-node status 2>/dev/null | ${pkgs.gnugrep}/bin/grep -q '"state":"idle"' && break
            sleep 0.5
          done
          # 1. The driver, in the place the engine's RPATH looks (see the header).
          for rt in ${home}/.magnitude/releases/artifacts/*/linux-x64-gnu/*/*/runtime; do
            [ -d "$rt" ] || continue
            ln -sf /run/opengl-driver/lib/*.so* "$rt"/
          done
          # 2. The network block: which address, which key, and the door's Host — asserted,
          #    not templated, because the app owns this file and rewrites it on its own
          #    updates. A wrong block is corrected here; a right one is left alone.
          ${pkgs.python3}/bin/python3 - ${lib.escapeShellArg keyPath} <<'PY'
          import json, pathlib, sys
          key = pathlib.Path(sys.argv[1]).read_text().strip()
          cfg = pathlib.Path("/home/leigh-admin/.magnitude/config.json")
          d = json.loads(cfg.read_text()) if cfg.exists() else {}
          want = {
              "enabled": True,
              "bind": "10.3.1.21",
              "apiKey": key,
              "allowedHosts": [
                  "magnitude.int.leighhack.org",
                  "10.3.1.21",
                  "services2",
                  "services2.int.leighhack.org",
              ],
          }
          net = d.setdefault("network", {})
          changed = {k: v for k, v in want.items() if net.get(k) != v}
          if changed:
              net.update(want)
              cfg.write_text(json.dumps(d, indent=2))
              print("magnitude-pre: network block updated:", ", ".join(sorted(changed)))
          PY
          chown leigh-admin:users /home/leigh-admin/.magnitude/config.json 2>/dev/null || true
          chmod 600 /home/leigh-admin/.magnitude/config.json 2>/dev/null || true
        ''
      }";
      ExecStart = "${cli} serve";
      # Booted and ready are the same state: ask for the model once the service answers.
      # Bounded, and a failure here leaves the unit running and the journal holding why —
      # an unbounded wait would be a unit that looks healthy for ever.
      Restart = "always";
      RestartSec = 5;
      # ~10 GiB VRAM and ~22 GiB RAM at a 150K context. Naming the bound is what makes the
      # OOM killer pick this unit instead of the box.
      MemoryMax = "28G";
      MemorySwapMax = "0";
    };
  };

  # **The model, in its own unit, because `ExecStartPost` cannot wait long enough.**
  # systemd applies `TimeoutStartSec` (90 s by default) to a start-post step, and this load
  # takes ~2 min — the first attempt was killed mid-start with `start-post operation timed
  # out` and took the engine unit down with it, since a failed post step fails the unit.
  # Raising the engine unit's timeout instead is worse: the unit stays `activating` for the
  # whole load, and `machines/services2/llm-node.nix` reads `is-active` to decide whether the
  # card has an owner — a switch would report a unit that is starting as a unit that is not.
  #
  # So the engine unit starts the service, and this one asks for the model with a timeout
  # that fits, re-asking until `models list` says `Loaded` (a `models load` is a request to a
  # supervisor that may still be publishing its own, so the exit status is not evidence).
  # `wantedBy = [ "magnitude.service" ]` is what makes an `llm-node ensure` of the pack start
  # the model too, and `partOf` is what re-runs it when the engine restarts underneath.
  systemd.services.magnitude-model = {
    description = "Magnitude: load Qwen4-35B-A3B (NVFP4) once the engine answers";
    after = ["magnitude.service"];
    partOf = ["magnitude.service"];
    wantedBy = ["magnitude.service"];
    serviceConfig = {
      Type = "oneshot";
      User = "leigh-admin";
      Group = "users";
      WorkingDirectory = home;
      Environment = ["HOME=${home}" "XDG_RUNTIME_DIR=/run/user/1234"];
      TimeoutStartSec = "15min";
      ExecStart = pkgs.writeShellScript "magnitude-model-load" ''
        for _ in $(seq 1 120); do
          if ${cli} status >/dev/null 2>&1; then
            ${cli} models load ${lib.escapeShellArg modelId} >/dev/null 2>&1 || true
            if ${cli} models list 2>/dev/null | ${pkgs.gnugrep}/bin/grep -q "Qwen4 35B-A3B.*Loaded"; then
              echo "magnitude-model: loaded"
              exit 0
            fi
          fi
          sleep 5
        done
        echo "magnitude-model: the model did not load in 10 minutes; the engine is up and ~/.magnitude/logs/inference.log has the rest" >&2
        exit 1
      '';
    };
  };
}
