# MODULE — NixOS module; in a machine's module list, never read as data.
# corvette-shadow.int.leighhack.org is an origin vhost on services1. The front door
# keeps TLS and the LAN ACL. This vhost keeps the application proxy and forwards the
# door's headers. Its upstream is services3's services1-only forwarder, not Corvette's
# loopback socket. TLS verification is disabled only for the preview's self-signed
# certificate. No public name, certificate, gate, or firewall row belongs here.
{lib, ...}: let
  HOSTS = import ../../../common/hosts.nix;
  mkOriginVhost = import ../../../common/nginx/origin-vhost.nix {inherit lib;};
in {
  services.nginx.virtualHosts."corvette-shadow.int.leighhack.org" = mkOriginVhost {
    proxyPass = "https://${HOSTS.services3}:8972";
    websockets = true;
    preserveForwardedHeaders = true;
    extraConfig = ''
      proxy_ssl_verify off;
      proxy_ssl_server_name on;
      proxy_ssl_name localhost;
    '';
  };
}
