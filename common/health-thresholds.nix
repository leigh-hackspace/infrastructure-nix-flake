# DATA — plain attrset read by `import`; not a module, defines no options.
# The two numbers at which the fleet calls a box's load or memory "bad", in the
# one place both consumers read them: the Prometheus alert rules
# (`machines/services1/services/observability.nix`, which builds these exprs)
# and the Servers tab's health cells (`crates/network-status`, handed the numbers
# by the flags in `machines/gw/network-status.nix`).
#
# One table because the page and the alert board must answer the same question: a
# row the page colours amber is a row the alert board would already have called
# amber, and two copies of one threshold drift the moment somebody retunes one of
# them (rule 2 — shared fact, one place — and the same shape as `common/hosts.nix`
# being read by the scrape rows, the checks and the vhosts).
#
# `loadFactor` is a **multiple of the CPU count**, not an absolute number: a load
# of 3 is saturation on a 2-core box and an idle afternoon on the 12-core one, so
# the factor is the only fact that travels, and the count comes off each box's own
# exporter (`node_cpu_seconds_total` lines with `mode="idle"`). Measured on the four
# flake boxes on 2026-12-01 — services1 load1 2.83 on 4 idle CPU lines, services3's
# exporter answering 174 KB of metrics, aibox's 258 KB — so nothing here is a guess
# about which box is which; the numbers below are the rule, the exporter is the fact.
#
# `memAvailMinPct` is a **share of RAM still available**, not a share used, because
# that is the shape the alert reads: `node_memory_MemAvailable_bytes` is what the box
# can still get, and it is deliberately not `MemFree` — the page cache and the dirty
# buffers are reclaimable, so a box that looks "free of memory" by `MemFree` under
# load is healthy and an alert built on it lies. Same measured day, services1 sits at
# 7.7 GB of 16.6 GB available (46%) with postgres and nginx up, which is a wide margin
# on the rule, not a coincidence it is hiding.
{
  loadFactor = 2;
  memAvailMinPct = 10;
}
