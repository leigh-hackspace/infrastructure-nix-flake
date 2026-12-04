//! The deciding, with no side effects: given samples of one process's threads,
//! say whether it is wedged, and given two timestamps, say whether a heal is
//! allowed to run now.
//!
//! This is the only file that argues about behaviour, and it argues about two
//! questions that look similar and are not the same question:
//!
//! * **"Is a thread hot right now?"** Any busy JVM has hot threads — a JIT
//!   compiler (`C2`), a GC worker, a request being served. A single sample that
//!   reads 100 % means nothing, and an alert that fires on one sample is an alert
//!   that gets muted within a week.
//! * **"Is it wedged?"** A wedge is *sustained* and *shaped*. Sustained: the same
//!   thread is over the line in every interval of the sample window. Shaped: it is
//!   the thread class that is known to wedge, and its pool has piled up behind it.
//!
//! Both halves are required, and the reason is the measured incident
//! (`docs/unifi-os-server.md` §the 27117 wedge, 2026-12-04). The healthy JVM's
//! hottest thread was **1.6 % of a core** with **1** `mongo-db` thread; the wedged
//! JVM's was **97.9 %** with **236**. Those two rows are the whole calibration, and
//! they are why the rule is a conjunction rather than either signal alone:
//!
//! * `spinning` on its own would fire on any legitimately busy box — a GC storm, a
//!   large client table, a `C2` compile burst — and a timer that restarts a
//!   controller on a compile burst is worse than the wedge.
//! * `piled` on its own would fire on any pool that grew, including one that grew
//!   during a slow period and is idle again now.
//! * Both together are the signature: one thread of the wedged class pinned at
//!   ~100 % *while* its own pool queues behind it. That is a lock that will never
//!   be released, which is the only state here that never recovers on its own.
//!
//! Nothing in here sleeps, reads `/proc`, runs a program or reads a clock: the
//! caller supplies ticks, names and timestamps, so every branch below is testable
//! without a container, a JVM or a wall clock.

use std::collections::HashMap;

/// One thread, as read from `/proc/<pid>/task/<tid>/stat` at one instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    /// The kernel's task id, which is what makes "the *same* thread is still hot"
    /// a checkable claim across samples.
    pub tid: u64,
    /// The name the process gave the thread (`comm`), already unwrapped from the
    /// parentheses `/proc` puts around it.
    pub name: String,
    /// `utime + stime` in clock ticks, monotonic for the thread's lifetime.
    pub ticks: u64,
}

/// What the caller is asking about: one thread class, and what counts as wedged.
#[derive(Debug, Clone)]
pub struct Policy {
    /// The thread class whose wedge is recognised (`mongo-db`). Threads of any
    /// other name are never blamed for a wedge, however hot they are.
    pub thread_name: String,
    /// A thread is "spinning" above this share of one core.
    pub thread_pct: f64,
    /// The pool is "piled" at this many live threads of `thread_name`. A healthy
    /// pool has one; the wedged one had 236.
    pub max_threads: usize,
    /// Kernel clock ticks per second, the divisor that turns `utime + stime`
    /// deltas into a share of a core. `USER_HZ` is 100 in the kernel's userland
    /// ABI for every arch this runs on (x86, x86_64, aarch64), so it is a stated
    /// constant rather than a `getconf` spawn — but it is a *parameter*, because
    /// the percentage is only as honest as this number and a test must be able
    /// to prove the arithmetic with it.
    pub ticks_per_second: f64,
}

/// Two consecutive snapshots of a process's threads, as one interval.
#[derive(Debug, Clone)]
pub struct Interval {
    /// Wall-clock seconds between the two snapshots — the divisor, so it must be
    /// the caller's measured elapsed time and never a hoped-for constant.
    pub seconds: f64,
    pub before: Vec<Thread>,
    pub after: Vec<Thread>,
}

/// One thread's share of a core over one interval.
#[derive(Debug, Clone, PartialEq)]
pub struct Hot {
    pub tid: u64,
    pub name: String,
    pub pct: f64,
}

/// What the sample window says, with both halves of the signature reported
/// separately so a reader can see *which* arm triggered.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Nothing in the thread class exceeded the line in every interval, or the
    /// pool never grew past `max_threads`.
    Healthy {
        hottest: Option<Hot>,
        thread_count: usize,
    },
    /// Both arms: `tid` of the named class held ≥ `thread_pct` across the whole
    /// window while ≥ `thread_count` of them existed.
    Wedged {
        tid: u64,
        name: String,
        pct: f64,
        thread_count: usize,
        intervals: usize,
    },
    /// Nothing could be concluded — no intervals, or no matching thread at all.
    /// Reported, never assumed healthy (see `plan::verdict` for which).
    Unknown(&'static str),
}

impl Verdict {
    /// The exit code this verdict contributes to the interface — see `main`.
    pub fn exit_code(&self) -> i32 {
        match self {
            Verdict::Healthy { .. } => 0,
            Verdict::Wedged { .. } => 10,
            Verdict::Unknown(_) => 20,
        }
    }

    pub fn is_wedged(&self) -> bool {
        matches!(self, Verdict::Wedged { .. })
    }
}

/// Per-thread CPU percent for one interval, keyed by `tid`.
///
/// A thread that appears in `after` but not `before` (born mid-interval) or the
/// reverse (died mid-interval) has no defensible delta and is **skipped**, not
/// counted as 0 %: inventing a 0 would dilute a real average, and inventing the
/// full delta against a tiny `seconds` would invent a 100 %. A JVM recycles
/// thread ids as it spawns workers, so a tid present in both snapshots is the
/// only one that means "the same thread".
pub fn per_thread_pct(
    before: &[Thread],
    after: &[Thread],
    seconds: f64,
    ticks_per_second: f64,
) -> HashMap<u64, Hot> {
    let mut out = HashMap::new();
    if seconds <= 0.0 || ticks_per_second <= 0.0 {
        return out;
    }
    let index: HashMap<u64, &Thread> = before.iter().map(|t| (t.tid, t)).collect();
    for t in after {
        if let Some(b) = index.get(&t.tid) {
            // A thread's ticks are monotonic, so a negative delta means the
            // counter wrapped or the tid was reused across a process restart;
            // neither is a measurement, so neither is reported.
            if t.ticks < b.ticks {
                continue;
            }
            let d = t.ticks - b.ticks;
            out.insert(
                t.tid,
                Hot {
                    tid: t.tid,
                    name: t.name.clone(),
                    // ticks -> seconds of CPU -> share of the wall -> percent.
                    pct: (d as f64 / ticks_per_second) / seconds * 100.0,
                },
            );
        }
    }
    out
}

/// The hottest thread *of the watched class* in one interval, if any such thread
/// existed. `None` means the class was absent from the snapshot, which is not the
/// same as "nothing was hot".
pub fn hottest_named(intervals: &HashMap<u64, Hot>, name: &str) -> Option<Hot> {
    intervals
        .values()
        .filter(|h| h.name == name)
        .max_by(|a, b| a.pct.partial_cmp(&b.pct).unwrap_or(std::cmp::Ordering::Equal))
        .cloned()
}

/// Decide from a window of intervals. See the module header for why both arms
/// must hold.
pub fn verdict(policy: &Policy, window: &[Interval]) -> Verdict {
    if window.is_empty() {
        return Verdict::Unknown("no samples taken");
    }

    let mut spinning: Option<Hot> = None;
    let mut same_tid = true;
    let mut first_tid: Option<u64> = None;

    for iv in window {
        let pcts = per_thread_pct(&iv.before, &iv.after, iv.seconds, policy.ticks_per_second);
        let Some(hot) = hottest_named(&pcts, &policy.thread_name) else {
            // The class vanished mid-window (the app restarted under us). That is
            // not a healthy verdict and not a wedge: report it and let the timer
            // re-check on the next tick.
            return Verdict::Unknown("watched thread class absent from a sample");
        };
        if hot.pct < policy.thread_pct {
            // One interval under the line breaks "sustained", which is the whole
            // point of sampling: a GC or compile spike stops being a wedge.
            return Verdict::Healthy {
                hottest: Some(hot),
                thread_count: count_named(&iv.after, &policy.thread_name),
            };
        }
        match first_tid {
            None => first_tid = Some(hot.tid),
            Some(t) if t != hot.tid => same_tid = false,
            _ => {}
        }
        spinning = Some(hot);
    }

    let Some(hot) = spinning else {
        return Verdict::Unknown("no samples taken");
    };
    if !same_tid {
        // Different threads of the class took turns being the hottest: that is a
        // loaded pool making progress, which is the opposite of one thread
        // holding a lock nobody else can get.
        return Verdict::Healthy {
            hottest: Some(hot),
            thread_count: count_named(&window[window.len() - 1].after, &policy.thread_name),
        };
    }

    let thread_count = count_named(&window[window.len() - 1].after, &policy.thread_name);
    if thread_count < policy.max_threads {
        return Verdict::Healthy {
            hottest: Some(hot),
            thread_count,
        };
    }

    Verdict::Wedged {
        tid: hot.tid,
        name: hot.name.clone(),
        pct: hot.pct,
        thread_count,
        intervals: window.len(),
    }
}

fn count_named(threads: &[Thread], name: &str) -> usize {
    threads.iter().filter(|t| t.name == name).count()
}

/// Whether a heal may run now, given when the last one did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealGate {
    /// Run it.
    Proceed,
    /// A previous heal is inside `min_interval`, so wait (`last` and the
    /// remaining seconds are for the log line).
    Deferred { last: u64, remaining: u64 },
    /// No record of a previous heal.
    Never,
}

/// The rate limit, as a pure comparison.
///
/// The window exists because a wedge is not always fixable by a restart: if the
/// trigger is still true (a full disk, a dying SSD) the app re-wedges minutes
/// after every boot, and an untimed timer would cycle the controller — and every
/// device session with it — forever. One heal per `min_interval` bounds the damage
/// to a known worst case while the alert that the heal unit's exit code raises
/// gets a human to the actual cause.
pub fn heal_gate(last: Option<u64>, now: u64, min_interval: u64) -> HealGate {
    match last {
        None => HealGate::Never,
        Some(l) if now < l => HealGate::Deferred {
            // A clock that went backwards (an NTP step, a reboot into a stale
            // RTC) must not become a free pass: treat it as "still waiting".
            // Saturating so the absurd difference cannot wrap into a negative
            // that would read as "remaining 0, go ahead".
            last: l,
            remaining: l.saturating_sub(now),
        },
        Some(l) if now - l < min_interval => HealGate::Deferred {
            last: l,
            remaining: min_interval - (now - l),
        },
        Some(_) => HealGate::Proceed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            thread_name: "mongo-db".into(),
            thread_pct: 90.0,
            max_threads: 16,
            ticks_per_second: 100.0,
        }
    }

    fn t(tid: u64, name: &str, ticks: u64) -> Thread {
        Thread {
            tid,
            name: name.into(),
            ticks,
        }
    }

    /// One interval of `seconds` in which `tid` used `ticks` of CPU.
    fn iv(tid: u64, name: &str, ticks: u64, seconds: f64) -> Interval {
        Interval {
            seconds,
            before: vec![t(tid, name, 0)],
            after: vec![t(tid, name, ticks)],
        }
    }

    /// The two real measurements from 2026-12-04, as fixtures: the wedged JVM at
    /// 97.9 % with 236 `mongo-db` threads, and the healthy one at 1.6 % with 1.
    ///
    /// The spinning tid is deliberately the *highest* in the pool. `max_by` keeps
    /// the first of equal maxima, so a fixture whose hot thread was `tid 1000`
    /// would pass even if selection returned the lowest tid in the pool — which
    /// would make `same_tid`'s "the *same* thread held it across every interval"
    /// claim look tested when it was never checked. `1235` only answers if the
    /// hottest thread really is the one found.
    fn wedged_window() -> Vec<Interval> {
        (0..3)
            .map(|_| Interval {
                seconds: 5.0,
                before: (0..236).map(|i| t(1000 + i, "mongo-db", 0)).collect(),
                after: (0..236)
                    .map(|i| t(1000 + i, "mongo-db", if i == 235 { 500 } else { 0 }))
                    .collect(),
            })
            .collect()
    }

    fn healthy_window() -> Vec<Interval> {
        (0..3)
            .map(|_| Interval {
                seconds: 5.0,
                before: vec![t(7, "mongo-db", 0), t(8, "C2", 0)],
                after: vec![t(7, "mongo-db", 8), t(8, "C2", 150)],
            })
            .collect()
    }

    #[test]
    fn the_measured_wedge_is_a_wedge() {
        let v = verdict(&policy(), &wedged_window());
        assert!(
            matches!(v, Verdict::Wedged { tid: 1235, thread_count: 236, intervals: 3, .. }),
            "{v:?}"
        );
        assert_eq!(v.exit_code(), 10);
    }

    #[test]
    fn the_measured_healthy_state_is_healthy() {
        // 8 ticks over 5 s at 100 Hz is 1.6 % of a core — the real number.
        let v = verdict(&policy(), &healthy_window());
        assert!(matches!(v, Verdict::Healthy { thread_count: 1, .. }), "{v:?}");
        assert_eq!(v.exit_code(), 0);
    }

    #[test]
    fn a_hot_thread_of_another_class_never_blames_the_watched_one() {
        // `C2` at 300 % with no `mongo-db` thread at all: a compile burst.
        let w = vec![Interval {
            seconds: 1.0,
            before: vec![t(8, "C2", 0)],
            after: vec![t(8, "C2", 300)],
        }];
        assert_eq!(
            verdict(&policy(), &w),
            Verdict::Unknown("watched thread class absent from a sample")
        );
    }

    #[test]
    fn one_cool_interval_breaks_sustained() {
        let mut w = wedged_window();
        // The same tid, one interval under the line: 10 ticks / 100 Hz over 5 s
        // is 2 %.
        w[1] = iv(1235, "mongo-db", 10, 5.0); // a dip
        assert!(matches!(
            verdict(&policy(), &w),
            Verdict::Healthy { .. }
        ));
    }

    #[test]
    fn a_pile_with_no_spin_is_not_a_wedge() {
        let w = vec![Interval {
            seconds: 5.0,
            before: (0..236).map(|i| t(1000 + i, "mongo-db", 0)).collect(),
            after: (0..236).map(|i| t(1000 + i, "mongo-db", 5)).collect(),
        }];
        assert!(matches!(
            verdict(&policy(), &w),
            Verdict::Healthy { thread_count: 236, .. }
        ));
    }

    #[test]
    fn a_spin_with_a_small_pool_is_not_a_wedge() {
        let w = vec![iv(1235, "mongo-db", 500, 5.0); 3];
        assert!(matches!(
            verdict(&policy(), &w),
            Verdict::Healthy { thread_count: 1, .. }
        ));
    }

    #[test]
    fn different_threads_taking_turns_is_load_not_a_wedge() {
        let w = vec![
            iv(1235, "mongo-db", 500, 5.0),
            iv(1236, "mongo-db", 500, 5.0),
        ];
        assert!(matches!(verdict(&policy(), &w), Verdict::Healthy { .. }));
    }

    #[test]
    fn an_empty_window_is_unknown_never_healthy() {
        assert_eq!(
            verdict(&policy(), &[]),
            Verdict::Unknown("no samples taken")
        );
        assert_eq!(Verdict::Unknown("x").exit_code(), 20);
    }

    #[test]
    fn a_thread_born_or_died_mid_interval_has_no_delta() {
        let pcts = per_thread_pct(
            &[t(1, "mongo-db", 0)],
            &[t(1, "mongo-db", 500), t(2, "mongo-db", 999)],
            5.0,
            100.0,
        );
        assert!(pcts.contains_key(&1));
        assert!(!pcts.contains_key(&2), "a new tid is not a measurement");
    }

    #[test]
    fn a_reused_tid_with_a_negative_delta_is_dropped() {
        let pcts = per_thread_pct(&[t(1, "mongo-db", 900)], &[t(1, "mongo-db", 100)], 5.0, 100.0);
        assert!(pcts.is_empty());
    }

    #[test]
    fn a_zero_length_interval_yields_nothing_rather_than_infinity() {
        assert!(per_thread_pct(&[t(1, "x", 0)], &[t(1, "x", 500)], 0.0, 100.0).is_empty());
        assert!(per_thread_pct(&[t(1, "x", 0)], &[t(1, "x", 500)], 5.0, 0.0).is_empty());
    }

    #[test]
    fn percentages_match_the_measured_arithmetic() {
        // 2448 ticks / 100 Hz over 25.0 s = 97.92 % — the 2026-12-04 reading.
        let pcts = per_thread_pct(&[t(1, "mongo-db", 0)], &[t(1, "mongo-db", 2448)], 25.0, 100.0);
        assert!((pcts[&1].pct - 97.92).abs() < 0.01, "{}", pcts[&1].pct);
    }

    #[test]
    fn the_first_heal_is_never_deferred() {
        assert_eq!(heal_gate(None, 1_000, 3600), HealGate::Never);
    }

    #[test]
    fn a_recent_heal_is_deferred_with_the_time_left() {
        assert_eq!(
            heal_gate(Some(1_000), 1_600, 3600),
            HealGate::Deferred { last: 1_000, remaining: 3000 }
        );
    }

    #[test]
    fn a_heal_outside_the_window_may_run_again() {
        assert_eq!(heal_gate(Some(1_000), 4_600, 3600), HealGate::Proceed);
    }

    #[test]
    fn a_clock_that_went_backwards_is_not_a_free_pass() {
        // An NTP step back must not read as "0 s remaining, go".
        assert_eq!(
            heal_gate(Some(5_000), 4_000, 3600),
            HealGate::Deferred { last: 5_000, remaining: 1_000 }
        );
    }
}
