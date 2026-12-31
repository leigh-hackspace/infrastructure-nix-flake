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
      "200000"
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
      # Park long conversations in host RAM, and spill evicted or refused parks to NVMe.
      # The 1 GiB floor is the admission margin; the spill tier keeps the session files.
      "--conversation-cache-mib"
      "8192"
      "--conversation-cache-slots"
      "4"
      "--conversation-cache-min-tokens"
      "4096"
      "--conversation-cache-min-free-mib"
      "1024"
      "--conversation-spill-dir"
      "/var/lib/strata/conversation-spill"
      "--conversation-spill-mib"
      "12288"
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
