{
  # `flakeInputs` arrives through specialArgs — flake.nix's `extraArgs` — for the one
  # line that needs it (`flakeInputs.sops-nix.nixosModules.sops` below: a dashed
  # attribute name cannot be a function-argument pattern, which is why every other
  # machine's default.nix carries the same comment).
  flakeInputs,
  ...
}: {
  networking.hostName = "services4";

  # The fourth services box, adopted 2026-12-03: an ASUS X99 workstation (i7-5820K, 6c/12t,
  # 24 GiB, a 500 GB 960 EVO) that arrived as a **fresh NixOS 26.05 desktop install** — SDDM,
  # Plasma 6, Firefox, CUPS — holding nothing anyone wanted, on a dynamic lease, under a
  # hostname of `nixos`.  `./README.md` owns the measured hardware, the arrival state, the
  # name and address decisions, and what the first switch takes away.
  #
  # What it runs is the fleet's measuring floor, the census, and since 2026-12-04 an inference
  # endpoint: `common/exporters.nix` (`node`/`systemd`/`smartctl` on :9100/:9558/:9633), its own
  # status dashboard on :8088 (./status.nix — which is also what makes the router's Servers tab
  # answer for this row rather than refuse), `./census.nix`, `./llm-qwen4.nix` (`Qwen4-35B-A3B`
  # on :8093, unnamed), and pi's endpoint sync via `common/pi-agent.nix`.
  #
  # It had no service role at adoption, deliberately: the box has 12 Haswell-E threads, no GPU
  # worth driving and non-ECC RAM, so what it is *for* was a decision with a doc of its own
  # rather than a side effect of being the fourth box to arrive.  That decision has now been
  # taken twice — the verifier, then the model — and `./README.md` "What this box is for" owns
  # both, including the measured 2.02 tok/s that makes the second one a trade rather than a win.
  #
  # It builds for itself, like every box since 2026-11-23 (`common/nix-gc.nix`'s header), and
  # that costs more here than it sounds like: the first switch of this machine has a cold
  # `/nix/store` of 12 GiB of desktop closure to argue with, so the honest expectation is one
  # long local build.  `just cache-warm services4` on aibox is the alternative — aibox
  # compiles it and this box substitutes — and it is a human-named act that parks the AI
  # workload for the duration (`machines/aibox/offload.nix`, AGENTS.md rule 22), so it is not
  # something a deploy reaches for by itself.

  imports = [
    ./configuration.nix
    ./hardware-configuration.nix
    # VLAN 225, **untagged**: the one port in the fleet that hands the wired block out
    # without a tag, measured before this file existed.  Its header is the record of how
    # that was established and why adding a `vlan225` child here would strand the box.
    ./networking.nix

    # `services.census` — the fleet's declared network facts (`common/hosts.nix`,
    # `common/dns-records.nix`, `common/vlans.nix`, `common/int-dns.nix`,
    # `common/front-door.nix`, `common/ssh-known-hosts.nix`) rendered to one file, and a
    # timer asking the live network what it answers for each row, with the page and
    # `/metrics` reporting every contradiction.  The evaluation guards prove the tables are
    # internally consistent; this is the half that proves a *box* agrees, which no
    # derivation can ask (AGENTS.md rule 31).  `crates/census/README.md` owns the three
    # verdict states and what a red row does not mean; `docs/services.md` says why this
    # box runs it.
    ./census.nix

    # `services.night-warden` — the same tables as a *rule table*, asked once a night instead of every
    # five minutes, with the actions the action table allows, the verification read that says whether an
    # action fixed anything, and the narrative a model wrote when something changed. The census proves a
    # box agrees with the tables; this is the half that acts on what it finds, so the tiers, the deny
    # list, the caps and the change gate are all decided in `common/night-warden-rules.nix` and guarded
    # by `common/check-warden-rules.nix`. `crates/night-warden/README.md` owns the order of a pass and
    # what each state word does not mean.
    ./night-warden.nix

    # Qwen4-35B-A3B on llama.cpp, CPU-only, on :8093.  This is the box's first *service* role,
    # and it is here because the alternative is a 32 GiB machine that runs nothing: the module's
    # header owns the measured hardware that makes it a trade of quality for "it runs" (no
    # usable GPU, AVX2-only, `UD-IQ1_S` being the only quant that fits 30 GiB) and the reasons
    # it is a separate flake input rather than a move of `llama-cpp-upstream` or a Strata unit.
    ./llm-qwen4.nix

    # Measured like every other box, by services1's Prometheus
    # (`machines/services1/services/observability.nix` carries the three scrape rows) and by
    # the router's Servers tab.
    ../../common/exporters.nix

    # Arm Wake-on-LAN on the board's I218-V (`common/wake-on-lan.nix` for the mechanism
    # and the 2026-12-08 measurement).  The interface comes from ./networking.nix's
    # `.link` rule, which matches the same MAC `common/dns-records.nix` reserves .23 on.
    ../../common/wake-on-lan.nix

    # The box's own status dashboard, opened to the LAN on :8088.  LAN by address and
    # deliberately unnamed: a `*.int` name is a pair of rows (`common/int-dns.nix` +
    # `common/front-door.nix`, AGENTS.md rules 14 and 24) and naming this box's dashboard is
    # a decision about the door.  ./README.md's open items keep it.
    ./status.nix

    # pi's endpoint list (docs/pi-agent-models.md) and, through it, web search
    # (docs/pi-web-search.md).  Config plus a timer, written by `crates/pi-agent-sync`; on a
    # box pi is not installed on yet the sync prints its SKIP path rather than failing.
    ../../common/pi-agent.nix

    flakeInputs.sops-nix.nixosModules.sops
  ];

  programs.pi-agent.enable = true;

  services.qwen4.enable = true;
}
