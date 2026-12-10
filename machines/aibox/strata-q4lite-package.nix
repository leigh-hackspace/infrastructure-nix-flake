# strata-q4-lite: Strata's standalone Qwen4-35B-A3B engine, built from the SAME flake
# `strata` input as ./strata-package.nix (AGENTS.md rule 2 — one recipe per engine, but
# these are two programs, not two copies).
#
# Why this is a separate derivation and not a target of the main engine build:
# upstream ships it as its own CMake project at `engine/src/q4lite/` ("Standalone like
# src/ling32"), and it is NOT added by add_subdirectory from engine/CMakeLists.txt — the
# release packages it apart (`strata-q4-lite-0.1.74-linux-x86_64-hip-rx6000.tar.gz` and
# friends, Strata 0.2.26, 2026-12-04: the day Qwen4-35B-A3B shipped). It compiles Ling's
# generic S_K kernels plus the Flash-Next kernels at the `q4_lite` geometry, so it needs
# neither rocBLAS nor hipBLAS — only the HIP runtime — which makes it a *smaller* build
# than the flash_next engine beside it.
#
# The card: identical trick to ./strata-package.nix. rocminfo reports gfx1035, the tree
# accepts gfx1030 (RDNA2, same wave32 + 64 KiB LDS + v_dot4_i32_i8 ISA — and upstream's
# own Linux AMD packages are per-arch exactly this way: hip-rx6000 for gfx1030/1031), so
# the kernels are compiled for gfx1030 and ./strata.nix sets
# HSA_OVERRIDE_GFX_VERSION=10.3.0 for the runtime.
#
# Upstream's own caveat, recorded here so nobody rediscovers it: the Qwen4 decode/prefill
# speed-up macros (STRATA_Q4_OPT) are CUDA-only — "a HIP q4_lite build … compiles the text
# it had" (engine/cmake/strata_geometry.cmake) — and the release notes say the Linux AMD
# packages were compile-checked, with runtime evidence on RX 6700 XT (also gfx1030) and
# R9700 (RDNA4). ./STRATA.md's 2026-12-05 section is this box's measurement.
#
# The serve layer is NOT here: `strata-server` (python -m serve.server) still comes from
# ./strata-package.nix, and its qwen4_kind/qwen4_dialect modules turn this binary plus the
# run config in ./strata.nix into the engine's argv (strata_control/qwen4_family.py's
# STRATA_BUILD_FLAGS / STRATA_SERVE_FLAGS tables are the contract — the engine exits 2 on
# any flag it does not know, so the serve layer, not this file, decides the command line).
{
  lib,
  stdenv,
  cmake,
  rocmPackages,
  zstd,
  # The upstream Strata source tree (the flake's `strata` input, flake = false: the tree's
  # store path). The CMake project is at engine/src/q4lite within it.
  src,
  hipArch ? "gfx1030",
}:
stdenv.mkDerivation (finalAttrs: {
  pname = "strata-q4-lite";
  # Same convention as ./strata-package.nix: the input floats on upstream main, the tree
  # is what it is locked to; the version lives in engine/CMakeLists.txt (0.1.74.2 at the
  # 2026-12-04 lock) and the binary prints it (`strata-q4-lite --version`).
  version = "unstable";

  inherit src;

  # The two patches this flake applies to the engine.  `patches/strata-q4lite-prefill-q8.patch` is the
  # MoE prefill probe from ./STRATA.md's "2026-12-05 (evening): the kernel deep dive, part 2" — Q8_1
  # activations through the dp4a grouped-expert kernels, which is the one prefill win measured on this card:
  # **-6.8% prefill (208.65 vs 223.96 s), moe_routed -21.5%, quality 5/5** on five greedy prompts against
  # the float path, arithmetic-neutral in class (it moves a borderline token, it does not corrupt an answer).
  # It is applied here rather than carried as an override input because it is *deployed*, not measured, and an
  # override is invisible to everyone but the person who typed it.  Off by default in the patch itself: the
  # engine only takes the path when the unit sets `STRATA_Q4_PF_Q8=1` (./strata.nix) — that line and this one
  # are the switch, and either alone is a no-op.
  #
  # **Rewired 2026-12-09 for the 0.1.75.2 bump (`7f7dda38`)**: upstream merged the PR candidate's kernels
  # (the `grouped_gu_q8` / `grouped_dn_q8` entry points and the `moe_routed` branch that calls them) but wired
  # them for CUDA only — the `I.xr_q8` / `I.act_q8` buffers are allocated under `!STRATA_USE_HIP`, so on HIP
  # the merged branch is dead code and the old three-file patch no longer applied (and would have duplicated
  # the merged kernels had it fuzzed in).  The patch is now one file, `q4_engine.cu`: it adds the
  # `STRATA_Q4_PF_Q8` env read, a staged buffer, and the call into the *merged* kernels from the scalar
  # grouped branch — the HIP half upstream did not merge.  The measurement above is of this arithmetic
  # (quant_q8 -> the same dp4a grouped kernels); it has not been re-run against 0.1.75.2's kernel rework.
  #
  # `patches/strata-q4lite-rdna23-gfx1030.patch` is the **card-guard relaxation** that lets the merged
  # `STRATA_RDNA23` RDNA2 prompt kernels run on this iGPU at all.  Upstream's guard (2026-12-06 `556a2d980`,
  # merged `8564233ae`, already inside this flake's `7f7dda38` pin — so this is a patch, not an update) accepts
  # only an *non-integrated* `gfx1031` naming itself "RX 6700 XT", or a `gfx1100` "RX 7900 XT"; the 660M is
  # `integrated` and reports `gfx1030` under `HSA_OVERRIDE_GFX_VERSION=10.3.0`, so `STRATA_RDNA23=1` alone
  # prints `refused on device 0`.  The guard lives in **two** copies (`engine/src/q4lite/q4_rdna23.cu` and
  # `engine/include/strata/core/rdna23_opt.hpp`) and both must agree, so both are relaxed behind one new
  # variable, `STRATA_RDNA23_ALLOW_GFX1030=1`, and upstream's answer is byte-identical when it is unset.
  # Measured 2026-12-10 on the deployed argv through the serve layer, one 6.9k-token cold read per arm, same
  # binary both arms and three env lines apart: **prefill 40.9 -> 50.0 / 50.1 tok/s (+22%, 179 s -> 149 s)**.
  # **The cost, and why it is accepted**: `decode-400` reads **16.5 -> 10.2 tok/s (-38%)**.  Relaxing only the
  # `.cu` copy was measured too (+17% prefill, 16.6 -> 10.5 tok/s decode), so the loss is not the main
  # engine's `rdna23_rx6700xt()` branches and no env undoes it: on HIP `opt.tc_min_n` is forced to 0 by
  # `kTcDefault = 0` (`q4_engine.cu:397`) and line 428 then raises the global `g_dense_tc_min_n` to 16 with no
  # CLI to pin it.  This is therefore a prefill-for-decode trade, taken deliberately because prefill is this
  # box's wall (~40 tok/s, so a 20k-token prompt is ~8 min) and the operator asked for prefill first; the
  # kill switch is the three `STRATA_RDNA23*` lines in ./strata.nix, and the patch alone is a no-op.
  # Upstream offered exactly this as "a gfx1030 gate PR (dense kernel only) with a proper quality check"
  # (Niko1221/Strata#8206, 2026-12-08) — that PR, not this patch, is the durable fix.
  patches = [./patches/strata-q4lite-prefill-q8.patch ./patches/strata-q4lite-rdna23-gfx1030.patch];

  # The standalone project inside the tree; the cmake setup hook runs
  # `mkdir -p build; cd build; cmake $cmakeDir`, so this is relative to `build/`, i.e.
  # from the source root's subdirectory (same shape as ./strata-package.nix's ../engine).
  cmakeDir = "../engine/src/q4lite";

  nativeBuildInputs = [
    cmake
  ];

  buildInputs = [
    rocmPackages.clr # find_package(hip CONFIG REQUIRED) -> hip::host
    zstd # the .strata reader's decompression; without it the build silently takes the vendored static copy, so name it
  ];

  cmakeFlags = [
    "-DQ4LITE_HIP=ON"
    "-DQ4LITE_HIP_ARCH=${hipArch}"
    "-DCMAKE_HIP_COMPILER=${rocmPackages.clr.hipClangPath}/clang++"
    "-DCMAKE_PREFIX_PATH=${
      lib.makeSearchPath "lib/cmake" [
        rocmPackages.clr
      ]
    }"
  ];

  installPhase = ''
    runHook preInstall
    mkdir -p $out/bin
    install -Dm755 strata-q4-lite $out/bin/strata-q4-lite
    # The two-second guard, in the spirit of ./strata-package.nix's import check: the
    # binary must run and name its version. Needs no card and no model.
    $out/bin/strata-q4-lite --version
    runHook postInstall
  '';

  passthru = {
    inherit hipArch;
  };

  meta = {
    description = "strata-q4-lite: Strata's Qwen4-35B-A3B (.strata Compact/Balanced/Ultra) engine (HIP/${hipArch})";
    homepage = "https://github.com/Niko1221/Strata";
    license = lib.licenses.mit;
    platforms = ["x86_64-linux"];
    mainProgram = "strata-q4-lite";
  };
})
