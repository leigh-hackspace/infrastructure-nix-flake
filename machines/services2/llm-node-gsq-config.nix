# HELPER — the serve config for the GSQ-RCO GGUF pack. The pack table owns its paths;
# this file owns the measured engine arguments.
{
  lib,
  pkgs,
  strataQ4Pkg,
  gsq,
  apiKey,
}:
pkgs.writeText "llm-node-qwen4-gsq-iq3_xxs.json" (
  builtins.toJSON {
    arch = "qwen4exp";
    exe = "${strataQ4Pkg}/bin/strata";
    args = [
      "--pack"
      gsq.packDir
      "--native"
      gsq.nativeGguf
      "--native-dense-gguf"
      gsq.nativeDenseGguf
      "--ple-gguf"
      gsq.pleGguf
      "--expert-profile"
      gsq.expertProfile
      "--expert-cache"
      "auto"
      "--prefill"
      "512"
      "--max-context"
      "131072"
      "--kv"
      "k8v4"
      "--mtp"
      gsq.mtp
      "--spec"
      "3"
      "--spec-min-p"
      "0.5"
      "--mtp-draft-vocab"
      gsq.mtpDraftVocab
      "--memory-limit-mib"
      "26000"
    ];
    cwd = gsq.packDir;
    tokenizer = "${gsq.packDir}/tokenizer";
    model_name = "qwen4-35b-a3b-gsq-rco-iq3_xxs";
    log = gsq.log;
    allowed_hosts = [
      "10.3.1.21"
      "services2"
      "services2.int.leighhack.org"
      "strata-services2.int.leighhack.org"
    ];
    api_key = apiKey;
    backend = "cuda";
    lib_dirs = ["/run/opengl-driver/lib"];
    env.CUDA_VISIBLE_DEVICES = "0";
  }
)
