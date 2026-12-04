use std::net::IpAddr;
use std::sync::LazyLock;

const PRIVATE: &[&str] = &[
    "127.0.0.0/8",
    "::1/128",
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "100.64.0.0/10",
    "169.254.0.0/16",
    "fe80::/10",
    "fc00::/7",
];

static CLOUDFLARE: LazyLock<Trust> = LazyLock::new(|| {
    let mut t = Trust::none();
    for r in crate::cloudflare::RANGES {
        t.add(r).expect("compiled-in Cloudflare range must parse");
    }
    t
});

/// Trusted proxy networks, stored as (network, mask) pairs per family.
pub struct Trust {
    v4: Vec<(u32, u32)>,
    v6: Vec<(u128, u128)>,
}

impl Trust {
    /// Parses `TRUSTED_PROXIES`; `None` (unset) means `private,cloudflare`.
    pub fn parse(spec: Option<&str>) -> Result<Trust, String> {
        let mut t = Trust::none();
        for item in spec.unwrap_or("private,cloudflare").split(',') {
            let item = item.trim();
            match item {
                "" => {}
                "private" => PRIVATE.iter().try_for_each(|r| t.add(r))?,
                "cloudflare" => crate::cloudflare::RANGES
                    .iter()
                    .try_for_each(|r| t.add(r))?,
                _ => t.add(item)?,
            }
        }
        Ok(t)
    }

    pub fn none() -> Trust {
        Trust {
            v4: Vec::new(),
            v6: Vec::new(),
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match ip.to_canonical() {
            IpAddr::V4(a) => {
                let a = u32::from(a);
                self.v4.iter().any(|&(net, mask)| a & mask == net)
            }
            IpAddr::V6(a) => {
                let a = u128::from(a);
                self.v6.iter().any(|&(net, mask)| a & mask == net)
            }
        }
    }

    /// True if `ip` is in Cloudflare's compiled-in ranges, regardless of the configured list.
    pub fn is_cloudflare(&self, ip: IpAddr) -> bool {
        CLOUDFLARE.contains(ip)
    }

    pub fn summary(&self) -> String {
        format!("{} v4 + {} v6 networks", self.v4.len(), self.v6.len())
    }

    /// Adds one `addr` or `addr/len` entry; host bits are masked off.
    fn add(&mut self, item: &str) -> Result<(), String> {
        let bad = || format!("invalid TRUSTED_PROXIES entry: {item:?}");
        let (addr, len) = match item.split_once('/') {
            Some((a, l)) if !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) => {
                (a, Some(l.parse::<u32>().map_err(|_| bad())?))
            }
            Some(_) => return Err(bad()),
            None => (item, None),
        };
        match addr.parse::<IpAddr>().map_err(|_| bad())? {
            IpAddr::V4(a) => {
                let len = len.unwrap_or(32);
                if len > 32 {
                    return Err(bad());
                }
                let mask = u32::MAX.checked_shl(32 - len).unwrap_or(0);
                self.v4.push((u32::from(a) & mask, mask));
            }
            // Lookups canonicalise mapped addresses to v4, so a mapped entry could never match.
            IpAddr::V6(a) if a.to_ipv4_mapped().is_some() => {
                return Err(format!("{} (use the IPv4 form)", bad()));
            }
            IpAddr::V6(a) => {
                let len = len.unwrap_or(128);
                if len > 128 {
                    return Err(bad());
                }
                let mask = u128::MAX.checked_shl(128 - len).unwrap_or(0);
                self.v6.push((u128::from(a) & mask, mask));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(spec: &str) -> Trust {
        Trust::parse(Some(spec)).unwrap()
    }
    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn zero_prefix_matches_whole_family_only() {
        let v4 = t("0.0.0.0/0");
        assert!(v4.contains(ip("1.2.3.4")));
        assert!(v4.contains(ip("255.255.255.255")));
        assert!(!v4.contains(ip("::1")));
        let v6 = t("::/0");
        assert!(v6.contains(ip("2001:db8::1")));
        assert!(!v6.contains(ip("1.2.3.4")));
    }

    #[test]
    fn host_prefixes_and_bare_addresses() {
        let tr = t("1.2.3.4/32, 5.6.7.8, 2001:db8::1/128, 2001:db8::2");
        for a in ["1.2.3.4", "5.6.7.8", "2001:db8::1", "2001:db8::2"] {
            assert!(tr.contains(ip(a)), "{a}");
        }
        for a in ["1.2.3.5", "5.6.7.9", "2001:db8::3", "2001:db8::"] {
            assert!(!tr.contains(ip(a)), "{a}");
        }
    }

    #[test]
    fn boundaries_of_12_and_10() {
        let tr = t("172.16.0.0/12,100.64.0.0/10");
        assert!(!tr.contains(ip("172.15.255.255")));
        assert!(tr.contains(ip("172.16.0.0")));
        assert!(tr.contains(ip("172.31.255.255")));
        assert!(!tr.contains(ip("172.32.0.0")));
        assert!(!tr.contains(ip("100.63.255.255")));
        assert!(tr.contains(ip("100.64.0.0")));
        assert!(tr.contains(ip("100.127.255.255")));
        assert!(!tr.contains(ip("100.128.0.0")));
    }

    #[test]
    fn host_bits_are_masked() {
        let tr = t("10.0.0.1/8");
        assert!(tr.contains(ip("10.255.0.1")));
        assert!(!tr.contains(ip("11.0.0.0")));
    }

    #[test]
    fn private_keyword() {
        let tr = t("private");
        for a in [
            "127.0.0.1",
            "::1",
            "10.1.2.3",
            "172.20.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "169.254.1.1",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(tr.contains(ip(a)), "{a}");
        }
        for a in ["8.8.8.8", "2001:db8::1", "::2"] {
            assert!(!tr.contains(ip(a)), "{a}");
        }
    }

    #[test]
    fn cloudflare_keyword_and_ranges_all_parse() {
        for r in crate::cloudflare::RANGES {
            assert!(Trust::parse(Some(r)).is_ok(), "{r}");
        }
        let tr = t("cloudflare");
        assert!(tr.contains(ip("104.16.0.1")));
        assert!(tr.contains(ip("2606:4700::1")));
        assert!(!tr.contains(ip("10.0.0.1")));
    }

    #[test]
    fn mixed_list() {
        let tr = t(" private , 8.8.8.0/24,,2001:db8::/32 ");
        assert!(tr.contains(ip("10.0.0.1")));
        assert!(tr.contains(ip("8.8.8.8")));
        assert!(tr.contains(ip("2001:db8:ffff::1")));
        assert!(!tr.contains(ip("8.8.4.4")));
        assert!(!tr.contains(ip("104.16.0.1")));
    }

    #[test]
    fn unset_is_private_and_cloudflare() {
        let tr = Trust::parse(None).unwrap();
        assert!(tr.contains(ip("192.168.0.1")));
        assert!(tr.contains(ip("104.16.0.1")));
        assert!(tr.contains(ip("2606:4700::1")));
        assert!(!tr.contains(ip("8.8.8.8")));
    }

    #[test]
    fn empty_or_whitespace_trusts_nothing() {
        for s in ["", " ", " , ,"] {
            let tr = t(s);
            assert!(!tr.contains(ip("127.0.0.1")), "{s:?}");
            assert!(!tr.contains(ip("::1")), "{s:?}");
        }
        assert!(!Trust::none().contains(ip("127.0.0.1")));
        assert_eq!(Trust::none().summary(), "0 v4 + 0 v6 networks");
    }

    #[test]
    fn invalid_items_rejected_and_named() {
        for bad in [
            "10.0.0.0/33",
            "::/129",
            "foo",
            "1.2.3.4/x",
            "Private",
            "1.2.3.4/",
            "/8",
            "1.2.3.4/+8",
        ] {
            let err = Trust::parse(Some(&format!("10.0.0.0/8,{bad}")))
                .err()
                .unwrap_or_else(|| panic!("{bad} accepted"));
            assert!(err.contains(bad), "{err}");
        }
    }

    #[test]
    fn mapped_v6_is_canonicalised() {
        let tr = t("10.0.0.0/8");
        assert!(tr.contains(ip("::ffff:10.1.2.3")));
        assert!(!tr.contains(ip("::ffff:11.1.2.3")));
    }

    #[test]
    fn no_cross_family_match() {
        // ::a01:203 has the same low 32 bits as 10.1.2.3 but is not v4-mapped.
        assert!(!t("10.0.0.0/8").contains(ip("::a01:203")));
        assert!(!t("::/96").contains(ip("10.1.2.3")));
        assert!(!t("::/0").contains(ip("10.1.2.3")));
    }

    #[test]
    fn mapped_entries_rejected() {
        for bad in ["::ffff:10.0.0.1", "::ffff:10.0.0.0/104", "::ffff:0:0/96"] {
            assert_eq!(
                Trust::parse(Some(bad)).err().as_deref(),
                Some(
                    format!("invalid TRUSTED_PROXIES entry: {bad:?} (use the IPv4 form)").as_str()
                ),
            );
        }
        // Covers the mapped range but is not itself a mapped address.
        assert!(Trust::parse(Some("::/0")).is_ok());
    }

    #[test]
    fn is_cloudflare_independent_of_config() {
        let tr = Trust::none();
        assert!(tr.is_cloudflare(ip("104.16.0.1")));
        assert!(tr.is_cloudflare(ip("2606:4700::1")));
        assert!(!tr.is_cloudflare(ip("8.8.8.8")));
    }

    #[test]
    fn summary_counts() {
        assert_eq!(t("private").summary(), "6 v4 + 3 v6 networks");
    }
}
