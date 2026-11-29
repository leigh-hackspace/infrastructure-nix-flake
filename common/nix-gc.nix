# MODULE — NixOS module; in a machine's module list or a directory's imports, never read as data.
# Garbage collection and store optimisation, on every box that asks for it.
#
# **What this file used to be part of.** Until 2026-11-23 this was the live half of
# `common/build-farm.nix`, which also carried the fleet's remote-building config (aibox
# as the network's builder) and the ssh pins that hop needed. The builder half is
# **withdrawn** — every box builds for itself again, because the one thing that made a
# central builder attractive (evaluation building) was closed by `common/crane.nix`'s
# content-keyed `Cargo.lock`, and the RAM that made aibox a good builder is strata's
# (machines/aibox/STRATA.md). `./ssh-hop.nix`'s footer is what it would take to want
# delegation back. What is left here is the half that was never about builders.
#
# Why it is still a module of its own: the crane dependency derivations
# (`common/crane.nix`) accumulate in every store **on purpose since 2026-11-29** —
# `keep-outputs` below is what makes them survive the collector, because the other
# alternative (letting them go and rebuilding them) was measured at ~16 minutes per
# deploy — and services1's root is the tightest on the network and it is the one a
# `just check-build` fills (docs/nix-dev-workflow.md, "disk headroom").
#
# GC deletes old *system* generations, which is safe for auto-rollback: `system-good` is
# a separate profile (`/nix/var/nix/profiles/system-good`) and therefore its own GC root,
# so the generation the rollback timer would switch to cannot be collected by
# `--delete-older-than` on the `system` profile.
#
# Nothing here touches `nixbld`: `common/nixbld.nix` owns that invariant and refuses any
# account added to the build-user pool, and this file has no opinion about it.
{
  config,
  lib,
  ...
}: let
  cfg = config.infra.nixGc;
in {
  options = {
    infra.nixGc.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Automatic nix garbage collection and store optimisation (unreachable paths only).";
    };
  };

  config = {
    nix.gc.automatic = cfg.enable;
    # `nix-collect-garbage` has no `--max-age` (only `--delete-older-than` / `--delete-old`),
    # so the earlier `--max-age 30d` made nix-gc.service fail on every run.
    #
    # Deleting old *system* generations is safe for auto-rollback: `system-good` is a
    # separate profile, so it is its own GC root and this cannot collect the generation the
    # rollback timer would switch to.
    nix.gc.options = "--delete-older-than 30d";
    nix.optimise.automatic = cfg.enable;

    # **Keep the outputs of kept derivations, or the GC eats the build cache every
    # night.** This is the single most expensive setting in the fleet, measured
    # 2026-11-29: with the default `false`, a read-only dry run on services1 marked
    # **1,396 paths dead, 1,046 of them the dependency layer** — `crates-workspace-deps`
    # (196 MB nar / 496 MB of closure), all three `*-web-deps` (107 MB each), every
    # `vendor-cargo-deps` and 1,028 vendored crate paths. The 03:15 run deleted them
    # (`1309 store paths deleted, 3.6 GiB freed`), and the 12:01 deploy rebuilt ~16
    # minutes of work whose `.drv` files had been in the store since 2026-11-15.
    # With `true`: **28 dead paths, 0 dependency-layer paths.**
    #
    # Why it bites here and not on a desktop: a crane `cargoArtifacts` derivation is
    # build-time only — nothing in a system closure references it — so it is
    # unreachable the moment a profile stops referencing the build, and the manual's
    # default behaviour is to keep only *runtime* dependency outputs. The `.drv`
    # survives (`keep-derivations` defaults to true), which is what makes the loss so
    # confusing: the derivation is right there, only its output is gone.
    #
    # Scoped to `cfg.enable` deliberately: the router does not collect its store at
    # all (`infra.nixGc.enable = false`, `flake.nix`'s module-list note), and this
    # setting is only meaningful next to a collector.
    #
    # The cost is disk, and it is bounded and visible: ~1 GB per box of dependency
    # artifacts stop being collected (`nix.optimise` already hard-links the ~1,000
    # near-identical crate copies — 21.1 GiB saved on services1). Re-measure with
    # `du -sh /nix/store` and `sudo nix-store --gc --print-dead | wc -l` a week after
    # a switch; the escape hatch if a root ever gets tight is
    # `sudo nix-collect-garbage` with `--option keep-outputs false`.
    nix.settings.keep-outputs = lib.mkIf cfg.enable true;
  };
}
