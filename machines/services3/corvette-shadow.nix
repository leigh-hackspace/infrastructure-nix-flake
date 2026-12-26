# MODULE — NixOS module; in a machine's module list, never read as data.
# corvette-shadow is a temporary corvette-nvr preview on services3. It records
# the same eight Frigate feeds as services1 while aibox is unavailable. Frigate
# stays untouched. This is a build, recording and benchmark preview, not a
# replacement claim.
#
# The source pin is luizbon/corvette-nvr `40b149e` (merged PR #180). The live
# pipeline still has `tracker: None`; #183 must wire effective per-label
# filters before any detection or replacement claim. `frigate_mqtt` stays
# unset so Corvette events cannot be confused with Frigate events.
#
# services3 has an NVIDIA card but no usable VA-API device for this rig. The
# config requests CPU decode explicitly. The NVIDIA card is not used by this
# preview. The config and model are installed into the state directory on
# every start; storage stays relative to the config directory.
#
# The eight camera URLs and credentials are the same as the aibox shadow.
# The RTSP password comes from `/run/secrets/CORVETTE_RTSP_PASSWORD`; the
# `${...}` placeholders remain literal for corvette's secret resolver.
{
  config,
  lib,
  pkgs,
  CRANE,
  INFRA,
  ...
}: let
  cfg = config.services.corvette-shadow;
  HOSTS = import ../../common/hosts.nix;

  corvetteSrc = pkgs.fetchFromGitHub {
    owner = "luizbon";
    repo = "corvette-nvr";
    rev = "40b149e5d7326342e08ee8876a07c88290e08bb1";
    sha256 = "0k59rgdq2k84y0qma84sdrxs609lgxzvjz0abwybnnrh6r4q506a";
  };

  corvette = CRANE.craneLib.buildPackage {
    pname = "corvette-nvr";
    src = corvetteSrc;
    cargoBuildCommand = "cargo build --release -p corvette-nvr";
    cargoExtraArgs = "--locked";
    doCheck = false;
    installPhaseCommand = ''
      mkdir -p $out/bin
      cp target/release/corvette-nvr $out/bin/corvette-nvr
    '';
  };

  # `''${...}` in an indented string emits a literal `${...}`: the placeholder
  # is for corvette's secret resolver, not for Nix.
  configFile = pkgs.writeText "corvette-shadow.yaml" ''
    # Rendered by machines/services3/corvette-shadow.nix. Do not hand-edit.
    # The embedded dashboard listens on 127.0.0.1 only. Its TLS files and the
    # administrator verifier are provisioned below, never in the Nix store.
    https:
      port: 8971
      certificate: tls/chain.pem
      private_key: tls/key.pem
    storage:
      # Relative to the config file, by the rule in the comment above.
      directory: recordings
    defaults:
      detect:
        fps: 5
      record:
        enabled: true
        continuous_days: 1
        motion_days: 1
      snapshots:
        enabled: true
    cameras:
      main_space:
        streams: [{url: "rtsp://admin:''${CORVETTE_RTSP_PASSWORD}@main_space.int.leighhack.org", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
      social_space:
        streams: [{url: "rtsp://root:''${CORVETTE_RTSP_PASSWORD}@cam9.int.leighhack.org:554/stream=0", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
      woodwork:
        streams: [{url: "rtsp://admin:''${CORVETTE_RTSP_PASSWORD}@woodwork.int.leighhack.org", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
      workshop:
        streams: [{url: "rtsp://admin:''${CORVETTE_RTSP_PASSWORD}@workshop.int.leighhack.org", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
      workshop_corridor:
        streams: [{url: "rtsp://admin:''${CORVETTE_RTSP_PASSWORD}@workshop-corridor.int.leighhack.org", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
      pi_room:
        streams: [{url: "rtsp://thingino:thingino@cam5.int.leighhack.org:554/ch1", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
      cnc:
        streams: [{url: "rtsp://root:''${CORVETTE_RTSP_PASSWORD}@cam7.int.leighhack.org:554/stream=0", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
      cam8:
        streams: [{url: "rtsp://thingino:thingino@cam8.int.leighhack.org:554/ch0", roles: [record, detect, live]}]
        decode: true
        hwaccel: cpu
        mobilenet: true
        motion: {contour_area: 20}
  '';

  # Corvette reads the pinned model beside the YAML it is given. The bundle
  # puts both files in one store directory; the unit installs fresh copies in
  # its writable state directory before every start. `install` also avoids
  # preserving the store's read-only mode on the second start.
  bundle = pkgs.runCommand "corvette-shadow-config" {} ''
    mkdir -p $out
    cp ${configFile} $out/corvette-shadow.yaml
    cp ${corvetteSrc}/crates/corvette-inference/fixtures/coral/mobilenet.tflite $out/mobilenet.tflite
    test -f $out/mobilenet.tflite
  '';
  stateDir = "/var/lib/corvette-shadow";

  placeConfig = pkgs.writeShellScript "corvette-shadow-place-config" ''
    set -eu
    ${pkgs.coreutils}/bin/install -m 0644 ${bundle}/corvette-shadow.yaml ${stateDir}/corvette-shadow.yaml
    ${pkgs.coreutils}/bin/install -m 0644 ${bundle}/mobilenet.tflite ${stateDir}/mobilenet.tflite
    ${pkgs.coreutils}/bin/install -d -o corvette-shadow -g corvette-shadow -m 0750 ${stateDir}/tls
    if [ ! -s ${stateDir}/tls/chain.pem ] || [ ! -s ${stateDir}/tls/key.pem ]; then
      tmp=$(${pkgs.coreutils}/bin/mktemp -d)
      trap '${pkgs.coreutils}/bin/rm -rf "$tmp"' EXIT
      ${pkgs.openssl}/bin/openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 3650 \
        -subj '/CN=localhost' \
        -addext 'subjectAltName=DNS:localhost,IP:127.0.0.1' \
        -keyout "$tmp/key.pem" -out "$tmp/chain.pem"
      ${pkgs.coreutils}/bin/install -o corvette-shadow -g corvette-shadow -m 0644 "$tmp/chain.pem" ${stateDir}/tls/chain.pem
      ${pkgs.coreutils}/bin/install -o corvette-shadow -g corvette-shadow -m 0600 "$tmp/key.pem" ${stateDir}/tls/key.pem
    fi
    if [ ! -f ${stateDir}/admin.phc ]; then
      umask 077
      ${pkgs.openssl}/bin/openssl rand -base64 32 > ${stateDir}/admin.password
      ${pkgs.coreutils}/bin/chown root:root ${stateDir}/admin.password
      ${pkgs.coreutils}/bin/chmod 0600 ${stateDir}/admin.password
      ${pkgs.util-linux}/bin/runuser -u corvette-shadow -- ${corvette}/bin/corvette-nvr init-admin ${stateDir}/corvette-shadow.yaml < ${stateDir}/admin.password
    fi
  '';
in {
  options.services.corvette-shadow = {
    enable = lib.mkEnableOption "the temporary corvette-nvr preview on services3";
  };

  config = lib.mkIf cfg.enable {
    users.users.corvette-shadow = {
      isSystemUser = true;
      group = "corvette-shadow";
    };
    users.groups.corvette-shadow = {};

    sops.secrets.CORVETTE_RTSP_PASSWORD = {
      mode = "0400";
      owner = "corvette-shadow";
    };

    systemd.services.corvette-shadow = INFRA.mkNeverGiveUp {
      description = "corvette-nvr preview recording on services3";
      wantedBy = ["multi-user.target"];
      after = ["network-online.target"];
      wants = ["network-online.target"];
      serviceConfig = {
        ExecStartPre = ["+${placeConfig}"];
        ExecStart = "${corvette}/bin/corvette-nvr serve ${stateDir}/corvette-shadow.yaml";
        User = "corvette-shadow";
        StateDirectory = "corvette-shadow";
      };
    };

    # Corvette itself stays on 127.0.0.1. This forwarder is the only LAN hop, and
    # socat's range option admits services1 alone. It forwards the existing TLS
    # connection; it does not create a plaintext Corvette listener.
    systemd.services.corvette-shadow-forward = INFRA.mkNeverGiveUp {
      description = "services1-only forwarder to the loopback Corvette dashboard";
      wantedBy = ["multi-user.target"];
      after = ["network-online.target" "corvette-shadow.service"];
      wants = ["network-online.target"];
      serviceConfig = {
        ExecStart = "${pkgs.socat}/bin/socat TCP4-LISTEN:8972,bind=${HOSTS.services3},reuseaddr,fork,range=${HOSTS.services1}/32 TCP4:127.0.0.1:8971";
        User = "corvette-shadow";
      };
    };
  };
}
