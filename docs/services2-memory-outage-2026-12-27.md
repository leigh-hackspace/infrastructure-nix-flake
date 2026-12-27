# services2 memory outage, 2026-12-26 to 2026-12-27

## Finding

The box went dark because a user-launched `llama-server` exhausted memory. The kernel OOM killer terminated it at 00:29:04 UTC on 2026-12-27. The NIC did not fail. The box did not reboot.

## Timeline

All times are UTC.

- Dec 19, 21:14: current boot started.
- Dec 26, 01:01: SSH session 2882 and its tmux pane started.
- Dec 26, 02:55 and 12:48: gatus alerted on the Strata HTTP health check.
- Dec 26, 12:55: journald and systemd-resolved logged memory pressure.
- Dec 26, 13:16: journald missed its watchdog and stopped.
- Dec 26, 13:46 and 14:59: SSH authentication timed out.
- Dec 27, 00:29: the kernel OOM killer terminated `llama-server`.
- Dec 27, 02:29: a new SSH session was accepted.

## Evidence

- `llama-server` ran in user tmux scope, not in `strata.service`.
- It held about 29.2 GiB RSS. Its scope reported 29.3 GiB peak and 4 GiB swap peak.
- The box has 30 GiB RAM and a 16 GiB swap file.
- Swap was not full. The kernel still chose the global OOM path.
- Current memory is about 28 GiB available. Swap use is about 49 MiB.

## Ruled out

- The current boot has zero NIC watchdog, carrier-loss, adapter-reset, or DHCP-loss events.
- The NIC is up at 1000 Mb/s full duplex with one combined queue.
- No reboot or kernel panic appears in the journal.
- The router's direct ping of services2 stayed green. Its Strata HTTP alert is a separate symptom.

## Limits

- The exact onset is not proven. External HTTP alerts came before local memory-pressure logs.
- journald stopped logging at 13:16. Some journal entries are out of order.
- The logs prove memory growth. They do not identify the engine bug.
- The repeated SSH errors to aibox at 10.3.1.32 are a separate issue.

## Next steps

- Examine the engine command, model, and memory trend.
- Put manual inference workloads under a managed unit or a cgroup memory limit.
- Keep the single-queue NIC fix. It is not the cause of this event.
