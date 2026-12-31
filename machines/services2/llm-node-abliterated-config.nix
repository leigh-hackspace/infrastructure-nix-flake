# HELPER — the serve config for the abliterated Qwen4 GSQ-RCO pack.
# The pack table owns the paths. This file owns the measured engine and vision arguments.
{
  pkgs,
  strataQ4Pkg,
  strataVision,
  apiKey,
  ablit,
}:
pkgs.writeText "llm-node-qwen4-gsq-abliterated.json" (
  builtins.toJSON {
    arch = "qwen4exp";
    exe = "${strataQ4Pkg}/bin/strata";
    args = [
      "--pack"
      ablit.packDir
      "--native"
      ablit.nativeGguf
      "--native-dense-gguf"
      ablit.nativeDenseGguf
      "--ple-gguf"
      ablit.pleGguf
      "--expert-profile"
      ablit.expertProfile
      "--expert-cache"
      "auto"
      "--prefill"
      "512"
      "--max-context"
      "262144"
      "--mtp"
      ablit.mtp
      "--spec"
      "3"
      "--spec-min-p"
      "0.5"
      "--mtp-draft-vocab"
      ablit.mtpDraftVocab
      "--kv"
      "k8v4"
      "--memory-limit-mib"
      "26000"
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
      "--vision"
    ];
    cwd = ablit.packDir;
    tokenizer = "${ablit.packDir}/tokenizer";
    model_name = "qwen4-35b-a3b-gsq-rco-iq3_xxs-abliterated";
    log = ablit.log;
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
    vision = {
      exe = "${strataVision}/bin/strata-vision";
      mmproj = ablit.mmproj;
      model = ablit.nativeGguf;
      gpu = false;
      max_tokens = 300;
      threads = 8;
      elastic = true;
      elastic_idle_s = 120;
    };
  }
)
