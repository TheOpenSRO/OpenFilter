//! The PROXY protocol, version 2: how a proxy tells the server behind it
//! the address a connection really came from.
//!
//! The format is HAProxy's public specification ("The PROXY protocol",
//! section 2.2): a fixed 12-byte signature, a version and command byte, an
//! address family and transport byte, a 16-bit big-endian length, then the
//! source and destination addresses and ports, all in network byte order.
//! The header is sent once, before anything else, on the connection to the
//! server.
//!
//! OpenSRO's gateway reads this header from the addresses named in its
//! `-proxy-trusted` setting (OpenSRO round 901), and from those addresses it
//! requires it. So a listener's `proxy_header` and the server's
//! `-proxy-trusted` are switched on together: a server that does not expect
//! the header waits on its bytes as a frame that never completes, and a
//! server that expects it refuses a connection without one.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

/// The 12 bytes every version 2 header starts with.
pub const SIGNATURE: [u8; 12] = [
    0x0D, 0x0A, 0x0D, 0x0A, 0x00, 0x0D, 0x0A, 0x51, 0x55, 0x49, 0x54, 0x0A,
];

/// Version 2, command PROXY.
const VERSION_COMMAND: u8 = 0x21;
/// AF_INET, STREAM.
const TCP4: u8 = 0x11;
/// AF_INET6, STREAM.
const TCP6: u8 = 0x21;

fn to_v6(ip: IpAddr) -> Ipv6Addr {
    match ip {
        IpAddr::V4(v4) => v4.to_ipv6_mapped(),
        IpAddr::V6(v6) => v6,
    }
}

/// The header for a TCP connection that came from `source` and was accepted
/// at `destination`.
///
/// One header names one address family. When the two addresses are not of
/// the same family (an IPv4 client on an IPv6 listener), both are written as
/// IPv6, the IPv4 one in its mapped form.
pub fn v2_header(source: SocketAddr, destination: SocketAddr) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + 36);
    out.extend_from_slice(&SIGNATURE);
    out.push(VERSION_COMMAND);
    match (source.ip(), destination.ip()) {
        (IpAddr::V4(src), IpAddr::V4(dst)) => {
            out.push(TCP4);
            out.extend_from_slice(&12u16.to_be_bytes());
            out.extend_from_slice(&src.octets());
            out.extend_from_slice(&dst.octets());
        }
        (src, dst) => {
            out.push(TCP6);
            out.extend_from_slice(&36u16.to_be_bytes());
            out.extend_from_slice(&to_v6(src).octets());
            out.extend_from_slice(&to_v6(dst).octets());
        }
    }
    out.extend_from_slice(&source.port().to_be_bytes());
    out.extend_from_slice(&destination.port().to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ipv4_header() {
        let h = v2_header(
            "203.0.113.7:51000".parse().unwrap(),
            "198.51.100.1:15779".parse().unwrap(),
        );
        let mut want = SIGNATURE.to_vec();
        want.extend_from_slice(&[0x21, 0x11, 0x00, 0x0C]);
        want.extend_from_slice(&[203, 0, 113, 7]);
        want.extend_from_slice(&[198, 51, 100, 1]);
        want.extend_from_slice(&[0xC7, 0x38]); // 51000
        want.extend_from_slice(&[0x3D, 0xA3]); // 15779
        assert_eq!(h, want);
        assert_eq!(h.len(), 16 + 12);
    }

    #[test]
    fn an_ipv6_header() {
        let h = v2_header(
            "[2001:db8::7]:51000".parse().unwrap(),
            "[2001:db8::1]:15779".parse().unwrap(),
        );
        assert_eq!(&h[..12], &SIGNATURE);
        assert_eq!(&h[12..16], &[0x21, 0x21, 0x00, 0x24]);
        assert_eq!(h.len(), 16 + 36);
        let src: Ipv6Addr = "2001:db8::7".parse().unwrap();
        let dst: Ipv6Addr = "2001:db8::1".parse().unwrap();
        assert_eq!(&h[16..32], &src.octets());
        assert_eq!(&h[32..48], &dst.octets());
        assert_eq!(&h[48..50], &51000u16.to_be_bytes());
        assert_eq!(&h[50..52], &15779u16.to_be_bytes());
    }

    #[test]
    fn mixed_families_are_written_as_ipv6() {
        let h = v2_header(
            "203.0.113.7:51000".parse().unwrap(),
            "[2001:db8::1]:15779".parse().unwrap(),
        );
        assert_eq!(&h[12..16], &[0x21, 0x21, 0x00, 0x24]);
        let mapped: Ipv6Addr = "::ffff:203.0.113.7".parse().unwrap();
        assert_eq!(&h[16..32], &mapped.octets());
        assert_eq!(h.len(), 52);
    }
}
