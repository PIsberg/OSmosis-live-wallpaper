//! Reverse DNS shared by the native providers: which addresses are worth a PTR query, how a PTR
//! name is shortened to its organisation, and a background thread so the sampler never waits on
//! the network. Each OS supplies only the blocking `reverse` lookup.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::mpsc;

/// The registrable part of a hostname: the last two labels, or three under a short
/// second-level label such as `co.uk` or `com.au`.
pub fn org_domain(host: &str) -> String {
    let labels: Vec<&str> = host
        .trim_end_matches('.')
        .split('.')
        .filter(|l| !l.is_empty())
        .collect();
    let n = labels.len();
    if n <= 2 {
        return labels.join(".").to_lowercase();
    }
    let sld = labels[n - 2];
    let keep = if labels[n - 1].len() == 2
        && matches!(
            sld,
            "co" | "com" | "net" | "org" | "ac" | "gov" | "edu" | "ne" | "or"
        ) {
        3
    } else {
        2
    };
    labels[n - keep..].join(".").to_lowercase()
}

/// Addresses that have no public PTR record worth asking for.
pub fn is_public(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_multicast()
                || (o[0] == 100 && (o[1] & 0xC0) == 64))
        }
        IpAddr::V6(v) => {
            let s = v.segments()[0];
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s & 0xfe00) == 0xfc00
                || (s & 0xffc0) == 0xfe80)
        }
    }
}

/// Background PTR lookups: `ask` never blocks, `take` drains the answers.
pub struct Resolver {
    asked: HashSet<IpAddr>,
    tx: mpsc::Sender<IpAddr>,
    rx: mpsc::Receiver<(IpAddr, String)>,
}

impl Resolver {
    /// `reverse` is the OS lookup: one blocking PTR query, `None` when there is no name.
    pub fn new(reverse: fn(&IpAddr) -> Option<String>) -> Self {
        let (tx, jobs) = mpsc::channel::<IpAddr>();
        let (done, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("osmosis-resolver".into())
            .spawn(move || {
                for ip in jobs {
                    if let Some(name) = reverse(&ip)
                        && done.send((ip, org_domain(&name))).is_err()
                    {
                        break;
                    }
                }
            })
            .expect("resolver thread");
        Resolver {
            asked: HashSet::new(),
            tx,
            rx,
        }
    }

    pub fn ask(&mut self, ip: IpAddr) {
        if is_public(&ip) && self.asked.len() < 16_384 && self.asked.insert(ip) {
            let _ = self.tx.send(ip);
        }
    }

    pub fn take(&mut self) -> Vec<(IpAddr, String)> {
        self.rx.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn org_domains() {
        for (host, org) in [
            ("sea30s10-in-f14.1e100.net", "1e100.net"),
            ("lb-140-82-112-5-iad.github.com.", "github.com"),
            (
                "a23-45-6-7.deploy.static.akamaitechnologies.com",
                "akamaitechnologies.com",
            ),
            ("www.bbc.co.uk", "bbc.co.uk"),
            ("cdn.example.com.au", "example.com.au"),
            ("dns.google", "dns.google"),
            ("Example.COM", "example.com"),
        ] {
            assert_eq!(org_domain(host), org, "{host}");
        }
    }

    #[test]
    fn private_and_local_addresses_are_never_looked_up() {
        for ip in [
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.9",
            "127.0.0.1",
            "169.254.1.1",
            "100.64.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(!is_public(&ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "140.82.112.5", "2606:4700::1111"] {
            assert!(is_public(&ip.parse().unwrap()), "{ip}");
        }
    }
}
