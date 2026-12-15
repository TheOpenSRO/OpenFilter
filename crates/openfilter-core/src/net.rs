//! Addresses and address ranges.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The address a rule is applied to: an IPv4 address that arrived as an
/// IPv4-mapped IPv6 one (`::ffff:1.2.3.4`, what a dual-stack listener
/// reports) is the IPv4 address. Without this a ban on `1.2.3.4` would not
/// hold on such a listener.
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

/// An address range in CIDR form, or one address.
///
/// Written `203.0.113.0/24`, `2001:db8::/32`, or a bare address (one host).
/// The address is kept masked, so `10.1.2.3/8` is `10.0.0.0/8`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cidr {
    addr: IpAddr,
    prefix: u8,
}

impl Cidr {
    /// The range holding exactly `ip`.
    pub fn host(ip: IpAddr) -> Self {
        let addr = canonical(ip);
        let prefix = match addr {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        Cidr { addr, prefix }
    }

    /// A range from an address and a prefix length. The address is masked.
    pub fn new(ip: IpAddr, prefix: u8) -> Result<Self, String> {
        match ip {
            IpAddr::V4(v4) => {
                if prefix > 32 {
                    return Err(format!("an IPv4 prefix is 0-32, not {prefix}"));
                }
                let masked = u32::from(v4) & mask4(prefix);
                Ok(Cidr {
                    addr: IpAddr::V4(Ipv4Addr::from(masked)),
                    prefix,
                })
            }
            IpAddr::V6(v6) => {
                if prefix > 128 {
                    return Err(format!("an IPv6 prefix is 0-128, not {prefix}"));
                }
                if let Some(v4) = v6.to_ipv4_mapped() {
                    // Rules are applied to canonical addresses, so a mapped
                    // range is the IPv4 range it stands for.
                    if prefix < 96 {
                        return Err(
                            "an IPv4-mapped range must have a prefix of 96 or more; write it as IPv4"
                                .to_string(),
                        );
                    }
                    return Cidr::new(IpAddr::V4(v4), prefix - 96);
                }
                let masked = u128::from(v6) & mask6(prefix);
                Ok(Cidr {
                    addr: IpAddr::V6(Ipv6Addr::from(masked)),
                    prefix,
                })
            }
        }
    }

    /// Whether `ip` is in the range.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, canonical(ip)) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                u32::from(ip) & mask4(self.prefix) == u32::from(net)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                u128::from(ip) & mask6(self.prefix) == u128::from(net)
            }
            _ => false,
        }
    }

    /// Whether the range is exactly one address.
    pub fn is_host(&self) -> bool {
        match self.addr {
            IpAddr::V4(_) => self.prefix == 32,
            IpAddr::V6(_) => self.prefix == 128,
        }
    }

    /// The range's first address.
    pub fn addr(&self) -> IpAddr {
        self.addr
    }

    /// The prefix length.
    pub fn prefix(&self) -> u8 {
        self.prefix
    }
}

fn mask4(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix))
    }
}

fn mask6(prefix: u8) -> u128 {
    if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - u32::from(prefix))
    }
}

impl FromStr for Cidr {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let (addr, prefix) = match s.split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix)),
            None => (s, None),
        };
        let ip: IpAddr = addr
            .parse()
            .map_err(|_| format!("{s:?} is not an address or an address range"))?;
        match prefix {
            None => Ok(Cidr::host(ip)),
            Some(prefix) => {
                let prefix: u8 = prefix
                    .parse()
                    .map_err(|_| format!("{s:?}: the prefix length is not a number"))?;
                Cidr::new(ip, prefix).map_err(|why| format!("{s:?}: {why}"))
            }
        }
    }
}

impl TryFrom<String> for Cidr {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<Cidr> for String {
    fn from(c: Cidr) -> String {
        c.to_string()
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_host() {
            write!(f, "{}", self.addr)
        } else {
            write!(f, "{}/{}", self.addr, self.prefix)
        }
    }
}

impl fmt::Debug for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cidr({self})")
    }
}

/// Whether any range of `set` holds `ip`.
pub fn any_contains(set: &[Cidr], ip: IpAddr) -> bool {
    set.iter().any(|c| c.contains(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn cidr(s: &str) -> Cidr {
        s.parse().unwrap()
    }

    #[test]
    fn a_bare_address_is_one_host() {
        let c = cidr("203.0.113.7");
        assert!(c.is_host());
        assert!(c.contains(ip("203.0.113.7")));
        assert!(!c.contains(ip("203.0.113.8")));
        assert_eq!(c.to_string(), "203.0.113.7");
    }

    #[test]
    fn a_range_holds_its_addresses_and_no_others() {
        let c = cidr("203.0.113.0/24");
        assert!(c.contains(ip("203.0.113.0")));
        assert!(c.contains(ip("203.0.113.255")));
        assert!(!c.contains(ip("203.0.114.0")));
        assert!(!c.contains(ip("203.0.112.255")));
        assert!(!c.is_host());
    }

    #[test]
    fn the_address_is_masked() {
        assert_eq!(cidr("10.1.2.3/8"), cidr("10.0.0.0/8"));
        assert_eq!(cidr("10.1.2.3/8").to_string(), "10.0.0.0/8");
        assert_eq!(cidr("2001:db8:1::5/32").to_string(), "2001:db8::/32");
    }

    #[test]
    fn prefix_zero_holds_every_address_of_its_family_only() {
        let all4 = cidr("0.0.0.0/0");
        assert!(all4.contains(ip("255.255.255.255")));
        assert!(all4.contains(ip("1.2.3.4")));
        assert!(!all4.contains(ip("2001:db8::1")));
        let all6 = cidr("::/0");
        assert!(all6.contains(ip("2001:db8::1")));
        assert!(!all6.contains(ip("1.2.3.4")));
    }

    #[test]
    fn an_ipv4_mapped_address_is_the_ipv4_address() {
        let c = cidr("203.0.113.0/24");
        assert!(c.contains(ip("::ffff:203.0.113.9")));
        assert_eq!(canonical(ip("::ffff:203.0.113.9")), ip("203.0.113.9"));
        // And a ban typed in mapped form is the IPv4 ban.
        assert_eq!(cidr("::ffff:203.0.113.9"), cidr("203.0.113.9"));
        assert_eq!(cidr("::ffff:203.0.113.0/120"), cidr("203.0.113.0/24"));
        assert!("::ffff:0.0.0.0/64".parse::<Cidr>().is_err());
    }

    #[test]
    fn ipv6_ranges() {
        let c = cidr("2001:db8::/32");
        assert!(c.contains(ip("2001:db8:ffff::1")));
        assert!(!c.contains(ip("2001:db9::1")));
        assert!(cidr("::1").contains(ip("::1")));
        assert!(cidr("::1").is_host());
    }

    #[test]
    fn refuses_what_is_not_a_range() {
        for bad in [
            "",
            "example.com",
            "1.2.3",
            "1.2.3.4/33",
            "1.2.3.4/-1",
            "1.2.3.4/x",
            "::1/129",
            "1.2.3.4/",
        ] {
            assert!(bad.parse::<Cidr>().is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn serializes_as_its_text() {
        let c = cidr("203.0.113.0/24");
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(json, "\"203.0.113.0/24\"");
        assert_eq!(serde_json::from_str::<Cidr>(&json).unwrap(), c);
        assert!(serde_json::from_str::<Cidr>("\"nope\"").is_err());
    }
}
