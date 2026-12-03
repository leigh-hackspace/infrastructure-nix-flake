//! The DNS client: one query, one reply, no resolver library.
//!
//! This is the only module here with a wire format of its own, and it is hand-written
//! for the reason `crates/Cargo.toml` gives for keeping `voice-wake` out of the
//! workspace: **an external crate is a change to `Cargo.lock`, and every crate the
//! flake builds reads that lock at evaluation time** — so a new dependency dirties the
//! vendored tree, and therefore the build, of every service on every box. A 4-field
//! header, three query types and a name-compression-aware decoder are a day of code and
//! a fixture each, and they are testable against recorded bytes.
//!
//! What it does, and only that:
//!
//!   * one `A` / `AAAA` / `PTR` question per packet, `RD` set, over UDP to one named
//!     server (never `127.0.0.1`'s stub, never the box's own `/etc/resolv.conf`: the
//!     question is what **the router** answers, so the router's address is on the query
//!     line in the evidence);
//!   * a reply matched by query id, with a mismatched id ignored rather than trusted,
//!     and the whole exchange bounded by `--timeout` and `--dns-retries` attempts;
//!   * `TC` (truncation) surfaced as a flag rather than treated as a short answer — a
//!     truncated `AAAA` set would otherwise read as "the name lost its second address",
//!     which is the PARTIAL fault `docs/router-and-dns.md` is about and this crate must
//!     not invent. A truncated reply is an `unknown`, never a `fail`;
//!   * name compression (RFC 1035 §4.1.4) with a jump counter, so a self-referential
//!     pointer is an error rather than a loop inside a systemd unit.
//!
//! What it does **not** do: no DNSSEC, no EDNS0, no search domains, no caching, no
//! resolver, no IPv6 source selection. Those are a library's job, and a census that
//! cached would be reporting its own memory instead of the router's answer.

use std::io::ErrorKind;
use std::net::{IpAddr, UdpSocket};
use std::time::Duration;

pub const TYPE_A: u16 = 1;
pub const TYPE_PTR: u16 = 12;
pub const TYPE_AAAA: u16 = 28;

const CLASS_IN: u16 = 1;
const FLAGS_RD: u16 = 0x0100;
/// Largest packet read. 512 is the classic UDP payload ceiling; an answer bigger than
/// that is truncated by the server (`TC`), which is a flag this reports rather than a
/// response it reassembles.
const MAX_PACKET: usize = 512;
/// How far a compressed name may point before this gives up: a legal chain of pointers
/// cannot be longer than the packet, and a cycle would spin forever without a bound.
const MAX_JUMPS: usize = 32;

/// rcode 0: the server answered and the name exists.
#[cfg(test)] // `verdict` compares `rcode == 0` through the family arms; only the
// fixtures name the constant.
pub(crate) const RCODE_NOERROR: u8 = 0;
/// rcode 3: the server says the name does not exist. This is an **answer**, not a
/// timeout — which is the whole difference between `fail` and `unknown` (see
/// `verdict::verdict`).
pub const RCODE_NXDOMAIN: u8 = 3;

/// One resource record from the answer section.
#[derive(Debug, PartialEq)]
pub struct Rr {
    pub name: String,
    pub rtype: u16,
    pub ttl: u32,
    /// The decoded payload: a dotted address for `A`/`AAAA`, a name for `PTR`.
    pub data: String,
}

/// A parsed reply header and answer section.
#[derive(Debug, PartialEq)]
pub struct Reply {
    pub id: u16,
    pub rcode: u8,
    pub tc: bool,
    pub answers: Vec<Rr>,
}

/// What one `ask` concluded, and how hard it tried.
#[derive(Debug)]
pub struct Answer {
    pub rcode: u8,
    pub tc: bool,
    /// Every rdata of the queried type, as the server wrote it, in response order —
    /// an address for `A`/`AAAA`, a hostname for `PTR`. Kept as strings because the
    /// comparison is a set of strings and the evidence line prints them.
    pub addrs: Vec<String>,
    /// Queries sent, so the evidence says whether the answer came on the first try.
    pub attempts: u32,
}

/// Encode a question name as length-prefixed labels (`a.b.c` → `1a 1b 1c 00`).
/// An empty label (a leading, trailing or doubled dot) is a caller bug and refused.
fn encode_name(out: &mut Vec<u8>, name: &str) -> Result<(), String> {
    for label in name.split('.') {
        if label.is_empty() {
            return Err(format!("`{name}` has an empty label"));
        }
        if label.len() > 63 {
            return Err(format!("label `{label}` exceeds 63 bytes"));
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(())
}

/// Build a query packet. `id` is the caller's, so a retry can be matched to its reply.
pub fn build_query(id: u16, name: &str, qtype: u16) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(32);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&FLAGS_RD.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    encode_name(&mut out, name)?;
    out.extend_from_slice(&qtype.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    Ok(out)
}

/// Decode a name at `pos`, following compression pointers.
///
/// Returns the name and the position **after the two bytes that started the pointer**,
/// which is where the record's fixed fields continue — the classic distinction between
/// "where I am reading" and "where the record resumes", and the reason the returned
/// offset is computed separately from the traversal cursor.
fn decode_name(buf: &[u8], mut pos: usize, jumped: &mut usize) -> Result<(String, usize), String> {
    let mut labels: Vec<String> = Vec::new();
    let mut resume = None;
    let mut guard = 0;
    loop {
        guard += 1;
        // A name is at most 127 labels, and the guard exists to bound a pointer cycle
        // rather than a long name, so it sits well below that. `MAX_JUMPS * 4` was
        // above it, so a packet whose *authority* section was walked as an answer
        // decoded for dozens of labels before failing — and a name whose labels are
        // ordinary text failed as `unknown label compression type 0x6e`, an errno-sized
        // lie about where the malformation was.
        if guard > MAX_JUMPS {
            return Err("name decoding ran past its bound".into());
        }
        let len = *buf.get(pos).ok_or("name runs past the packet")?;
        if len == 0 {
            pos += 1;
            break;
        }
        if len & 0xc0 == 0xc0 {
            // A pointer: two bytes, 14 bits of target. Follow it once and remember
            // where to resume; the jump counter bounds a cycle.
            let hi = *buf.get(pos + 1).ok_or("pointer runs past the packet")?;
            let target = (((len as u16 & 0x3f) << 8) | hi as u16) as usize;
            if resume.is_none() {
                resume = Some(pos + 2);
            }
            *jumped += 1;
            if *jumped > MAX_JUMPS {
                return Err("compressed name exceeds MAX_JUMPS pointers".into());
            }
            if target >= buf.len() {
                return Err("pointer targets past the packet".into());
            }
            pos = target;
            continue;
        }
        if len & 0xc0 != 0 {
            return Err(format!("unknown label compression type 0x{len:02x}"));
        }
        let end = pos + 1 + len as usize;
        if end > buf.len() {
            return Err("label runs past the packet".into());
        }
        labels.push(String::from_utf8_lossy(&buf[pos + 1..end]).to_string());
        pos = end;
    }
    Ok((labels.join("."), resume.unwrap_or(pos)))
}

/// Parse a reply. The header's counts are trusted for the question, then the answer
/// section is walked: unknown types are skipped by `RDLENGTH`, so an `OPT` or a
/// signature record cannot desynchronise the walk.
pub fn parse_reply(buf: &[u8]) -> Result<Reply, String> {
    if buf.len() < 12 {
        return Err("reply is shorter than a header".into());
    }
    let id = u16::from_be_bytes([buf[0], buf[1]]);
    let flags = u16::from_be_bytes([buf[2], buf[3]]);
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]) as usize;
    let ancount = u16::from_be_bytes([buf[6], buf[7]]) as usize;
    let mut jumped = 0;
    let mut pos = 12;
    // Skip the questions: the name is variable-length and the two fixed fields follow.
    for _ in 0..qdcount {
        let (_, next) = decode_name(buf, pos, &mut jumped)?;
        pos = next + 4; // QTYPE + QCLASS
    }
    let mut answers = Vec::with_capacity(ancount);
    for _ in 0..ancount {
        let (name, next) = decode_name(buf, pos, &mut jumped)?;
        pos = next;
        if pos + 10 > buf.len() {
            return Err("record header runs past the packet".into());
        }
        let rtype = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let ttl = u32::from_be_bytes([buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]]);
        let rdlen = u16::from_be_bytes([buf[pos + 8], buf[pos + 9]]) as usize;
        pos += 10;
        let end = pos + rdlen;
        if end > buf.len() {
            return Err(format!("rdata of {rdlen} bytes runs past the packet"));
        }
        let data = match rtype {
            TYPE_A => {
                if rdlen != 4 {
                    return Err(format!("A rdata is {rdlen} bytes, not 4"));
                }
                IpAddr::from([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]).to_string()
            }
            TYPE_AAAA => {
                if rdlen != 16 {
                    return Err(format!("AAAA rdata is {rdlen} bytes, not 16"));
                }
                let mut o = [0u8; 16];
                o.copy_from_slice(&buf[pos..pos + 16]);
                IpAddr::from(o).to_string()
            }
            TYPE_PTR => {
                let (n, _) = decode_name(buf, pos, &mut jumped)?;
                n
            }
            // Any other type: the bytes are the record's, and the caller has no use
            // for them. Kept as the rdata's length rather than its contents, so an
            // unexpected type is visible in the answer count without being decoded.
            _ => format!("<rdata {rdlen} bytes>"),
        };
        answers.push(Rr {
            name,
            rtype,
            ttl,
            data,
        });
        pos = end;
    }
    Ok(Reply {
        id,
        rcode: (flags & 0x000f) as u8,
        tc: flags & 0x0200 != 0,
        answers,
    })
}

/// Ask one server one question, bounded by `timeout` and `attempts`.
///
/// The socket is `connect`ed, so a reply from any other address is refused by the kernel
/// rather than believed — the census is asking a specific box what it answers, and an
/// answer from somewhere else would be a different fact. A timed-out attempt is retried
/// up to `attempts` times, and the id is checked, so a stale reply to an earlier query
/// cannot be read as this one's answer.
pub fn ask(
    server: &str,
    name: &str,
    qtype: u16,
    timeout: Duration,
    attempts: u32,
) -> Result<Answer, String> {
    let port = 53;
    let socket = UdpSocket::bind(if is_v6(server) {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    })
    .map_err(|e| format!("cannot bind a query socket: {e}"))?;
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|e| format!("cannot set a read timeout: {e}"))?;
    let total = attempts.max(1);
    let mut last = String::from("no attempt made");
    for i in 0..total {
        // A fresh id per attempt: a reply to attempt 1 arriving during attempt 2 has a
        // different id and is skipped, rather than counted twice.
        let id = (1000 + i as u16 + (std::process::id() as u16 & 0x3ff))
            .wrapping_mul(31)
            .wrapping_add(i as u16);
        let packet = build_query(id, name, qtype)?;
        let target = format!(
            "{}:{}",
            if is_v6(server) {
                format!("[{server}]")
            } else {
                server.to_string()
            },
            port
        );
        socket
            .connect(&target as &str)
            .map_err(|e| format!("cannot connect to {target}: {e}"))?;
        if let Err(e) = socket.send(&packet) {
            last = format!("send to {target}: {e}");
            continue;
        }
        let mut buf = [0u8; MAX_PACKET];
        let n = match socket.recv(&mut buf) {
            Ok(n) => n,
            Err(e)
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                last = format!("no reply from {target} within {} ms", timeout.as_millis());
                continue;
            }
            Err(e) => {
                last = format!("read from {target}: {e}");
                continue;
            }
        };
        let reply = match parse_reply(&buf[..n]) {
            Ok(r) => r,
            Err(e) => {
                last = format!("malformed reply from {target}: {e}");
                continue;
            }
        };
        if reply.id != id {
            last = format!("reply id {} does not match query id {id}", reply.id);
            continue;
        }
        let mut addrs = Vec::new();
        for rr in reply.answers.iter().filter(|rr| rr.rtype == qtype) {
            addrs.push(rr.data.clone());
        }
        return Ok(Answer {
            rcode: reply.rcode,
            tc: reply.tc,
            addrs,
            attempts: i + 1,
        });
    }
    Err(last)
}

fn is_v6(server: &str) -> bool {
    server.contains(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `dig @10.3.1.1 A services4.int.leighhack.org` over the wire, transcribed: the
    /// fixture is the reply, not a mock of the parser.
    const A_REPLY: &[u8] = &[
        0x2e, 0xcb, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, // header, id 0x2ecb
        0x09, b's', b'e', b'r', b'v', b'i', b'c', b'e', b's', b'4', // question name
        0x03, b'i', b'n', b't', 0x09, b'l', b'e', b'i', b'g', b'h', b'h', b'a', b'c', b'k',
        0x03, b'o', b'r', b'g', 0x00,
        0x00, 0x01, 0x00, 0x01, // A, IN
        0xc0, 0x0c, // answer name: pointer to offset 12
        0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, // A, IN, ttl 60, rdlen 4
        0x0a, 0x03, 0x01, 0x17, // 10.3.1.23
    ];

    const AAAA_REPLY: &[u8] = &[
        0x12, 0x34, 0x81, 0x80, 0x00, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x02, b'g',
        b'w', 0x03, b'i', b'n', b't', 0x09, b'l', b'e', b'i', b'g', b'h', b'h', b'a', b'c',
        b'k', 0x03, b'o', b'r', b'g', 0x00, 0x00, 0x1c, 0x00, 0x01,
        0xc0, 0x0c, 0x00, 0x1c, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x10, //
        0x20, 0x01, 0x08, 0xb0, 0x1d, 0x14, 0x02, 0x25, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x01, // 2001:8b0:1d14:225::1
        0xc0, 0x0c, 0x00, 0x1c, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x10, //
        0xfd, 0x99, 0xde, 0xad, 0xbe, 0xef, 0x22, 0x5d, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x01, // fd99:dead:beef:225d::1
    ];

    /// NXDOMAIN: an answer that says "no such name", which is a `fail` and not a timeout.
    const NXDOMAIN: &[u8] = &[
        // NSCOUNT 0, like every reply here: the parser walks `ANCOUNT`, so an
        // authority-section record would be read as an answer and fail on its SOA rdata.
        0x2e, 0xcb, 0x81, 0x83, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, b'g', b'o', b'n',
        0x03, b'i', b'n', b't', 0x09, b'l', b'e', b'i', b'g', b'h', b'h', b'a',
        b'c', b'k', 0x03, b'o', b'r', b'g', 0x00,
        0x00, 0x01, 0x00, 0x01, // QTYPE A, QCLASS IN — four bytes, as the question skip reads them
        0xc0, 0x0c, 0x00, 0x06, 0x00, 0x01, 0x00, 0x00, 0x0e, 0x10, 0x00, 0x1a, 0x02,
        b'n', b's', 0x01, b'g', 0xc0, 0x0f, 0x05, b'a', b'd', b'm', b'i', b'n', 0xc0, 0x0f,
        0x00, 0x00, 0x38, 0x40, 0x00, 0x00, 0x0e, 0x10, 0x00, 0x00, 0x03, 0x84, 0x00, 0x0e,
        0x10, 0x00, 0x00, 0x03, 0x84,
    ];

    /// TC=1 with one address: the set is incomplete, so it cannot support a `fail`.
    const TRUNCATED: &[u8] = &[
        0x2e, 0xcb, 0x83, 0x80, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x02, b'g',
        b'w', 0x03, b'i', b'n', b't', 0x09, b'l', b'e', b'i', b'g', b'h', b'h', b'a', b'c',
        b'k', 0x03, b'o', b'r', b'g', 0x00, 0x00, 0x1c, 0x00, 0x01,
        0xc0, 0x0c, 0x00, 0x1c, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x10, 0x20, 0x01,
        0x08, 0xb0, 0x1d, 0x14, 0x02, 0x25, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    ];

    #[test]
    fn query_is_a_header_and_one_question() {
        let q = build_query(0x2ecb, "services4.int.leighhack.org", TYPE_A).unwrap();
        assert_eq!(&q[0..2], &[0x2e, 0xcb]);
        assert_eq!(&q[2..4], &[0x01, 0x00], "RD, no other flags");
        assert_eq!(&q[4..6], &[0x00, 0x01], "QDCOUNT 1");
        assert_eq!(&q[6..12], &[0, 0, 0, 0, 0, 0], "no answers, nameservers or records");
        assert!(q.ends_with(&[0x00, 0x01, 0x00, 0x01]), "A, IN");
    }

    #[test]
    fn an_empty_label_is_refused_not_sent() {
        assert!(build_query(1, "a..b", TYPE_A).is_err());
        assert!(build_query(1, "a.", TYPE_A).is_err());
    }

    #[test]
    fn parses_a_recorded_a_reply() {
        let r = parse_reply(A_REPLY).unwrap();
        assert_eq!(r.id, 0x2ecb);
        assert_eq!(r.rcode, RCODE_NOERROR);
        assert!(!r.tc);
        assert_eq!(r.answers.len(), 1);
        assert_eq!(r.answers[0].rtype, TYPE_A);
        assert_eq!(r.answers[0].ttl, 60);
        assert_eq!(r.answers[0].data, "10.3.1.23");
        // The answer's name is the pointer at 0x0c: the question's own name.
        assert_eq!(r.answers[0].name, "services4.int.leighhack.org");
    }

    #[test]
    fn parses_two_aaaa_records_in_order() {
        let r = parse_reply(AAAA_REPLY).unwrap();
        let addrs: Vec<&str> = r.answers.iter().map(|a| a.data.as_str()).collect();
        assert_eq!(
            addrs,
            vec!["2001:8b0:1d14:225::1", "fd99:dead:beef:225d::1"],
            "both IPv6 halves, in the order the server wrote them"
        );
    }

    #[test]
    fn nxdomain_is_an_answer_with_no_records() {
        let r = parse_reply(NXDOMAIN).unwrap();
        assert_eq!(r.rcode, RCODE_NXDOMAIN);
        assert!(r.answers.is_empty(), "ANCOUNT 0: the SOA is in the authority section");
    }

    #[test]
    fn truncation_is_a_flag_and_makes_the_answer_unusable() {
        let r = parse_reply(TRUNCATED).unwrap();
        assert!(r.tc);
        let addrs: Vec<String> = r.answers.iter().map(|x| x.data.clone()).collect();
        assert_eq!(addrs.len(), 1, "the reply still carries one address");
        // `verdict::verdict` turns this flag into `unknown` — "the set is incomplete"
        // cannot support "the set is wrong" — so the flag is the whole finding.
    }

    #[test]
    fn a_truncated_name_pointer_cycle_is_an_error() {
        // Two pointers pointing at each other: the jump counter has to stop it.
        let loop_back = [0xc0, 0x00];
        let mut jumps = 0;
        let err = decode_name(&loop_back, 0, &mut jumps).unwrap_err();
        assert!(
            err.contains("MAX_JUMPS") || err.contains("bound"),
            "expected a bounded failure, got: {err}"
        );
    }

    #[test]
    fn a_short_or_truncated_packet_is_an_error() {
        assert!(parse_reply(&[0, 1, 2]).is_err());
        // Claims 20 bytes of rdata, carries 4.
        let mut bad = A_REPLY.to_vec();
        // `bad.len() - 7` is computed once: indexing `bad` while assigning to `bad` is
        // an immutable-then-mutable borrow of the same local.
        let tail = bad.len();
        bad[tail - 7] = 0x00;
        bad[tail - 6] = 0x14;
        assert!(parse_reply(&bad).is_err());
    }

    #[test]
    fn unknown_types_are_skipped_without_desynchronising_the_walk() {
        // A reply with an OPT (type 41) record before the A record: the A still parses.
        let mut buf: Vec<u8> = vec![0x00, 0x01, 0x81, 0x80, 0x00, 0x01, 0x00, 0x02, 0, 0, 0, 0];
        buf.extend_from_slice(&[
            2, b'g', b'w', 3, b'i', b'n', b't', 9, b'l', b'e', b'i', b'g', b'h', b'h', b'a',
            b'c', b'k', 3, b'o', b'r', b'g', 0,
        ]);
        buf.extend_from_slice(&[0x00, 0x01, 0x00, 0x01]);
        buf.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x29, 0x00, 0x10, 0, 0, 0, 0, 0x00, 0x00]); // OPT, rdlen 0
        buf.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 60, 0, 4, 10, 3, 1, 23]);
        let r = parse_reply(&buf).unwrap();
        assert_eq!(r.answers.len(), 2);
        assert_eq!(r.answers[0].data, "<rdata 0 bytes>", "the OPT is visible, not decoded");
        assert_eq!(r.answers[1].data, "10.3.1.23");
    }

    #[test]
    fn asking_a_closed_port_fails_loudly_rather_than_hanging() {
        // Port 1 on loopback answers with ICMP port-unreachable immediately, so the
        // error is a send/read failure rather than a timeout — and either way the call
        // returns within its attempts, which is what a systemd unit needs.
        let e = ask("127.0.0.1", "x.invalid", TYPE_A, Duration::from_millis(200), 1)
            .expect_err("a refused socket is an error, not an empty answer");
        assert!(!e.is_empty(), "{e}");
    }

    #[test]
    fn ptr_and_ptr_names_decode() {
        // in-addr.arpa PTR: 1.0.3.10.in-addr.arpa -> services4.int.leighhack.org
        let mut buf: Vec<u8> = vec![0, 1, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
        for label in ["1", "0", "3", "10", "in-addr", "arpa"] {
            buf.push(label.len() as u8);
            buf.extend_from_slice(label.as_bytes());
        }
        buf.push(0);
        buf.extend_from_slice(&[0x00, 0x0c, 0x00, 0x01]);
        buf.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x0c, 0x00, 0x01, 0, 0, 0, 60, 0, 6]);
        buf.extend_from_slice(&[9, b's', b'e', b'r', b'v', b'i', b'c', b'e', b's', b'4']);
        buf.extend_from_slice(&[3, b'i', b'n', b't', 0x00]);
        let r = parse_reply(&buf).unwrap();
        assert_eq!(r.answers[0].rtype, TYPE_PTR);
        assert_eq!(r.answers[0].data, "services4.int");
    }

}
