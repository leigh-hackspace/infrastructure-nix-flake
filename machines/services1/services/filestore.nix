# filestore: ThirtyFile over the NAS `filestore` share.
#
# The hand-written Rust app is gone. ThirtyFile 1.5.3 runs as a podman container
# on 127.0.0.1:8096, and the two existing origin vhosts keep their names. The
# container publishes only to loopback; the front door and this box's nginx are
# the only paths to it.
{lib, ...}: let
  mkOriginVhost = import ../../../common/nginx/origin-vhost.nix {inherit lib;};

  # 1.5.3, pinned by digest so the nightly container updater cannot move it.
  THIRTYFILE_IMAGE = "ghcr.io/thirtyfile/thirtyfile:1.5.3@sha256:e3af963a90556938479b92ceaaeba17798ba198e376b9d14e8a377c8a82764ff";
  STATE_DIR = "/srv/thirtyfile";
  PORT = 8096;

  # ThirtyFile needs the door's forwarded headers, not the HTTP headers that
  # the origin hop would otherwise invent. Keep them for WebDAV as well.
  forwardedHeaders = ''
    proxy_set_header Host              $host;
    proxy_set_header X-Real-IP         $http_x_real_ip;
    proxy_set_header X-Forwarded-For   $http_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $http_x_forwarded_proto;
    proxy_set_header X-Forwarded-Host  $http_x_forwarded_host;
    proxy_set_header X-Forwarded-Server $hostname;
  '';

  filestoreVhost = mkOriginVhost {
    proxyPass = "http://127.0.0.1:${toString PORT}";
    bodySize = "2048M";
    preserveForwardedHeaders = true;
    proxyBuffering = false;
    timeouts = "3600s";
    extraConfig = ''
      proxy_http_version 1.1;
      proxy_request_buffering off;
      # ThirtyFile has no setting for these sidebar links. Hide only the
      # sidebar entries in the HTML; sharing URLs and permissions stay intact.
      sub_filter_once off;
      sub_filter_types text/html;
      sub_filter '<head>' '<head><style>a[href="/shared-with-me"],a[href="/shares"],section[aria-labelledby="mac-nav-shared"]{display:none!important}</style>';
      proxy_set_header Accept-Encoding "";
    '';
    locations = {
      # WebDAV clients send a whole file in one request. The guide requires no
      # nginx body limit here; ThirtyFile's own 2 GiB limit still applies.
      "/dav/" = {
        proxyPass = "http://127.0.0.1:${toString PORT}";
        recommendedProxySettings = false;
        extraConfig = ''
          ${forwardedHeaders}
          proxy_http_version 1.1;
          client_max_body_size 0;
          proxy_request_buffering off;
          proxy_buffering off;
          proxy_read_timeout 1h;
        '';
      };
    };
  };
in {
  virtualisation.oci-containers.containers.filestore = {
    hostname = "filestore";
    image = THIRTYFILE_IMAGE;
    autoStart = true;
    ports = ["127.0.0.1:${toString PORT}:8080"];
    volumes = [
      "${STATE_DIR}/data:/data"
      "${STATE_DIR}/storage:/storage"
      # The existing files stay in place. The first-run Control panel step is
      # "New folder space" with `/mnt/filestore`; see docs/thirtyfile-migration.md.
      "/mnt/filestore:/mnt/filestore"
    ];
    environment = {
      TZ = "Europe/London";
      THIRTYFILE_SECURE_COOKIE = "true";
      # The origin is reachable only through the front door and local nginx.
      THIRTYFILE_TRUST_PROXY = "true";
      THIRTYFILE_MAX_UPLOAD_MB = "2048";
    };
    extraOptions = [
      "--read-only"
      "--cap-drop=ALL"
      "--cap-add=CHOWN"
      "--cap-add=SETUID"
      "--cap-add=SETGID"
      "--cap-add=DAC_READ_SEARCH"
      "--security-opt=no-new-privileges:true"
      "--ulimit=nofile=65536:65536"
    ];
  };

  # The share is an automount. Do not let the container start against an idle
  # autofs mount, and keep retrying after a NAS outage.
  systemd.services.podman-filestore = {
    after = ["wait-for-nas.service" "mnt-filestore.mount"];
    requires = ["wait-for-nas.service" "mnt-filestore.mount"];
  };

  systemd.tmpfiles.rules = [
    "d ${STATE_DIR}/data 0755 root root -"
    "d ${STATE_DIR}/storage 0755 root root -"
  ];

  services.nginx.virtualHosts = {
    "filestore.int.leighhack.org" = filestoreVhost;
    "filestore.leighhack.org" = filestoreVhost;
  };
}
