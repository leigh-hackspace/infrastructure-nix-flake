# Betelgeuse v0.10.1, the pinned Linux x86-64 CUDA 13 release for services2's sm_86 card.
#
# The release carries its own ggml and CUDA runtime libraries. Keep them beside the
# binaries, and add only the two paths the release does not carry: the NVIDIA driver and
# nixpkgs' OpenSSL. The model remains outside the store, as it is for every pack here.
{
  pkgs,
  lib,
  ...
}: let
  src = pkgs.fetchurl {
    url = "https://github.com/Betelgeuse-AI/Betelgeuse/releases/download/v0.10.1/betelgeuse-0.10.1-linux-x86_64-cuda13.tar.gz";
    hash = "sha256-V8S94OTzW4/Ee5g7NM2MJKDUuqq6nRUiwk5a8XRq4KE=";
  };
in
  pkgs.stdenvNoCC.mkDerivation {
    pname = "betelgeuse";
    version = "0.10.1";
    inherit src;

    nativeBuildInputs = [pkgs.patchelf];
    dontConfigure = true;
    dontBuild = true;
    dontFixup = true;

    sourceRoot = ".";

    installPhase = ''
      mkdir -p "$out"
      cp -a ./. "$out/"
      for f in "$out"/bin/bel-*; do
        [ -f "$f" ] || continue
        patchelf --set-rpath '$ORIGIN/../lib:/run/opengl-driver/lib:${pkgs.openssl}/lib' "$f"
      done
    '';

    meta = with lib; {
      description = "Betelgeuse CUDA 13 inference server for the RTX 3060";
      license = licenses.mit;
      platforms = platforms.linux;
    };
  }
