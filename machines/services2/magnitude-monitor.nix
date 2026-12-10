# MODULE — the Magnitude residency & speed page (crates/magnitude-monitor), the one
# place that renders the expert bank, the per-request decode and the SSD-per-token
# number that says whether a request reached the drive at all.
#
# WHY THE PROBE RUNS AS `leigh-admin`, not root
#
# Finding the app's port means reading the inference supervisor's `/proc/<pid>/environ`
# for `MAGNITUDE_ICN_AUTH_TOKEN` (`crates/magnitude-monitor/src/engine.rs` explains why
# that and only that — the token is bound to a per-boot instance id, so no file on disk
# holds a reusable secret).  `/proc/<pid>/environ` is `0400` and owned by the process's
# user: **only root or `leigh-admin` can read it**, and `leigh-admin` is the narrower of
# the two and already owns `~/.magnitude/logs/inference.log`.  So both units are
# `User=leigh-admin` and the state lives in `StateDirectory=magnitude-monitor`, which
# systemd creates owned by that user — no root file for the page to be granted read on
# (rule 28's question never arises) and no secret in any store path.
#
# WHY TWO UNITS, AND WHY NEITHER ONE IS THE OTHER'S FAILURE MODE
#
# `--probe` is a timer and `--serve` is a service, so a hung engine read cannot take the
# page down and a page crash cannot stop the history.  The serve unit reads only the
# state file, never the socket, so `ss -ltnp` and `curl` run on exactly one schedule.
# When the timer's read fails, the snapshot keeps the block's own `asked_unix` and the
# page says so (rule 31: keep the last known value and name which of the two you are
# serving).
#
# WHY THE BIND IS THE LAN ADDRESS, AND WHY THE NAME IS NOT `magnitude.int`
#
# The server binds `0.0.0.0` and the gate is `common/front-door.nix`'s `lan` ACL, exactly
# like `machines/aibox/frigate-monitor.nix`.  It did not used to: the binary *refused* a
# non-loopback bind (`--bind 0.0.0.0` exited 2, "the page is reached through the front
# door"), and that sentence was true of a same-box proxy and false of this one — the front
# door runs on `gw`, so the row's `http://10.3.1.21:8214` could only ever answer 502.  The
# rule-24 rows, the DNS table and the `asked_unix` provenance were all correct; the socket
# behind them was unreachable, which no eval can see and only a request to the URL can.
# The page renders no secret (the token is read from `/proc` at ask time and never
# printed), so the row's ACL is the gate.  `magnitude.int` stays the inference proxy's
# name, which is what the agent dials — the page is `magnitude-status.int`, a second row
# in `common/int-dns.nix` (rule 14), because repointing an inference name at a monitor
# would take down the box's main job.
{
  config,
  lib,
  pkgs,
  CRANE,
  ...
}: let
  cfg = config.services.magnitude-monitor;

  monitor = CRANE.crate {
    pname = "magnitude-monitor";
    version = "0.1.0";
    member = "magnitude-monitor";
    # `common-web` for the page server and the `--status` client; `common-json` for the
    # parser the snapshot reader shares with the engine's own answers; `common-service`
    # for `arg` and `is_loopback`.
    #
    # **All four, named, because `sharedCrates` is hand-maintained and transitive**
    # (`docs/building-rust-code.md`): `cargo build` in the workspace resolves a path
    # dependency whatever this list says, so `main.rs` importing `common_service::arg`
    # built clean locally and failed under crane with `no arg in the root` — the one
    # difference between the two build systems that this list is the only guard on.
    # `ctime` is the fourth: `history.rs` calls `epoch_date` to name the day file, and its
    # absence would be a crane-only build failure nothing else catches.
    sharedCrates = ["json" "web" "service" "ctime"];
  };

  # The paths the crate takes as absolute arguments (never PATH), like every other unit
  # here.  `ss` is `iproute2`; `curl` is the only child process the probe runs.
  curl = "${pkgs.curl}/bin/curl";
  ss = "${pkgs.iproute2}/bin/ss";
in {
  options.services.magnitude-monitor = {
    enable = lib.mkEnableOption "the Magnitude residency & speed page";

    bind = lib.mkOption {
      type = lib.types.str;
      default = "0.0.0.0";
      description = "Address the page listens on — routable from the front door, which holds the gate.";
    };

    historyDays = lib.mkOption {
      type = lib.types.int;
      default = 90;
      description = ''
        Whole day files to keep in `StateDirectory=magnitude-monitor`, pruned oldest first
        by each probe. At ~0.9 MB/day the default is under 100 MB, and because a day is the
        unit of retention, `ls /var/lib/magnitude-monitor` is the coverage map.
      '';
    };

    prefillProbeEverySeconds = lib.mkOption {
      type = lib.types.int;
      default = 900;
      description = ''
        Seconds between <i>measured</i> prefill probes (`max_tokens: 1`, uncached, timed
        client-side). The engine log cannot state a prefill rate — `prompt.ms` counts only
        the uncached suffix while `input.tokens` counts the whole prompt — so the number on
        the page comes from this probe. Each pass costs about 2 s of inference; `0`
        disables it and the page then shows a dash rather than a stale figure.
      '';
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 8214;
      description = "Loopback port the page listens on (the front door proxies it).";
    };

    log = lib.mkOption {
      type = lib.types.str;
      default = "/home/leigh-admin/.magnitude/logs/inference.log";
      description = "The engine's request log — the only source of per-request decode and SSD-per-token.";
    };

    probeIntervalSec = lib.mkOption {
      type = lib.types.int;
      default = 60;
      description = "Seconds between bank reads. Bounded by the crate's own --timeout.";
    };
  };

  config = lib.mkMerge [
    # This machine-specific module exists for the service; on by default.
    {services.magnitude-monitor.enable = true;}

    (lib.mkIf cfg.enable {
      # The file both units share: written by the timer, read by the server. Owned by
      # `leigh-admin`, and it holds no secret — the token is read from `/proc` at ask
      # time and is never written anywhere (see the crate's `engine.rs`).
      systemd.services.magnitude-monitor-probe = {
        description = "Magnitude expert-bank and VRAM residency probe";
        # `after`, and **not** `wants`/`requires` — measured 2026-12-10, in the one shape only
        # a second engine on this card can expose. The probe's timer fires every
        # `probeIntervalSec` (60 s), and a oneshot with `Requires=magnitude.service` *starts*
        # its subject when it is stopped. `./llm-node.nix`'s packs carry
        # `stopUnits = [ "magnitude.service" ]` precisely so one card has one owner, and
        # `magnitude.service`'s own `ExecStartPre` step 0 is `+llm-node stop` (`./magnitude.nix`
        # explains why that is not a `Conflicts=`) — so on the next tick the timer pulled
        # Magnitude back up, Magnitude's pre-stop stopped the controller's child, and the pack
        # the router had just asked for died 30–60 s into its load on `SIGTERM` from
        # `llm-node stop` (three runs of `qwen3.8-flash-next-q2_0`, 2026-12-10; the same trap
        # applies to `inkling-2-mini` and `qwen4-35b-a3b-balanced`, whose cold loads are also
        # longer than one interval, so the row that exposed it is new but the bug is not).
        # A monitor must observe its subject, never start it: the absent-engine path this
        # module already documents — "when the timer's read fails, the snapshot keeps the
        # block's own `asked_unix` and the page says so" (rule 31, above) — is exactly what a
        # stopped engine should record. `after` stays, so a read that *does* happen still lands
        # after the engine's own start.
        after = ["magnitude.service" "network-online.target"];
        wants = ["network-online.target"];
        requires = [];
        serviceConfig = {
          Type = "oneshot";
          User = "leigh-admin";
          # `users`, not `leigh-admin`: there is **no group of that name on this box** (the
          # user's primary group is `users`, which is why `magnitude.nix` says the same), so
          # `Group = "leigh-admin"` failed activation with `216/GROUP` — `Failed to determine
          # credentials for group 'leigh-admin': Unknown group` — after a clean build.
          Group = "users";
          StateDirectory = "magnitude-monitor";
          NoNewPrivileges = true;
          PrivateTmp = true;
          # The engine's own `Restart=always` is the recovery; this unit's only job is to
          # record what it saw, including `http_status` when the socket answers wrongly.
          TimeoutStartSec = 45;
          # `--state` is a required argument here, never a default: an agent that forgets
          # it silently writes the crate's `/var/lib/…` path, which this unit's
          # `StateDirectory` does own but which is not where a hand-run probe should write.
          # `--history` is named the same way and for the same reason — the crate defaults
          # it to *off* (an empty string means "keep nothing"), so a unit that omitted the
          # flag would silently stop recording instead of guessing a directory.
          ExecStart = lib.concatStringsSep " " [
            "${monitor}/bin/magnitude-monitor"
            "--probe"
            "--state"
            "/var/lib/magnitude-monitor/snapshot.json"
            "--history"
            "/var/lib/magnitude-monitor"
            "--history-days"
            "${toString cfg.historyDays}"
            # The prefill rate is <i>probed</i>, not derived: `input.tokens ÷ prompt.ms`
            # spread 741–472,918 tok/s because the log has no cached-token field (see
            # `crates/magnitude-monitor/src/prefill.rs`). The probe spends GPU time — one
            # `max_tokens: 1` completion per cadence, ~1.7 s at 2K tokens — so the flag
            # defaults to `0` (never) in the binary and this unit opts in.
            "--prefill-probe-every"
            "${toString cfg.prefillProbeEverySeconds}"
            "--log"
            cfg.log
            "--curl"
            curl
            "--ss"
            ss
            "--timeout"
            "12"
          ];
        };
      };

      systemd.timers.magnitude-monitor-probe = {
        description = "Periodic Magnitude expert-bank residency read";
        wantedBy = ["timers.target"];
        timerConfig = {
          OnBootSec = "30";
          OnUnitActiveSec = "${toString cfg.probeIntervalSec}s";
          # A box that was down through a drift event should still record the first
          # reading it can get, rather than waiting a full interval after boot.
          Persistent = true;
        };
      };

      systemd.services.magnitude-monitor-serve = {
        description = "Magnitude residency & speed page (loopback; the front door is the path in)";
        after = ["magnitude-monitor-probe.service" "network-online.target"];
        wants = ["magnitude-monitor-probe.service" "network-online.target"];
        serviceConfig = {
          User = "leigh-admin";
          Group = "users";
          StateDirectory = "magnitude-monitor";
          NoNewPrivileges = true;
          PrivateTmp = true;
          ProtectSystem = "strict";
          # A render loop is the only thing this process does, so a crash is a bug and
          # forever is the right restart policy.
          Restart = "always";
          RestartSec = "5";
          ExecStart = lib.concatStringsSep " " [
            "${monitor}/bin/magnitude-monitor"
            "--serve"
            "--bind"
            cfg.bind
            "--state"
            "/var/lib/magnitude-monitor/snapshot.json"
            "--log"
            cfg.log
            "--port"
            (toString cfg.port)
          ];
        };
      };

      systemd.services.magnitude-monitor-serve.wantedBy = ["multi-user.target"];
      # The probe is deliberately **not** `wantedBy multi-user.target`: the timer owns it
      # (`OnBootSec=30`, `Persistent=true`), so a stage-2 start would be a second read per
      # boot racing the first sample into the same file.
    })
  ];
}
