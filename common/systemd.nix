# HELPER — function of {lib} returning the shared systemd-unit helpers; handed to every module as INFRA by flake.nix.
# Shared systemd unit helpers.
#
# Handed to every module through the flake's `specialArgs` as `INFRA` (see
# flake.nix), so the house "never give up" restart policy has one definition
# instead of a hand-copied pair of lines — and a comment explaining why — in
# every unit file.
{lib}: {
  # Wrap a systemd.services.<name> definition written in this repo with the
  # "never give up" policy: Restart=always plus startLimitIntervalSec=0.
  #
  # The two halves live in different places and that is the whole trap:
  # Restart/RestartSec belong in `serviceConfig`, the rate-limit knobs on the
  # unit itself (`systemd.services.<name>.startLimitIntervalSec`).  Writing only
  # the first half — which is what six units here did — leaves systemd's default
  # start rate limit (5 starts in 10 s) in force, so the unit is permanently
  # stopped after a handful of quick failures: exactly what happens to anything
  # still waiting for the NAS to come back after a power cut.
  #
  #   systemd.services.foo = INFRA.mkNeverGiveUp {
  #     description = "...";
  #     serviceConfig.ExecStart = "...";
  #   };
  #
  # Any Restart/RestartSec in the definition is replaced, so call sites must not
  # set them.
  mkNeverGiveUp = def:
    def
    // {
      startLimitIntervalSec = 0;
      serviceConfig =
        (def.serviceConfig or {})
        // {
          Restart = "always";
          RestartSec = def.serviceConfig.RestartSec or "5s";
        };
    };

  # The same policy applied to a unit defined by a nixpkgs module
  # (oci-containers' podman-* units, nginx, ...), where the module already chose
  # a Restart policy — and sometimes a rate limit — that has to be beaten,
  # hence mkOverride 0 on all three.
  #
  #   systemd.services = lib.mapAttrs' ... (name: _:
  #     lib.nameValuePair "podman-${name}" INFRA.mkNeverGiveUpOverride);
  #
  # **`mkForce` is not enough, and the failure is an eval error rather than a quiet
  # loss.** Measured 2026-12-03, the first time this was applied to `postgresql`: that
  # module gives its unit its own `StartLimitIntervalSec` (605, its retry window) the same
  # way nginx's gives 60, and matching either at `mkForce` is a *conflict* — `The option
  # systemd.services.postgresql.unitConfig.StartLimitIntervalSec has conflicting definition
  # values` — which aborts the evaluation instead of letting the module win.  The reason is
  # that `startLimitIntervalSec` is an **alias** for `unitConfig.StartLimitIntervalSec`, and an
  # override does not survive the alias, so `mkForce` arrives at the real option at the same
  # priority as whatever the module set — and equal priorities do not tie here, they refuse to
  # build.  So this names the **real** option, and does it at `mkOverride 0`, the primitive
  # under `mkForce`, which is the only priority measured to beat both.  (`lib.mkVMForce` is the
  # name this repo would have reached for; it no longer exists in this nixpkgs, and the eval
  # error names `mkForce` as the closest thing it has.)  That means no nixpkgs module can keep
  # its own rate limit or restart policy under this override, which is the point: a unit this
  # repo wraps is a unit this repo has decided must never stop trying, whichever priority it
  # arrived at.
  mkNeverGiveUpOverride = {
    unitConfig.StartLimitIntervalSec = lib.mkOverride 0 0;
    serviceConfig = {
      Restart = lib.mkOverride 0 "always";
      RestartSec = lib.mkOverride 0 "5s";
    };
  };
}
