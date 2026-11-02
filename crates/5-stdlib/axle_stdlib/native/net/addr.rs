//! IP and socket addresses, as the octets the wire carries.
//!
//! # Pipeline role
//!
//! The address vocabulary of the `net` group: [`super::sys`] converts
//! between these values and the operating system's `sockaddr`, and every
//! other module in the group speaks only in these. No platform, no syscall.
//!
//! `std::net::{IpAddr, SocketAddr}` hold the same octets, and naming them
//! costs the link edge this module exists to remove: the object carrying the
//! stdlib's `extern "C"` entry points names every `std` symbol it reaches,
//! and the linker follows one such edge into `std`'s codegen unit — with its
//! panic hook, backtrace reader and symbol demangler — in every compiled
//! program, including one whose `main` is `return 0`.
//!
//! **Parsing is not here, deliberately.** Reading an address out of text is
//! arithmetic over bytes and asks the system nothing, so it is written in
//! Axle, in `std/net/dns`, where it costs no native shim at all. What is
//! left here is the direction the seam genuinely needs: octets in, text out,
//! for the three surfaces that answer an address to a caller. Recognising an
//! address literal without touching the network is the resolver's
//! [`Lookup::NumericOnly`](super::sys::Lookup::NumericOnly) mode, not a
//! second parser.
//!
//! # Entry / exit invariants
//!
//! Entry: an address arrives as its octets, from the seam or from a caller.
//!
//! Exit: rendering is total and allocates once. It follows RFC 5952 —
//! lowercase hex, no leading zeros, and the longest run of at least two zero
//! groups replaced by `::` (the earliest such run when two tie) — so one
//! address has one spelling.

use core::fmt::{self, Write as _};

/// How many groups an IPv6 address holds.
const V6_GROUPS: usize = 8;

/// An IPv4 or IPv6 address, held as the octets the wire carries, most
/// significant first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum IpAddr {
    /// A four-octet IPv4 address.
    V4([u8; 4]),
    /// A sixteen-octet IPv6 address.
    V6([u8; 16]),
}

impl fmt::Display for IpAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IpAddr::V4(o) => write!(f, "{}.{}.{}.{}", o[0], o[1], o[2], o[3]),
            IpAddr::V6(o) => f.write_str(&render_v6(o)),
        }
    }
}

/// An address and a port — what a connect, a bind and an accept each name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct SocketAddr {
    /// The peer or local address.
    pub(crate) ip: IpAddr,
    /// The port, in host byte order.
    pub(crate) port: u16,
}

impl SocketAddr {
    /// The pair, as a connect target.
    pub(crate) fn new(ip: IpAddr, port: u16) -> SocketAddr {
        SocketAddr { ip, port }
    }
}

/// The largest TCP/UDP port.
pub(crate) const PORT_MAX: i32 = 65535;

/// A port the surface was handed that is not addressable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct PortOutOfRange {
    /// The value the caller wrote, so the message names it.
    pub(crate) port: i32,
}

impl fmt::Display for PortOutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "port {} is outside 0..={}", self.port, PORT_MAX)
    }
}

/// The `u16` a socket operation may act on.
///
/// A bare `as u16` wraps: `-1` reaches the OS as 65535 and `65536` as 0
/// ("pick an ephemeral one"). `0` is accepted — a listener reads it as
/// "let the OS choose".
pub(crate) fn checked_port(port: i32) -> Result<u16, PortOutOfRange> {
    if (0..=PORT_MAX).contains(&port) {
        Ok(port as u16)
    } else {
        Err(PortOutOfRange { port })
    }
}

/// The sixteen octets read as eight groups.
fn groups_of(octets: &[u8; 16]) -> [u16; V6_GROUPS] {
    let mut groups = [0u16; V6_GROUPS];
    let mut bytes = octets.iter();
    for slot in groups.iter_mut() {
        let hi = bytes.next().copied().unwrap_or(0);
        let lo = bytes.next().copied().unwrap_or(0);
        *slot = u16::from_be_bytes([hi, lo]);
    }
    groups
}

/// Where the longest run of zero groups starts, and how long it is. Ties go
/// to the earliest run, which is what RFC 5952 requires.
fn longest_zero_run(groups: &[u16; V6_GROUPS]) -> (usize, usize) {
    let (mut best_at, mut best_len) = (0usize, 0usize);
    let (mut run_at, mut run_len) = (0usize, 0usize);
    for (index, group) in groups.iter().enumerate() {
        if *group == 0 {
            if run_len == 0 {
                run_at = index;
            }
            run_len += 1;
            if run_len > best_len {
                best_at = run_at;
                best_len = run_len;
            }
        } else {
            run_len = 0;
        }
    }
    (best_at, best_len)
}

/// The canonical text of an IPv6 address.
fn render_v6(octets: &[u8; 16]) -> String {
    let groups = groups_of(octets);
    // An IPv4-mapped address is read as its embedded dotted-quad: that is the
    // form the peer it names is spelled in everywhere else.
    if groups[..5].iter().all(|g| *g == 0) && groups[5] == 0xffff {
        return format!(
            "::ffff:{}.{}.{}.{}",
            octets[12], octets[13], octets[14], octets[15]
        );
    }

    let (elide_at, elide_len) = longest_zero_run(&groups);
    let elide = elide_len >= 2;
    let mut out = String::new();
    let mut index = 0usize;
    while index < V6_GROUPS {
        if elide && index == elide_at {
            out.push_str("::");
            index += elide_len;
            continue;
        }
        if !out.is_empty() && !out.ends_with(':') {
            out.push(':');
        }
        // The index is bounded by the loop; answering the read rather than
        // asserting it is what keeps this render free of a panic path.
        let group = groups.get(index).copied().unwrap_or(0);
        let _ = write!(out, "{:x}", group);
        index += 1;
    }
    if out.is_empty() {
        out.push_str("::");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The address `text` renders to, for an IPv6 literal given as groups.
    fn v6(groups: [u16; V6_GROUPS]) -> String {
        let mut octets = [0u8; 16];
        for (pair, group) in octets.chunks_exact_mut(2).zip(groups) {
            pair.copy_from_slice(&group.to_be_bytes());
        }
        IpAddr::V6(octets).to_string()
    }

    #[test]
    fn test_render_ipv4_is_the_dotted_quad() {
        assert_eq!(IpAddr::V4([192, 168, 1, 1]).to_string(), "192.168.1.1");
        assert_eq!(IpAddr::V4([0, 0, 0, 0]).to_string(), "0.0.0.0");
    }

    #[test]
    fn test_render_ipv6_elides_the_longest_zero_run() {
        assert_eq!(v6([0, 0, 0, 0, 0, 0, 0, 0]), "::");
        assert_eq!(v6([0, 0, 0, 0, 0, 0, 0, 1]), "::1");
        assert_eq!(v6([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1]), "2001:db8::1");
        assert_eq!(v6([1, 2, 3, 4, 5, 6, 7, 8]), "1:2:3:4:5:6:7:8");
        assert_eq!(v6([1, 0, 0, 0, 0, 0, 0, 0]), "1::");
    }

    /// Two runs of zeros: only the longer one is elided, because two `::`
    /// in one address would not say how many groups each stands for.
    #[test]
    fn test_render_ipv6_elides_one_run_only() {
        assert_eq!(v6([0, 0, 1, 0, 0, 0, 0, 1]), "0:0:1::1");
    }

    #[test]
    fn test_render_ipv6_mapped_v4_reads_as_a_dotted_quad() {
        let mut octets = [0u8; 16];
        octets[10] = 0xff;
        octets[11] = 0xff;
        octets[12] = 127;
        octets[15] = 1;
        assert_eq!(IpAddr::V6(octets).to_string(), "::ffff:127.0.0.1");
    }

    #[test]
    fn test_socket_addr_holds_its_port() {
        let addr = SocketAddr::new(IpAddr::V4([127, 0, 0, 1]), 8080);
        assert_eq!(addr.port, 8080);
        assert_eq!(addr.ip.to_string(), "127.0.0.1");
    }

    /// The whole 16-bit space plus the "let the OS choose" request.
    #[test]
    fn test_checked_port_accepts_the_range_and_the_os_choice() {
        assert_eq!(checked_port(0), Ok(0));
        assert_eq!(checked_port(1), Ok(1));
        assert_eq!(checked_port(8080), Ok(8080));
        assert_eq!(checked_port(PORT_MAX), Ok(65535));
    }

    /// The two values a bare `as u16` would turn into a different endpoint.
    #[test]
    fn test_checked_port_refuses_a_negative_port_and_one_past_the_range() {
        assert_eq!(checked_port(-1), Err(PortOutOfRange { port: -1 }));
        assert_eq!(checked_port(65536), Err(PortOutOfRange { port: 65536 }));
        assert_eq!(
            checked_port(i32::MIN),
            Err(PortOutOfRange { port: i32::MIN })
        );
    }

    #[test]
    fn test_port_out_of_range_names_the_value_it_refused() {
        assert_eq!(
            PortOutOfRange { port: -1 }.to_string(),
            "port -1 is outside 0..=65535"
        );
    }
}
