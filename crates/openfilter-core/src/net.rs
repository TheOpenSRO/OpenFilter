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

/// A large set of ranges, looked up by binary search: a block list of tens
/// of thousands of ranges costs a connection no more than a short one.
///
/// Ranges that overlap or touch are merged when the set is built.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CidrSet {
    /// First and last address of each IPv4 range, sorted, not overlapping.
    v4: Vec<(u32, u32)>,
    /// The same for IPv6.
    v6: Vec<(u128, u128)>,
    /// How many ranges the set was built from.
    entries: usize,
}

fn merged<T: Copy + Ord>(mut ranges: Vec<(T, T)>, next: impl Fn(T) -> Option<T>) -> Vec<(T, T)> {
    ranges.sort_unstable();
    let mut out: Vec<(T, T)> = Vec::with_capacity(ranges.len());
    for (first, last) in ranges {
        match out.last_mut() {
            // Overlapping the one before, or starting right after its end.
            Some(prev) if next(prev.1).is_none_or(|after| first <= after) => {
                prev.1 = prev.1.max(last);
            }
            _ => out.push((first, last)),
        }
    }
    out
}

fn within<T: Copy + Ord>(ranges: &[(T, T)], x: T) -> bool {
    // The last range that starts at or before x is the only one that can
    // hold it.
    let after = ranges.partition_point(|&(first, _)| first <= x);
    after > 0 && x <= ranges[after - 1].1
}

impl CidrSet {
    /// The set of every address in `ranges`.
    pub fn new(ranges: &[Cidr]) -> Self {
        let mut v4 = Vec::new();
        let mut v6 = Vec::new();
        for r in ranges {
            match r.addr {
                IpAddr::V4(a) => {
                    let first = u32::from(a);
                    v4.push((first, first | !mask4(r.prefix)));
                }
                IpAddr::V6(a) => {
                    let first = u128::from(a);
                    v6.push((first, first | !mask6(r.prefix)));
                }
            }
        }
        CidrSet {
            v4: merged(v4, |x: u32| x.checked_add(1)),
            v6: merged(v6, |x: u128| x.checked_add(1)),
            entries: ranges.len(),
        }
    }

    /// Whether `ip` is in the set.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match canonical(ip) {
            IpAddr::V4(a) => within(&self.v4, u32::from(a)),
            IpAddr::V6(a) => within(&self.v6, u128::from(a)),
        }
    }

    /// How many ranges the set was built from.
    pub fn len(&self) -> usize {
        self.entries
    }

    /// Whether the set holds no address.
    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }
}

/// Reads a list of ranges from text: one address or range a line; blank
/// lines and what follows a `#` are skipped. The error names the line.
pub fn parse_cidr_list(text: &str) -> Result<Vec<Cidr>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let entry = line.split('#').next().unwrap_or("").trim();
        if entry.is_empty() {
            continue;
        }
        let cidr: Cidr = entry
            .parse()
            .map_err(|why| format!("line {}: {why}", i + 1))?;
        out.push(cidr);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_holds_what_its_ranges_hold() {
        let ranges: Vec<Cidr> = [
            "203.0.113.0/24",
            "203.0.114.0/24",
            "203.0.113.128/25",
            "198.51.100.7",
            "10.0.0.0/8",
            "2001:db8::/32",
            "::1",
            "255.255.255.255",
            "0.0.0.0/32",
        ]
        .iter()
        .map(|s| s.parse().unwrap())
        .collect();
        let set = CidrSet::new(&ranges);
        assert_eq!(set.len(), 9);
        // Touching and overlapping ranges became one.
        assert_eq!(set.v4.len(), 5);
        let inside = [
            "203.0.113.0",
            "203.0.113.200",
            "203.0.114.255",
            "198.51.100.7",
            "10.255.255.255",
            "2001:db8:ffff::1",
            "::1",
            "::ffff:10.1.2.3",
            "255.255.255.255",
            "0.0.0.0",
        ];
        let outside = [
            "203.0.112.255",
            "203.0.115.0",
            "198.51.100.6",
            "198.51.100.8",
            "11.0.0.0",
            "9.255.255.255",
            "2001:db9::",
            "::2",
            "0.0.0.1",
            "255.255.255.254",
        ];
        for ip in inside {
            assert!(set.contains(ip.parse().unwrap()), "{ip}");
        }
        for ip in outside {
            assert!(!set.contains(ip.parse().unwrap()), "{ip}");
        }
        // The set agrees with asking every range in turn.
        for a in 0..=255u8 {
            for ip in [
                IpAddr::V4(Ipv4Addr::new(203, 0, a, 77)),
                IpAddr::V4(Ipv4Addr::new(a, 0, 0, 1)),
                IpAddr::V4(Ipv4Addr::new(198, 51, 100, a)),
            ] {
                assert_eq!(set.contains(ip), any_contains(&ranges, ip), "{ip}");
            }
        }
    }

    #[test]
    fn an_empty_set_holds_nothing_and_everything_holds_everything() {
        let none = CidrSet::default();
        assert!(none.is_empty());
        assert!(!none.contains("203.0.113.1".parse().unwrap()));
        assert!(!none.contains("::1".parse().unwrap()));
        let all = CidrSet::new(&["0.0.0.0/0".parse().unwrap(), "::/0".parse().unwrap()]);
        assert!(all.contains("203.0.113.1".parse().unwrap()));
        assert!(all.contains("255.255.255.255".parse().unwrap()));
        assert!(all.contains("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap()));
    }

    #[test]
    fn reads_a_list_of_ranges() {
        let text =
            "# a block list\n203.0.113.0/24   # a comment\n\n  198.51.100.7\n2001:db8::/32\n";
        let list = parse_cidr_list(text).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].to_string(), "203.0.113.0/24");
        assert_eq!(list[1].to_string(), "198.51.100.7");
        assert_eq!(parse_cidr_list("").unwrap(), Vec::new());
        let why = parse_cidr_list("203.0.113.0/24\nnot an address\n").unwrap_err();
        assert!(why.contains("line 2"), "{why}");
    }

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
