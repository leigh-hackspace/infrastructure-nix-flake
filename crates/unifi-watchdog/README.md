# `unifi-watchdog` — the guard for the one UniFi failure that never recovers

One binary, three modes, one job the rest of the stack is structurally blind to: **a JVM thread wedged inside MongoDB's driver holds the controller's own lock, spins at a full core forever, and looks perfectly healthy from every other angle.**

The full story — what the wedge is, what caused it, and the measurements every threshold here is calibrated against — is [`docs/unifi-os-server.md`](../../docs/unifi-os-server.md) §the 27117 wedge. This file is the trap list for the CLI.

```
unifi-watchdog <check|heal|status> [flags]     # flags: --help
```

| Mode | Used by | Does |
| --- | --- | --- |
| `check` | a human, or any probe that wants an exit code | sample the JVM's threads and decide. `0` healthy / `10` wedged / `20` unknown |
| `heal` | `unifi-watchdog.service`, started by `unifi-watchdog.timer` | decide, and if wedged run the restart it is given — unless the rate limit defers it |
| `status` | a human asking "is it wedged *now*" | print one window's reading, never a verdict, **always exit 0** |

Exit codes are the interface, because a timer leaves no record but its journal: `0` healthy · **`10` wedged** (and, for `heal`, wedged-and-restarted) · `20` cannot tell · `2` bad flags · **`30` the restart command failed** · **`40` wedged but deferred by the rate limit**.

## Files, by job

| File | Owns |
| --- | --- |
| `cli.rs` | argv and its defaults — the flag list the module passes, and the refusals that belong at parse time (no mode, `heal` with no command, `--samples 1`, a zero `--max-threads`) |
| `plan.rs` | the deciding, with no side effects: tick deltas → percent, the two-arm wedge rule, and the rate-limit gate. **No `/proc`, no `Command`, no clock** — that is what makes every branch testable without a JVM |
| `proc.rs` | reading `/proc/<pid>/task/*` — the only file-touching code, and so the only place the field math can be wrong |
| `main.rs` | the sequence, the sampling window, the one external command, and the state file |

## Traps

* **Both arms are required, and neither alone means anything.** The rule is *one thread of the watched class ≥ `--thread-pct` in **every** interval* **and** *≥ `--max-threads` live threads of that name*. The two rows that calibrate it are the real ones: wedged **97.9 % with 236**, healthy **1.6 % with 1**. Spin alone fires on any GC or `C2` compile burst and would restart a controller for no reason; a pile alone fires on any pool that grew and is now idle. Together they are the signature of a lock nobody will ever release — the only state here that never self-clears.
* **`Unknown` is never `Healthy`.** No intervals, a `--java-pid` that does not exist, or the watched class vanishing mid-window (the app restarted under us) all exit `20`. A guard that guesses "fine" when it could not look is the failure mode that hides the incident it exists to catch.
* **A thread born or dead mid-interval has no delta, and gets none.** Its tid is in one snapshot only, so there is no `before` to subtract; counting it as 0 % would dilute a real average and against a tiny `seconds` would invent a 100 %. A JVM recycles tids as it spawns workers, so "present in both snapshots" is the only defensible reading of "the same thread".
* **Different tids taking turns is load, not a wedge.** If the hottest thread of the class changes between intervals, the pool is making progress — which is the opposite of one thread holding the lock. That breaks `Wedged` even when every interval is over the line.
* **One interval under the line breaks "sustained".** Sampling exists to turn a spike into a non-event; the window is `--samples` snapshots and `samples - 1` intervals, and `Wedged` needs all of them.
* **Each interval divides by its own measured wall clock, never the requested `--interval`.** A scheduling hiccup that makes one gap 5.4 s instead of 5.0 s would otherwise inflate that interval's percent, and a false `Wedged` is a live controller restarted.
* **`comm` is parsed by anchoring on the *last* `)` in the line.** A thread name may contain spaces and `)` (`GC Thread`), and splitting on whitespace shifts every later field — silently reading `cutime` as `stime` and reporting a garbage percentage. `proc::parse_stat` is the only parser, and it has the test.
* **A heal records its timestamp *before* it runs the command.** A restart that got as far as initiating the bounce and then lost the box would otherwise leave no record, and the next tick would start a *second* restart while the first is still in flight — two bounces of a live controller inside a minute.
* **A clock that went backwards is not a free pass.** An NTP step or a reboot into a stale RTC makes `now < last`; that reads as "still waiting", never as "0 s remaining, go ahead".
* **A corrupt or missing state file is "never healed", which allows a heal.** Deliberate and asymmetric: a wedged controller burns a core and stalls its worker pool indefinitely, so one extra restart after a filesystem hiccup is the cheaper mistake.
* **`run_bounded` kills its direct child, and the unit still carries `TimeoutStartSec`.** Without a process group, a kill reaches `podman`, not necessarily a grandchild `systemctl` already talking to in-container systemd. The unit's own timeout is the backstop for that grandchild; the in-program bound is what stops *this* process hanging forever.
* **It knows nothing about containers.** `--restart-command` / `--restart-arg` are a program and its argv, supplied by the module — so `podman`, the container name and the unit name live in `machines/services1/services/unifi-os-server.nix` beside the rest of the appliance contract, and this binary cannot restart the wrong thing. **No shell is involved**, so no quoting trap either.
* **`status` always exits 0.** Its non-zero cousins are a verdict; a question from a curious human must not become an alert.
* **No dependencies** (`Cargo.toml` says why): everything needed is a file under `/proc` and one store path the unit puts on `PATH`, and a crates.io graph would dirty every crane-built crate on every box at evaluation time.

## Testing

`just test` runs the workspace (from `crates/` on a box allowed to build — **not `gw`**, rule 22). `plan.rs` carries the behaviour tests, and the two fixtures are the *measured* incident rows rather than invented numbers, so a threshold change has to disagree with reality to break them.

Against a live box, no container access needed (`/proc/<pid>/task/*` is world-readable):

```console
$ just unifi-watchdog-status      # the deployed unit's config and its last verdict
$ just unifi-watchdog-run         # run the timer's check now (may heal — see the recipe)
```

Neither recipe restates a threshold, a container name or a thread name; both read the deployed unit, so neither can lie after the module is retuned.

There is no test that requires a wedged JVM, because the wedge cannot be provoked on demand — it is a driver bug behind a lock. The `Wedged` path is proven by the recorded numbers (97.9 % / 236) and the restart by `--dry-run`, which prints the argv `heal` would run and changes nothing.
