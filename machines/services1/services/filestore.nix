# filestore: web file browser for /mnt/filestore (Rust; source in
# ../../../crates/filestore).
#
# An axum binary that serves a Dioxus SPA (compiled to wasm here from
# ../../../crates/filestore/frontend and embedded by build.rs — no bundle is
# committed) on 127.0.0.1:8096, exposing the /mnt/filestore tree: browse,
# multi-select, right-click menus, drag-and-drop upload (files and folders),
# move/copy, rename, delete, new folder/file, previews (image, video, audio, PDF
# and text — the table in common-rs/preview decides what a browser can render),
# shallow/deep search and streaming ZIP downloads.  Image files show a thumbnail in
# the icon grid, generated on demand and cached in temporary storage (/run, tmpfs)
# under a key hashed from the file's identity, so a thumbnail is never stale.
#
# Login is OIDC against authentik, gated on the **member** groups (same recipe
# as gocardless-dashboard, wider gate: `Members`, plus the three rings that nest
# inside it, because the `groups` claim is direct membership only — see
# `crates/filestore/src/main.rs`'s `DEFAULT_REQUIRED_GROUPS` and the receipts in
# `docs/authentik-oidc-notes.md`); the client id/secret live in the shared
# env-file sops secret.  nginx fronts it under **two** names —
# `filestore.int.leighhack.org` (LAN) and `filestore.leighhack.org` (public) —
# both answered by the router from `common/int-dns.nix` / served from
# `common/front-door.nix`, and both `origin` rows, which is what
# `machines/services1/int-dns.nix` requires a vhost for.  Two names mean two
# OIDC callback URIs: the app presents the one belonging to the `Host` it was
# dialled by (`FILESTORE_REDIRECT_URIS`, whose default is the pair here, and
# whose provider-side twin is authentik's strict redirect-URI list —
# `docs/authentik-oidc-notes.md`).
{
  config,
  lib,
  pkgs,
  CRANE,
  INFRA,
  ...
}: let
  CONFIG = import ../../../common/config.nix;
  mkOriginVhost = import ../../../common/nginx/origin-vhost.nix {inherit lib;};

  # The upload limit, in the two places it has to agree: the backend's
  # --max-upload and nginx's client_max_body_size.  Written as bytes so the
  # nginx value is derived from it rather than hand-copied.
  maxUploadBytes = 2 * 1024 * 1024 * 1024; # 2G

  # Icon-grid thumbnails, cached in temporary storage.  /run is tmpfs, so the cache
  # is gone on a reboot; entries are keyed by a hash of the file's identity, so one
  # can never be stale (see filestore/src/thumb.rs).  The cap is what bounds it.
  thumbCacheDir = "/run/filestore-thumbs";
  thumbMaxSide = 128;
  thumbCacheMaxBytes = 256 * 1024 * 1024; # 256M

  # Who may log in, spelled out here rather than left to the binary's default,
  # for the same reason `--max-upload` is spelled out: the unit is where the
  # question "why can this member not log in?" gets answered, and it should not
  # have to go and read Rust to find out.  Membership of **any** one admits a
  # session.  It is four names rather than `Members` alone because authentik's
  # `groups` claim is `request.user.groups.all()` — direct membership, no walk up
  # the hierarchy — so the staff accounts that reach `Members` only by nesting
  # (`Infra ⊂ Members`) would be excluded by naming one group.  `Public` is not
  # here on purpose: it is the ring outside membership (`Public ⊃ Members`).
  loginGroups = ["Members" "Infra" "Directors" "Trusted"];

  # The Dioxus SPA and the binary that embeds it — one call to `CRANE.spaApp`, whose
  # comments are the story of the shape (pinned wasm-bindgen-cli, the wasm recipe, the
  # DIST variable `build.rs` reads, and why the bundle is a build-hook input rather than
  # a cargo dependency).  `preview` is in the SPA's tree because its manifest renders the
  # preview table through that shared crate; the binary reads `common-oidc`,
  # `common-service`, `common-build-spa` and `common-preview` (crates/common-rs/).
  filestore =
    (CRANE.spaApp {
      name = "filestore";
      version = "0.1.0";
      spaSharedCrates = ["preview"];
      sharedCrates = ["oidc" "service" "build-spa" "preview"];
    }).binary;

  # Two names, one vhost.  The `.int` name is LAN-only because the *door* applies
  # `LOCAL_NETWORK` to it; the public one takes the door's public default and is
  # protected by the app's own authentik login.  They are two rows in
  # `common/front-door.nix` rather than one row with a `serverAliases` entry because
  # an alias inherits its row's ACL and would have opened the internal name as well;
  # here they differ only in the name, so the vhost is defined once and given twice
  # (both rows are `upstream = "origin"`, so `machines/services1/int-dns.nix` wants a
  # vhost for each — rule 24).
  filestoreVhost = mkOriginVhost {
    proxyPass = "http://127.0.0.1:8096";
    # Uploads are raw request bodies, so the vhost's client_max_body_size must
    # match the --max-upload above: nginx's default here is 10m, which 413'd
    # every drag-in upload bigger than that (the popup the UI shows is nginx's
    # error page, not the app's).  The door applies the same limit on the way in
    # (`filestoreBodySize` in common/front-door.nix), and it refuses first.
    bodySize = "${toString (maxUploadBytes / (1024 * 1024))}M";
  };
in {
  # The backing store is the /mnt/filestore NFS share on the NAS, so the
  # service must wait for the NAS (common/nas.nix) and keep restarting forever
  # (the "never give up" infra policy, common/systemd.nix).
  systemd.services.filestore = INFRA.mkNeverGiveUp {
    description = "filestore web file browser (/mnt/filestore)";
    wantedBy = ["multi-user.target"];
    after = ["wait-for-nas.service" "network-online.target"];
    wants = ["network-online.target"];
    requires = ["wait-for-nas.service"];
    serviceConfig = {
      Type = "simple";
      ExecStart = lib.concatStringsSep " " [
        "${filestore}/bin/filestore"
        "--root"
        "/mnt/filestore"
        "--env-file"
        CONFIG.ENV_FILE
        "--port"
        "8096"
        "--required-groups"
        "${lib.concatStringsSep "," loginGroups}"
        "--max-upload"
        "${toString maxUploadBytes}"
        "--thumb-cache"
        thumbCacheDir
        "--thumb-max-side"
        "${toString thumbMaxSide}"
        "--thumb-cache-max"
        "${toString thumbCacheMaxBytes}"
      ];
    };
  };

  services.nginx.virtualHosts = {
    "filestore.int.leighhack.org" = filestoreVhost;
    "filestore.leighhack.org" = filestoreVhost;
  };
}
