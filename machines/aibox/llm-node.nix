# `llm-node`: let `gw`'s inference router put **one of this box's packs** on the Radeon
# 660M. Ported from `machines/services2/llm-node.nix`, which owns the full argument for
# why a box with one card and two packs that each want all of it gets a controller instead
# of a second engine; this file is the aibox half of that fact (./llm-node-packs.nix is
# the data, `common/llm-plans.nix` the menu, `common/check-llm-plans.nix` the guard).
#
# ## What is *not* changed, and that is the point
#
# `./strata.nix` and its `strata.service` are untouched: still root, still its own state
# dir, still `Restart = always`, still every restart decision `STRATA.md` measured. For
# the Qwen4 pack this module declares a **unit**, not a command, and the controller
# (`crates/llm-node`) *yields* the card to that unit and takes it back. So the failure
# mode of a broken controller is that the flash-next pack cannot be loaded — and pi, the
# Slack bot and anything dialling `strata-aibox.int` directly keep the endpoint they have
# always had, supervised by init, exactly as they were before this file existed.
#
# The flash-next pack is the inverse: a child process this module starts (the main
# engine, `./strata-package.nix`'s `strata-server`, the IQ2_XS pack, the flags the old
# `./strata.nix` measured — its comments moved here because the config moved), with
# `stopUnits = ["strata.service"]` so the card is free before it binds :8080. No unit, no
# `Restart = always`: if the child dies, the next `ensure` from the router starts it again
# (the controller is idempotent by state), and until then the endpoint is honestly down.
#
# ## How `gw` reaches this box, and how far it can go
#
# One accepted key, with `restrict` and a **forced command**: the only program it can ever
# run is `/etc/llm-node/ctl`, which accepts three verbs and two pack ids and executes
# nothing else. `restrict` kills forwarding, pty, agent, X11 and user rc; the forced
# command kills choice. It is a deliberate deviation from "re-use the agent hop key", and
# rule 33 is the reason — the hop key is root on every machine on the LAN, and the router
# should hold something narrower. See `common/llm-hub-identity.nix`.
#
# **The account is the operator's, and the controller runs through `sudo -n`.** The engines
# run as root and the packs sit under a `0700` home, so the process that starts them has to
# be root. **So the account is not the boundary and the wrapper is**, and the honest
# comparison is with the hop key rather than with a perfect design: this key reaches one
# account on one box and can execute one file that knows three verbs, where the hop key is
# a root shell everywhere.
#
# ## The watchdog, and the one thing that must not happen here
#
# `infra-ai-resume-watch` restarts `strata.service` whenever it finds it down and no
# offload flag (`./offload.nix`). Mid-switch the unit is down *on purpose* — the controller
# stopped it to free the card — and a watchdog that restarts it puts two engines on one
# card, which is exactly the co-residency this box's OOM history is about. So the watchdog
# reads `/var/lib/llm-node/state.json` and leaves the card alone whenever the controller's
# state names a pack other than the unit-provided one. The gap that remains, recorded in
# `docs/follow-ups.md`: `just ai-pause` stops the *units* and cannot stop a controller-
# owned child, so pausing for a build while the flash pack is resident leaves ~50 GiB of
# engine running.
#
# ## Two things to re-verify before trusting a fresh box
#
# The model data is outside the store like every other pack here (it survives parking, GC
# and bumps because nothing hashes it), so the module cannot prove it is there — and a
# load that fails on a missing 10 GB file is a slow, confusing failure. Check with:
#
#   ls /home/leigh-admin/Strata/pack/iq2xs/index.txt \
#      /home/leigh-admin/Models/Qwen3.8-Flash-Next-GSQ-RCO-GGUF/IQ2_XS/*-0000?-of-00002.gguf \
#      /home/leigh-admin/Strata/mtp/rt
#   sudo -u root /run/current-system/sw/bin/llm-node packs        # what this box offers
#   sudo -u root /run/current-system/sw/bin/llm-node ensure qwen3.8-flash-next-iq2xs
#   curl -s -m 90 http://10.3.1.32:8080/health                    # and what answers
#   sudo -u root /run/current-system/sw/bin/llm-node ensure qwen4-35b-a3b-ultra
#
# and hand the router nothing until the last two agree. The 2026-12-05 compat receipt
# (pack loads on the current engine, 23 s to healthy) is in `machines/aibox/STRATA.md`.
{
  config,
  lib,
  pkgs,
  CRANE,
  strata,
  ...
}: let
  cfg = config.infra.llmNode;
  PACKS = import ./llm-node-packs.nix;
  ID = import ../../common/llm-hub-identity.nix;
  HOSTS = import ../../common/hosts.nix;

  P = PACKS.packs;
  flash = P."qwen3.8-flash-next-iq2xs";

  # The main engine + serve layer, built from the flake's `strata` input exactly as
  # `./strata.nix` builds it — the same callPackage with the same argument, so this is the
  # same derivation the unit's rollback path uses and the two cannot drift. The pack it
  # serves is the IQ2_XS one prepared 2026-10-05; it survived every engine bump since
  # (./STRATA.md's byte-identical receipts) and loads on the current one in 23 s
  # (measured 2026-12-05, this file's header).
  strataPkg = pkgs.callPackage ./strata-package.nix {
    src = strata;
  };

  # The ROCm 10 userspace runtime, when this box runs one — the same option `./strata.nix`
  # reads, read here rather than duplicated, because the flash engine and the Qwen4 engine
  # must load the same runtime or the card sees two worlds.
  rocm10 = pkgs.callPackage ./rocm10-runtime.nix {};

  # The API key both packs demand, read the same way `./strata.nix` reads it: gw injects
  # one key (`strataBearer = true` on the door's `strata-aibox.int` row), so a second key would
  # be a 401 on the door's path. Gated by name through `infra.buildTimeSecrets` already —
  # this is the same secret the unit's config embeds, not a new one.
  apiKey = builtins.readFile (config.sopsSecretText "strata_api_key");

  ggufDir = "/home/leigh-admin/Models/Qwen3.8-Flash-Next-GSQ-RCO-GGUF";
  modelDir = "/home/leigh-admin/Strata";
  packDir = "${modelDir}/pack/iq2xs";

  # The flash-next run config, in the shape `serve/server.py` reads — the flags are the
  # ones the old `./strata.nix` measured (git: 994453e^), and the comments that carried
  # their receipts moved here with them. `model_name` is the pack's id from
  # `./llm-node-packs.nix`, **not** a display name and not free: `common/llm-plans.nix`
  # joins the menu to what an engine reports by matching the id against the reported model
  # id, so renaming this string deletes a row from the menu while leaving the box healthy.
  flashConfig = pkgs.writeText "llm-node-qwen38-flash.json" (
    builtins.toJSON {
      exe = "${strataPkg}/bin/strata";
      args = [
        "--pack"
        packDir
        "--native"
        "${ggufDir}/IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00001-of-00002.gguf"
        "--ple-gguf"
        "${ggufDir}/IQ2_XS/Qwen3.8-Flash-Next-GSQ-RCO-IQ2_XS-00002-of-00002.gguf"
        # `direct`, stated out loud: the 28.8 GB PLE table read mapped (or through the page
        # cache) is 7x slower on this box's SATA-era SSD path and would put 28.8 GB in the
        # page cache of a box that runs with ~5 GiB available (the old config's comment,
        # kept because the measurement is still the reason; ./STRATA.md's "do not chase the
        # PLE table" still holds — waitA 0.24 ms, no I/O stall in the profile).
        "--ple-io"
        "direct"
        "--expert-profile"
        "${strataPkg}/share/strata/data/expert-profile.bin"
        # 4096 slots: ~5.7 GiB of GTT for the hot experts. The measured dial — 2048 frees
        # ~2.9 GiB of RAM for ~10% decode, 8192 leaves the box too tight to build on
        # (./STRATA.md's table); this is the figure the old config settled on and the one
        # the 2026-12-05 compat load reproduced (~50 GiB of RAM total).
        "--expert-cache"
        (toString 4096)
        # Explicit chunk, not "auto": auto may reach 16384 on gfx12, and this engine
        # reports gfx1030, so the only honest spelling of "what chunk do I run" is the
        # number. Measured 44.6 tok/s at 4096 and 46.0 at 8192 — the chunk is not what
        # limits prefill here, but asking for 8192 costs nothing.
        "--prefill"
        "8192"
        "--spec"
        "4"
        "--spec-min-p"
        "0.5"
        "--mtp"
        "${modelDir}/mtp/rt"
        "--max-context"
        (toString 262144)
        "--kv"
        "int8"
        "--kv-resident"
        "32768"
        # Parked conversations: a REPEATED prompt costs 1.2 s instead of 158 s
        # (checkpoint restore), a prompt that has GROWN costs the full read with `reused 0`
        # — parking matches identity, not prefix, so it is not the answer to long agent
        # contexts and never was (./STRATA.md, "Prefill 2.2x, and what the conversation
        # cache actually parks"). It stays on because it costs nothing until something
        # repeats, and 1536 MiB / 3 slots is the measured budget: one parked 13K-token
        # conversation is 436 MB, and the admit floor (2560 MiB default) means a running
        # build parks nothing — it degrades, never fails.
        "--conversation-cache-mib"
        "1536"
        "--conversation-cache-slots"
        "3"
        "--conversation-cache-min-tokens"
        "2048"
        # aibox has no PCIe link — the arena and the cache are the same DDR5 — so `direct`
        # (the grouped kernel reads the pinned arena through its device alias) deletes the
        # copy instead of staging it: waitB 6.95 -> 0.14 ms/window, and it takes the
        # in-graph copy path out of decode, which is the #884-class trigger. `dma` measures
        # the same speed but copies with SDMA, i.e. keeps the trigger — do not swap them
        # (strata-tune/run-arms-uma.sh, 2026-10-08). `--pcie-frac` deliberately unset: the
        # probe's 0.55 is not a link measurement here, yet the sweep says it is right
        # anyway (0.25 -> 8.1 tok/s, 0 -> 7.5, 1.0 -> 9.3, default -> 9.4).
        "--pcie-mode"
        "direct"
      ];
      cwd = "/var/lib/strata";
      tokenizer = "${packDir}/tokenizer";
      model_name = "qwen3.8-flash-next-iq2xs";
      log = flash.log;
      allowed_hosts = [
        "10.3.1.32"
        "strata-aibox.int.leighhack.org"
      ];
      api_key = apiKey;
      backend = "hip";
      lib_dirs = lib.optionals config.services.strata.rocm10Runtime ["${rocm10}/lib"];
      env = {
        # gfx1035 -> gfx1030: the card reports gfx1035, the engine is compiled for
        # gfx1030, and upstream's own Linux AMD packages draw the same arch line.
        HSA_OVERRIDE_GFX_VERSION = "10.3.0";
        HIP_VISIBLE_DEVICES = "0";

        # The mechanism is ROCr's, not the engine's (upstream #750/#920): on this iGPU
        # every GPU allocation is a KFD userptr over the same DDR5 as the pinned host
        # memory. The old flash config ran "0" (experts fully resident, nothing pinned);
        # that is the figure the 2026-12-05 compat load reproduced, so it stays.
        HSA_USERPTR_FOR_PAGED_MEM = "0";

        # The #267/#884 gfx1030 verify-stall mitigations, measured and kept: the adaptive
        # expert swaps' H2D copies done by a kernel instead of SDMA, which keeps the MMQ
        # prompt speed (unlike HSA_ENABLE_SDMA=0, 10-24% prompt) and 3-11% decode
        # (unlike disabling swaps with --adapt-every). ./STRATA.md owns the write-up.
        STRATA_HIP_ADAPT_KERNEL_COPY = "1";

        # The 2.2x: FP16 prompt GEMMs through rocBLAS, which is tuned only for FP16 on
        # gfx103x. Not bit-identical (upstream's own warning) — this is the number that
        # keeps the flash row on the menu at all (82.5 tok/s cold on an 8.8k prompt vs
        # q4lite's 37.9; ./STRATA.md, "Prefill 2.2x"). q4lite links no rocBLAS and cannot
        # take this switch, which is the whole prefill-gap story.
        STRATA_HIP_PROMPT_F16 = "1";
      };
    }
  );

  # The two packs, in the one form `crates/llm-node` reads. The Qwen4 pack names a
  # **unit**; the flash pack names a command the node owns and the unit to stop first.
  # `loadMs` is the measured cold cost, shown to whoever is choosing a row and never used
  # to choose one for them.
  packsJson = pkgs.writeText "llm-node-packs.json" (
    builtins.toJSON {
      packs = [
        {
          id = "qwen4-35b-a3b-ultra";
          argv = [];
          unit = "strata.service";
          log = P."qwen4-35b-a3b-ultra".log;
          loadMs = P."qwen4-35b-a3b-ultra".loadMs;
        }
        {
          id = "qwen3.8-flash-next-iq2xs";
          argv = [
            "${strataPkg}/bin/strata-server"
            "--engine"
            "strata"
            "--config"
            "${flashConfig}"
            "--host"
            "${HOSTS.aibox}"
            "--port"
            "8080"
          ];
          # The card has to be empty first, and `strata.service` is what occupies it for
          # the other pack. `Restart = always` is why stopping the *unit* is the only
          # correct move: killing the engine process would have systemd start it again
          # mid-switch — and a mid-switch start is two engines on one card.
          stopUnits = ["strata.service"];
          log = flash.log;
          loadMs = flash.loadMs;
        }
      ];
    }
  );

  # The forced command. Written by hand rather than generated from the option tree, because
  # what it guarantees is a *list*: three verbs, two pack ids, and anything else is a refusal
  # that quotes what it was given. Every path is absolute because sshd's environment is not
  # a shell profile, and `llm-node`'s own paths are passed explicitly rather than relying on
  # a default a future module edit could move.
  ctl = pkgs.writeShellScriptBin "llm-node-ctl" ''
    #!/bin/sh
    # The only thing the router's key can execute on this box. No shell, no globbing, no
    # eval: the argument list is compared against a fixed set and then handed over verbatim.
    set -u
    # The controller runs as root, through the account the key reached: the engines are root
    # processes and the packs are under a `0700` home. Absolute paths because sshd's PATH is
    # not a login shell's, and a tool that fails to start must read as "the router could not
    # reach this box", never as "this box is down".
    SUDO=/run/wrappers/bin/sudo
    NODE=/run/current-system/sw/bin/llm-node
    PACKS=${packsJson}
    STATE=/var/lib/llm-node/state.json
    case "$SSH_ORIGINAL_COMMAND" in
      "status")
        exec "$SUDO" -n "$NODE" status --packs "$PACKS" --state "$STATE"
        ;;
      "packs")
        exec "$SUDO" -n "$NODE" packs --packs "$PACKS" --state "$STATE"
        ;;
      "ensure qwen4-35b-a3b-ultra" | "ensure qwen3.8-flash-next-iq2xs")
        # shellcheck disable=SC2086
        exec "$SUDO" -n "$NODE" ensure "''${SSH_ORIGINAL_COMMAND#ensure }" --packs "$PACKS" --state "$STATE"
        ;;
      "")
        echo "llm-node-ctl: no command (expected: status | packs | ensure <pack>)" >&2
        exit 2
        ;;
      *)
        echo "llm-node-ctl: refused: $SSH_ORIGINAL_COMMAND" >&2
        exit 2
        ;;
    esac
  '';
in {
  options.infra.llmNode = {
    enable =
      lib.mkEnableOption ''
        the inference router's model controller on this box (llm-node)'';

    package = lib.mkOption {
      type = lib.types.package;
      default = CRANE.crate {
        pname = "llm-node";
        version = "0.1.0";
        member = "llm-node";
        # Transitive, and only the Nix build checks the list (AGENTS.md's `crane` note):
        # `json` for the pack and state files, `service` for argv. `libc` is the crate's own
        # dependency and comes through the normal cargo path.
        sharedCrates = ["json" "service"];
      };
      defaultText = lib.literalExpression "CRANE.crate { pname = \"llm-node\"; ... }";
      description = "The one-engine-at-a-time controller (crates/llm-node).";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        # The menu on `gw` and this box's declaration of what it can load are one fact with
        # two homes, so they are compared at build time — `common/check-llm-plans.nix` is the
        # same comparison from the other side, and this is the half that runs when somebody
        # deploys this box with the check skipped.
        assertion = (import ../../common/check-llm-plans.nix) == "ok\n";
        message = "common/llm-plans.nix disagrees with this box's ./llm-node-packs.nix, the machine table or the front door; the throw names the row.";
      }
      {
        # Both packs answer the same name on the same port, which is what lets the front
        # door's `strata-aibox.int` row serve either without knowing anything was swapped. That
        # is only true while `./strata.nix` still binds this address and port.
        assertion = HOSTS.aibox == "10.3.1.32";
        message = "infra.llmNode hardcodes the engines' 10.3.1.32:8080 (the address the front door's strata-aibox.int row proxies to); if aibox moved, the flash config above must move with it.";
      }
    ];

    environment.systemPackages = [cfg.package];

    environment.etc = {
      "llm-node/packs.json".source = packsJson;
      # The forced command, at a path that survives every rebuild: sshd is told to run
      # `/etc/llm-node/ctl`, and `environment.etc` repoints that name at the new store path on
      # activation. A store path in the authorized_keys line instead would silently stop the
      # router dead on the first rebuild, which reads as a broken network (rule 32's lesson).
      "llm-node/ctl".source = "${ctl}/bin/llm-node-ctl";
    };

    # The router's key, in the operator account's `authorized_keys` — the one mechanism here
    # that demonstrably writes the file (`common/users.nix`'s list, which this appends to via
    # the usual list merge; nothing hand-written in that account's `authorized_keys` survives a
    # switch either, so a key added here or there, not in both).
    #
    # `restrict` first, then the forced command. The path named is `environment.etc`, a name
    # that survives every rebuild: a store path in this line would stop the router dead on
    # the first upgrade, which reads as a broken network — the lesson `common/ssh-hop.nix`
    # records for the client half.
    users.users.leigh-admin.openssh.authorizedKeys.keys = [
      ''restrict,command="/etc/llm-node/ctl" ${ID.publicKey}''
    ];

    # Where the controller writes its record of what ran. Not a `StateDirectory`: `llm-node`
    # is invoked over ssh and is not a unit, so nothing would create this for it, and a
    # controller that cannot write its state reports `idle` about a box running a model.
    # `./offload.nix`'s watchdog reads the same file to know whose card it is.
    systemd.tmpfiles.rules = ["d /var/lib/llm-node 0755 root root - -"];
  };
}
