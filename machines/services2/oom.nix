# MODULE — services2's memory-pressure policy.
#
# The kernel OOM killer runs after reclaim has failed. It has no policy for SSH.
# earlyoom runs earlier and can make a different choice. This module makes the
# cheap failure the build, not the login path:
#
# * earlyoom acts on available RAM even while swap is free. The swap thresholds
#   at 100% make the memory threshold the only gate. SIGTERM starts at 10% of
#   available RAM; SIGKILL starts at 5%.
# * sshd, sshd-session and PID 1 are ignored by earlyoom. sshd and its
#   per-connection units also get OOMScoreAdjust=-1000, so the kernel OOM killer skips them too.
# * Build processes and inference engines are preferred victims. The build daemon is capped at 4 GiB
#   throttled and 6 GiB refusing, with two jobs. A build that needs more fails
#   as a build instead of taking the box down.
# * The kernel is not allowed to panic on OOM. The engine remains killable, and
#   its existing restart policy can bring it back. The Coder unit has a 28 GiB
#   backstop and an explicit OOM score; `earlyoom` acts before that backstop.
#   A 64 GiB upgrade is the comfortable configuration, not another threshold.
{lib, ...}: {
  services.earlyoom = {
    enable = true;
    freeMemThreshold = 10;
    freeMemKillThreshold = 5;
    freeSwapThreshold = 100;
    freeSwapKillThreshold = 100;
    extraArgs = [
      "--ignore"
      "^(sshd|sshd-session|systemd)$"
      "--prefer"
      "(^|/)(rustc|cargo|cc|ld|nix|nix-build|nix-store|strata|strata-server|strata-inkling|llama-server|bel-server)$"
    ];
  };

  systemd.services.sshd.serviceConfig.OOMScoreAdjust = -1000;
  systemd.services."sshd@".serviceConfig.OOMScoreAdjust = -1000;

  # The Coder engine is the largest workload on this box. The cap is a backstop,
  # not a sizing claim. `earlyoom` protects SSH and kills the engine first.
  systemd.services.strata = {
    startLimitIntervalSec = lib.mkOverride 0 300;
    unitConfig.StartLimitBurst = 3;
    serviceConfig = {
      MemoryHigh = "24G";
      MemoryMax = "28G";
      OOMScoreAdjust = 1000;
      RestartSec = lib.mkOverride 0 "30";
    };
  };

  nix.settings.max-jobs = 2;
  systemd.services.nix-daemon.serviceConfig = {
    MemoryHigh = "4G";
    MemoryMax = "6G";
  };

  boot.kernel.sysctl."vm.panic_on_oom" = 0;
}
