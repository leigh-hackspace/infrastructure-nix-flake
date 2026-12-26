# The corvette shadow on services3 (2026-12-24)

`machines/services3/corvette-shadow.nix` is a temporary preview. It runs while `aibox` is down.

The module pins merged upstream commit `40b149e5d7326342e08ee8876a07c88290e08bb1` from PR #180. It records the same eight cameras as the old aibox rig. It uses CPU decode and the pinned MobileNet model. It leaves `frigate_mqtt` unset. Corvette and Frigate events stay separate.

This is a build, recording and benchmark preview. It is not a replacement claim. PR #180 is config-only. PR #203 merged the live per-label tracking work for #183. PR #204 merged bounded detector concurrency for #193. The current object-lifecycle branch adds live timeline writes locally. It is not deployed to services3 and does not qualify replacement. Throughput and field qualification remain open.

## Deployment receipt

The services3 generation is `/nix/store/fzwj47qjs7f7q40afv2rv2l3h2kwd2aw-nixos-system-services3-27.05.20261216.dab4bb3`. The switch and confirmation ran in one shell invocation. All four generation pointers agree. `corvette-shadow.service` is active.

The rendered unit starts `corvette-nvr serve /var/lib/corvette-shadow/corvette-shadow.yaml`. The config and `mobilenet.tflite` are installed in `/var/lib/corvette-shadow`. The recording index has rows for all eight cameras. No `frigate_mqtt` key is present.

## Measured preview

The 120-second cgroup sample at 00:50:30 UTC measured 3.828 CPU cores. The cgroup memory counter rose from 1.034 GB to 1.217 GB. At 00:53:23 UTC, that counter was 1.352 GB. At 01:18 UTC, `ps` reported 0.58 GB process RSS while the cgroup counter was 4.34 GB. The counter is not a process-RSS measurement. The service remained active. The index held 274 segments and 795,790,319 bytes at 00:53:23 UTC.

| camera | first sample | second sample |
| --- | ---: | ---: |
| cam8 | 37 | 752 |
| cnc | 15 | 308 |
| main_space | 31 | 629 |
| pi_room | 30 | 593 |
| social_space | 34 | 700 |
| woodwork | 30 | 605 |
| workshop | 31 | 630 |
| workshop_corridor | 31 | 632 |

The second 120-second sample at 08:00:19 UTC measured 3.846 CPU cores. Its cgroup memory counter rose from 357,679,104 bytes to 930,410,496 bytes. The index held 4,849 segments and 14,114,289,409 bytes at 08:02:19 UTC. The cgroup counter is not a process-RSS measurement.

At 10:38 UTC, the index held 11,010 segments and 32,914,830,699 bytes. It had 1,819 segments with objects and no alerts. `pi_room` and `cnc` repeatedly reported `Stalled` or `Offline` during the soak. The unit remained active. These results do not show stable radio behaviour or Frigate parity.

`podman stats frigate --no-stream` on services1 measured 129.14% CPU and 5.586 GB RSS. These numbers come from different hosts and decode paths. They do not prove parity or replacement.

`pi_room` reported `Stalled` at 00:47:57 and 00:51:35 UTC. It returned to `Online` four seconds later each time. The H.264 format-parameter warnings were non-fatal. Further radio and recording checks are still needed.

At 15:18 UTC, the index held 21,932 segments and 67,948,132,080 bytes. All eight cameras had recording rows. The lifecycle tables stayed empty. The branch is not deployed. The process sample showed 269% CPU and 612,712 KB RSS. `pi_room` reported repeated stalls and watchdog restarts. `cnc` also reported brief stalls. The unit stayed active.

## Read back

`systemctl status corvette-shadow.service` shows the live unit. `journalctl -u corvette-shadow.service` shows stream status. The SQLite index is at `/var/lib/corvette-shadow/recordings/index.sqlite`.

The next product gates are live object-lifecycle validation and real-camera throughput. Issues #183 and #193 are merged. Issue #170 and #60 remain open. No Frigate replacement decision is made.

## Loopback web UI

The embedded dashboard remains on `127.0.0.1:8971` on services3. A socat forwarder on `10.3.1.22:8972` accepts connections from services1 alone and forwards the existing TLS connection. The services1 origin vhost proxies HTTPS to that forwarder. The LAN-only name is `https://corvette-shadow.int.leighhack.org/`. There is no public vhost, public DNS row, or Corvette bind change. The upstream certificate is self-signed, so the browser warning is expected for this preview.

The first start generates the TLS files and a random administrator password. The password is stored only at `/var/lib/corvette-shadow/admin.password`, root-owned with mode `0600`. Retrieve it directly on the host; do not paste it into chat or logs. The administrator verifier is `/var/lib/corvette-shadow/admin.phc`.

The existing streams have the `live` role as well as `record` and `detect`, so the dashboard can play them. Corvette and Frigate event streams remain separate. This is an evaluation preview, not a Frigate replacement or a field-qualification claim.
