# strata-q4-lite (CUDA/sm_86): Strata's standalone Qwen4-35B-A3B engine for services2's
# RTX 3060 — the build shape **no other box in this fleet makes**, and the reason this file
# exists next to `machines/aibox/strata-q4lite-package.nix` rather than replacing it.
#
# ## The one line that is the whole point: `-DSTRATA_ENABLE_CUDA=ON`
#
# `engine/src/q4lite/CMakeLists.txt` sets `STRATA_GEOMETRY "q4_lite"` itself and defaults
# `Q4LITE_CUDA_ARCH` to `86` — this card exactly — and selects CUDA when `Q4LITE_HIP` is
# OFF (also the default). But it never sets `STRATA_ENABLE_CUDA`, and
# `cmake/strata_geometry.cmake` gates the Qwen4 speed-ups on all three conditions:
#
#     if(NOT STRATA_GEOMETRY_FILE AND STRATA_GEOMETRY STREQUAL "q4_lite"
#        AND STRATA_ENABLE_CUDA AND NOT STRATA_ENABLE_HIP)
#       add_compile_definitions(STRATA_Q4_OPT=1)
#     endif()
#
# (verbatim at this input's pin `f60fcb31`, with upstream's own comment: "The CUDA build only
# (-DSTRATA_ENABLE_CUDA=ON): a HIP q4_lite build … and a Metal / SYCL / CPU-only q4_lite build
# compile the text they had (the fused router kernel `native_router_topk_logits` exists in
# `kernels/cuda/native_router.cu` only)"). So the documented one-liner
# `cmake -S engine/src/q4lite -DQ4LITE_CUDA_ARCH="86"` builds a CUDA binary with `STRATA_Q4_OPT`
# **undefined** — a silently un-fast Qwen4 engine, which is the failure mode this header
# exists to prevent. `-DSTRATA_ENABLE_CUDA=ON` below is what makes the macro land, and it is
# the only reason to prefer this box over `aibox`'s HIP build for this model.
#
# **Measured 2026-12-06 — both arms built from this file at the same lock:**
#
# ```
# grep -aoc 'STRATA_Q4_OPT' <this package's binary>  -> 1
# grep -aoc 'STRATA_Q4_OPT' <one-liner's binary>     -> 0   (cmakeFlags = arch + Release only)
# both binaries: strata-q4-lite 0.1.75.0
# ```
#
# `STRATA_Q4_OPT` is the run-time kill-switch name upstream documents ("`STRATA_Q4_OPT=0` in the
# environment switches them off at run time"), so the string is emitted only inside the macro's
# `#if` — 1 vs 0 is the receipt that the gate fired. **`--version` cannot tell the two binaries
# apart** (both print `0.1.75.0`), so unlike every other engine fact in `STRATA.md`, this one is
# not answerable from the banner: grep the binary.
#
# ## Why this box and not aibox
#
# aibox's measurement is the model's, not the card's: **36.7-40.5 tok/s prefill**, a
# *structural* regression against flash_next's 82.5, because "q4lite links no rocBLAS/hipBLAS
# at all" and RDNA2 has no tensor-core path (`machines/aibox/STRATA.md`, "Prefill is the
# regression, and the reason is structural"; upstream `Niko1221/Strata#8206`). The `q4_opt.hpp`
# macros this build compiles are CUDA-only and `q4_prefill.hpp`'s family is "weights decoded to
# exact fp16 integers, activations split into fp16 terms, **tensor cores accumulate fp32**" —
# i.e. the fast path needs an Ampere-or-newer NVIDIA card, and services2 holds the fleet's only
# one that Strata supports (services3's GTX 1080 Ti is sm_61, a special case its
# `strata-package.nix` header exists to defend). Keep aibox on `Ultra` for capacity; this is the
# speed seat. Neither box's build is a copy of the other: same input, same source dir, two
# backends (rule 2 is about copies, and this is a second program on a second backend).
#
# ## What is deliberately NOT carried from aibox's package
#
# `machines/aibox/patches/strata-q4lite-prefill-q8.patch` is the RDNA2 probe: gfx1030's int8
# grouped-expert path (`q4_moe_i8_direct.inc`) is `#if defined(__GFX11__) || defined(__GFX12__)`
# and an empty shell there, so the probe hand-fed Q8_1 activations into the dp4a kernel to get
# -6.8% prefill. CUDA has neither hole — `STRATA_Q4_OPT` brings the fused CUDA router and the
# ported prefill path, and `q4_moe_i8_direct.inc` compiles for `__GFX11__`/`__GFX12__` **and**
# the NVIDIA branches — so the patch is a HIP fix and applying it here would be carrying a
# foreign backend's workaround onto a card that does not need it. If a CUDA arm ever wants the
# same probe, it is a separate measurement with its own receipts, not this file's default.
#
# ## The targets, and why they are named
#
# `strata-q4-lite` is the only `add_executable` in the project, so `makeFlags` names it and
# nothing else — the same lesson as the 2026-12-05 `makeFlags` move on `strata-package.nix`
# (`pinned_shared_test` is registered outside every `STRATA_BUILD_TESTS` guard and dies at
# link), learned the hard way and applied here before it can bite. `-DSTRATA_BUILD_TESTS=OFF`
# stays as intent, not as the lever.
#
# ## The card check, and the runtime contract
#
# `$out/bin/strata-q4-lite --version` runs at build time (no card, no model) and prints the
# version read from `engine/CMakeLists.txt` — the cheap proof of which input a switch landed,
# and the same `strata_geometry.cmake`-sourced convention as the HIP package. The serve layer
# is **not** here: `strata-server` still comes from `./strata-package.nix`, and
# `terminal/strata_control/qwen4_family.py`'s `STRATA_BUILD_FLAGS` / `STRATA_SERVE_FLAGS`
# tables turn this binary plus a run config into the argv — the engine exits 2 on any flag it
# does not know, so the serve layer, not this file, owns the command line. The pack tiers
# (`Compact` 11.49 GB / `Balanced` 22.64 GB / `Ultra` 28.08 GB), the `PLE-Q4`/`PLE-Q8_0`
# lookup table, `MTP` and `tokenizer/` live outside the store like every model here —
# `machines/services2/STRATA.md` owns the download, the checksums and the tokenizer trap.
{
  lib,
  stdenv,
  cmake,
  cudaPackages,
  zstd,
  # The upstream Strata source tree (the flake's `strata` input, flake = false: the tree's
  # store path). The CMake project is at engine/src/q4lite within it.
  src,
  cudaArch ? "86",
}:
stdenv.mkDerivation (finalAttrs: {
  pname = "strata-q4-lite-cuda";
  # Same convention as ./strata-package.nix and aibox's copy: the input floats on upstream
  # main, the tree is what it is locked to, the version lives in engine/CMakeLists.txt and the
  # binary prints it (`strata-q4-lite --version`).
  version = "unstable";

  inherit src;

  # Port of upstream PR #8097's conversation cache, adapted to this pin.  It
  # checkpoints GDN/conv, PLE and indexer state, and parks target + drafter KV
  # in pinned host RAM.  The unsupported paged/elastic-indexer/seal/Ward layouts
  # fail closed instead of restoring a partial conversation.
  patches = [./patches/strata-q4lite-conversation-cache.patch];

  # The standalone project inside the tree; the cmake setup hook runs
  # `mkdir -p build; cd build; cmake $cmakeDir`, so this is relative to `build/` — the same
  # shape as ./strata-package.nix's `../engine` and aibox's copy.
  cmakeDir = "../engine/src/q4lite";

  # The only add_executable the project declares; naming it skips every test target
  # (see the header).
  makeFlags = ["strata-q4-lite"];

  nativeBuildInputs = [
    cmake
    # nvcc and the CUDA setup hook, which appends -DCUDAToolkit_ROOT and
    # -DCMAKE_CUDA_HOST_COMPILER to cmakeFlags — `find_package(CUDAToolkit REQUIRED)` in the
    # project's else-branch is what that hook is for. No pkg-config: the project's only
    # find_package() calls are CUDAToolkit and Threads, both of which ship their own config.
    cudaPackages.cuda_nvcc
  ];

  buildInputs = [
    cudaPackages.cuda_cudart # CUDA::cudart, the _q4_rt the CUDA branch links
    cudaPackages.libcublas
    # The .strata reader's decompression; without it the build silently takes the vendored
    # static copy (aibox's header names the same trap, and `Q4LITE_VENDORED_ZSTD` is the
    # release-package override we deliberately do not set).
    zstd
  ];

  cmakeFlags = [
    # Q4LITE_HIP stays unset: its default is OFF, which is the CUDA branch.
    # THIS IS THE LOAD-BEARING LINE — see the header. Without it the q4_lite geometry
    # compiles but STRATA_Q4_OPT (include/strata/core/q4_opt.hpp) stays undefined and the
    # engine is the pre-port text.
    "-DSTRATA_ENABLE_CUDA=ON"
    "-DSTRATA_ENABLE_HIP=OFF"
    "-DSTRATA_BUILD_TESTS=OFF"
    # GA106 = Ampere = sm_86 (RTX 3060); the project's own default, named so the build log
    # states the arch rather than implying it.
    "-DQ4LITE_CUDA_ARCH=${cudaArch}"
    "-DCMAKE_BUILD_TYPE=Release"
    "-DCMAKE_CUDA_COMPILER=${cudaPackages.cuda_nvcc}/bin/nvcc"
  ];

  # The project has no install() rules, like the main engine.
  installPhase = ''
    runHook preInstall
    mkdir -p $out/bin
    install -Dm755 strata-q4-lite $out/bin/strata-q4-lite
    # The two-second guard, in the spirit of ./strata-package.nix's import check: the binary
    # must run and name its version. Needs no card and no model.
    $out/bin/strata-q4-lite --version
    runHook postInstall
  '';

  passthru = {
    inherit cudaArch;
    # The geometry this build was compiled for — the fact that makes STRATA_Q4_OPT legal, and
    # the thing `--families` cannot tell you.
    geometry = "q4_lite";
  };

  meta = {
    description = "strata-q4-lite: Strata's Qwen4-35B-A3B (.strata Compact/Balanced/Ultra) engine (CUDA/${cudaArch}, STRATA_Q4_OPT compiled in)";
    homepage = "https://github.com/Niko1221/Strata";
    license = lib.licenses.mit;
    platforms = ["x86_64-linux"];
    mainProgram = "strata-q4-lite";
  };
})
