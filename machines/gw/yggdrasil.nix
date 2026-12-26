{
  # The leighhack side of the private Yggdrasil overlay. The router is the
  # peer's only allowed peer; gw initiates the connection to its static WAN
  # address. persistentKeys keeps the node's IPv6 address stable across boots.
  networking.enableIPv6 = true;

  services.yggdrasil = {
    enable = true;
    persistentKeys = true;
    settings = {
      IfName = "ygg0";
      Peers = [
        "tcp://51.148.168.145:12345?key=b58057d06a2da77e7206854c4e1e8265a5236f0751119def183e45e0fc9d3295"
      ];
      AllowedPublicKeys = [
        "b58057d06a2da77e7206854c4e1e8265a5236f0751119def183e45e0fc9d3295"
      ];
      NodeInfo.name = "leighhack";
    };
  };
}
