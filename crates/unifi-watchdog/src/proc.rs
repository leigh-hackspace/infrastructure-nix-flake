//! Reading a process's threads out of `/proc`, and nothing else.
//!
//! This is the only file that touches the filesystem, so it is the only place a
//! parse can be wrong — which is why the field math lives here and the *meaning*
//! of the numbers lives in [`crate::plan`].
//!
//! Two `/proc` traps are load-bearing, and both were paid for on the live box
//! while diagnosing the incident they now guard:
//!
//! * **`comm` is wrapped in parentheses and may contain anything**, including
//!   spaces and `)`. Splitting the line on whitespace breaks every thread whose
//!   name has a space (`GC Thread`, `VM Thread`), which shifts every later field
//!   and silently reads `cutime` as `stime`. The parse below anchors on the
//!   **last** `)` in the line, which is where `comm` provably ends, and indexes
//!   the fields after it.
//! * **A thread's `tid` is also its task directory name**: `/proc/<pid>/task/*`
//!   lists one entry per thread, so thread enumeration and per-thread counters
//!   come from the same directory listing and cannot disagree.
//!
//! `comm` here is the container's view of the thread name; the kernel-level task
//! id is the host's. They are the same number for a thread of a process we are
//! watching from outside its PID namespace, which is what makes a `plan::Verdict`
//! tid greppable in a `SIGQUIT` thread dump taken *inside* the container — see
//! `docs/unifi-os-server.md` §the 27117 wedge, where `nid=365437` in the dump and
//! host tid `616661` are the same thread's two names, and only the accumulated
//! `cpu=` figure ties them together.

use std::fs;
use std::io::Read;

use super::plan::Thread;

/// Every thread of `pid` as (tid, comm, utime+stime ticks).
///
/// A thread that disappears between the directory listing and the `stat` read
/// (which happens constantly in a churning JVM pool) is skipped, not an error:
/// an unreadable counter is "not sampled", and a snapshot missing a few threads
/// still supports both of `plan`'s arms — a smaller `thread_count` only makes a
/// wedge *harder* to declare, which is the safe direction to be wrong in.
pub fn threads(pid: u64) -> Result<Vec<Thread>, String> {
    let dir = format!("/proc/{pid}/task");
    let entries = fs::read_dir(&dir)
        .map_err(|e| format!("cannot list {dir}: {e}"))?
        .filter_map(|e| e.ok())
        .collect::<Vec<_>>();

    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let Some(tid) = e.file_name().to_string_lossy().parse::<u64>().ok() else {
            continue; // "." and ".." or anything non-numeric is not a tid
        };
        let path = format!("{dir}/{tid}/stat");
        let Ok(mut f) = fs::File::open(&path) else {
            continue; // exited between listing and open: not sampled
        };
        let mut raw = String::new();
        if f.read_to_string(&mut raw).is_err() {
            continue;
        }
        let Some((name, fields)) = parse_stat(&raw) else {
            continue; // unparseable line: skip rather than guess a field index
        };
        // `fields` is indexed from `state`, which is field 3 of the line, so
        // utime (field 14) is fields[11] and stime (field 15) is fields[12].
        let utime = fields.get(11).and_then(|v| v.parse::<u64>().ok());
        let stime = fields.get(12).and_then(|v| v.parse::<u64>().ok());
        match (utime, stime) {
            (Some(u), Some(s)) => out.push(Thread {
                tid,
                name,
                ticks: u + s,
            }),
            _ => continue,
        }
    }
    Ok(out)
}

/// Split one `/proc/<pid>/task/<tid>/stat` line into `(comm, fields_after_comm)`.
pub fn parse_stat(raw: &str) -> Option<(String, Vec<&str>)> {
    let open = raw.find('(')?;
    // The LAST ')' is what closes comm — an embedded ')' inside a thread name
    // cannot move it, because the kernel writes the real closing paren last.
    let close = raw.rfind(')')?;
    if close < open {
        return None;
    }
    let name = &raw[open + 1..close];
    let fields: Vec<&str> = raw[close + 1..].split_whitespace().collect();
    if fields.is_empty() {
        return None;
    }
    Some((name.to_string(), fields))
}

/// The single process on this box whose JVM is the Network Application.
///
/// Exactly one match is required, deliberately: `services1` runs one JVM, and
/// "the only `java` process" is a fact the unit can rely on. Zero means the
/// controller is not up (nothing to watch — the caller reports *unknown*, not
/// healthy). Two or more means the guess would be a coin flip between a real
/// wedge and a stray JVM, so it is refused loudly and the operator passes
/// `--java-pid`. Choosing silently would make a wrong answer look like a
/// healthy box.
pub fn discover_java_pid() -> Result<u64, Discover> {
    let mut found = Vec::new();
    let Ok(root) = fs::read_dir("/proc") else {
        return Err(Discover::Unreadable("/proc is not readable".into()));
    };
    for e in root.filter_map(|e| e.ok()) {
        let Some(pid) = e.file_name().to_string_lossy().parse::<u64>().ok() else {
            continue;
        };
        let Ok(mut f) = fs::File::open(format!("/proc/{pid}/comm")) else {
            continue; // exited, or not a process
        };
        let mut s = String::new();
        if f.read_to_string(&mut s).is_err() {
            continue;
        }
        if s.trim() == "java" {
            found.push(pid);
        }
    }
    match found.len() {
        0 => Err(Discover::None),
        1 => Ok(found[0]),
        _ => Err(Discover::Ambiguous(found)),
    }
}

pub enum Discover {
    /// No JVM at all: the controller is down, which is a different problem.
    None,
    /// More than one JVM: refuse to pick.
    Ambiguous(Vec<u64>),
    /// `/proc` itself unusable.
    Unreadable(String),
}

/// The clock the kernel counts ticks in, so a percentage is arithmetic rather
/// than an assumption. `USER_HZ` is 100 in the kernel's userland ABI for every
/// arch this runs on, so it is a stated constant rather than a `getconf` spawn —
/// and it is handed to `plan::Policy`, so the arithmetic is provable in a test.
pub const CLK_TCK: f64 = 100.0;

#[cfg(test)]
mod tests {
    use super::parse_stat;

    #[test]
    fn a_plain_comm_and_its_field_indices() {
        let (name, f) = parse_stat("616661 (mongo-db) R 1592377 1594840 0 0 -1 4194560 0 0 0 0 8241472 0 0 0 39 0 0").unwrap();
        assert_eq!(name, "mongo-db");
        assert_eq!(f[0], "R", "the field after comm is state");
        // utime is line-field 14 => f[11]; stime is 15 => f[12].
        assert_eq!(f[11], "8241472");
    }

    #[test]
    fn a_comm_containing_a_paren_still_anchors_on_the_last_one() {
        // The kernel writes comm verbatim between '(' and the final ')'; a name
        // with a ')' inside must not shift the numeric fields.
        let (name, f) = parse_stat("12 (a ) b) S 1 2 3 4 5 6 7 8 9 10 11 12 13").unwrap();
        assert_eq!(name, "a ) b");
        assert_eq!(f[0], "S");
    }

    #[test]
    fn a_comm_containing_spaces_does_not_shift_the_fields() {
        let (name, f) = parse_stat("42 (GC Thread) S 1 2 3 0 0 0 0 0 0 0 500 12").unwrap();
        assert_eq!(name, "GC Thread");
        assert_eq!(f[11], "500", "utime must still be f[11]");
    }

    #[test]
    fn a_malformed_line_is_none_rather_than_a_wrong_index() {
        assert!(parse_stat("garbage").is_none());
        assert!(parse_stat("(unbalanced S 1 2").is_none());
    }
}
