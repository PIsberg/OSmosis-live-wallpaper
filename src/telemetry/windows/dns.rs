//! Hostnames for remote IPs.
//!
//! 1. The Windows DNS client cache holds the names applications actually looked up
//!    (`api.github.com`). Reading it costs no network traffic: every query here uses
//!    `DNS_QUERY_NO_WIRE_QUERY`. Some machines keep it empty (observed on build 26300, where
//!    `Get-DnsClientCache` also returns nothing), so:
//! 2. Reverse DNS (PTR), as TCPView does: one query per public remote address, on a background
//!    thread, never repeated. PTR names are infrastructure names
//!    (`sea30s10-in-f14.1e100.net`), so only the organisation's domain is kept (`1e100.net`).
//!    Disabled with `--no-resolve`.
//!
//! The engine keeps every name it learns for as long as a connection uses the address.

use crate::win32::*;
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::mpsc;

/// (ip, hostname) for every A / AAAA answer currently in the cache.
pub fn cached_names() -> Vec<(IpAddr, String)> {
    let mut out = Vec::new();
    let mut names: Vec<(String, u16)> = Vec::new();
    unsafe {
        let mut head: *mut DNS_CACHE_ENTRY = std::ptr::null_mut();
        if DnsGetCacheDataTable(&mut head) == 0 {
            return out;
        }
        let mut e = head;
        while !e.is_null() {
            let next = (*e).pNext;
            if let Some(n) = from_wide_ptr((*e).pszName)
                && ((*e).wType == DNS_TYPE_A || (*e).wType == DNS_TYPE_AAAA)
            {
                names.push((n, (*e).wType));
            }
            // dnsapi allocates the entries and their names; DnsFree is its matching release.
            DnsFree((*e).pszName as *mut _, DNS_FREE_FLAT);
            DnsFree(e as *mut _, DNS_FREE_FLAT);
            e = next;
        }
    }
    names.sort();
    names.dedup();
    for (name, wtype) in names {
        let wname = wide(&name);
        unsafe {
            let mut rec: *mut DNS_RECORD_HEAD = std::ptr::null_mut();
            let rc = DnsQuery_W(
                wname.as_ptr(),
                wtype,
                DNS_QUERY_NO_WIRE_QUERY,
                std::ptr::null_mut(),
                &mut rec,
                std::ptr::null_mut(),
            );
            if rc != 0 || rec.is_null() {
                continue;
            }
            let mut r = rec;
            while !r.is_null() {
                let d = &(*r).Data;
                match (*r).wType {
                    DNS_TYPE_A => out.push((
                        IpAddr::V4(Ipv4Addr::new(d[0], d[1], d[2], d[3])),
                        name.clone(),
                    )),
                    DNS_TYPE_AAAA => out.push((IpAddr::V6(Ipv6Addr::from(*d)), name.clone())),
                    _ => {}
                }
                r = (*r).pNext;
            }
            DnsFree(rec as *mut _, DNS_FREE_RECORD_LIST);
        }
    }
    out
}

const DNS_TYPE_PTR: u16 = 12;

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
fn is_public(ip: &IpAddr) -> bool {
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

fn ptr_name(ip: &IpAddr) -> String {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            format!("{}.{}.{}.{}.in-addr.arpa", o[3], o[2], o[1], o[0])
        }
        IpAddr::V6(v) => {
            let mut s = String::new();
            for b in v.octets().iter().rev() {
                s.push_str(&format!("{:x}.{:x}.", b & 0xf, b >> 4));
            }
            s + "ip6.arpa"
        }
    }
}

/// One PTR query through the system resolver. Blocks for up to the resolver's timeout.
pub fn reverse(ip: &IpAddr) -> Option<String> {
    let w = wide(&ptr_name(ip));
    unsafe {
        let mut rec: *mut DNS_RECORD_HEAD = std::ptr::null_mut();
        if DnsQuery_W(
            w.as_ptr(),
            DNS_TYPE_PTR,
            0,
            std::ptr::null_mut(),
            &mut rec,
            std::ptr::null_mut(),
        ) != 0
            || rec.is_null()
        {
            return None;
        }
        let mut out = None;
        let mut r = rec;
        while !r.is_null() && out.is_none() {
            if (*r).wType == DNS_TYPE_PTR {
                // DNS_PTR_DATAW: the data union holds one PWSTR
                let p = std::ptr::read_unaligned((*r).Data.as_ptr() as *const *const u16);
                out = from_wide_ptr(p);
            }
            r = (*r).pNext;
        }
        DnsFree(rec as *mut _, DNS_FREE_RECORD_LIST);
        out
    }
}

/// Background PTR lookups: `ask` never blocks, `take` drains the answers.
pub struct Resolver {
    asked: HashSet<IpAddr>,
    tx: mpsc::Sender<IpAddr>,
    rx: mpsc::Receiver<(IpAddr, String)>,
}

impl Resolver {
    pub fn new() -> Self {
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
    use std::net::ToSocketAddrs;

    #[test]
    fn record_head_layout_matches_dns_recordw() {
        assert_eq!(std::mem::offset_of!(DNS_RECORD_HEAD, Data), 32);
        assert_eq!(std::mem::offset_of!(DNS_CACHE_ENTRY, wType), 16);
    }

    /// Resolves a name (one real lookup), then asks Windows' documented cache-only query for
    /// it. Whatever that query finds, the cache table walk must find too. On a machine whose
    /// cache stays empty the comparison is vacuous, and the test says so on stderr.
    #[test]
    fn the_cache_walk_agrees_with_windows_cache_only_query() {
        let host = "www.microsoft.com";
        (host, 443)
            .to_socket_addrs()
            .expect("this live test needs a network connection");
        let w = wide(host);
        let cached_by_windows = unsafe {
            let mut rec: *mut DNS_RECORD_HEAD = std::ptr::null_mut();
            let rc = DnsQuery_W(
                w.as_ptr(),
                DNS_TYPE_A,
                DNS_QUERY_NO_WIRE_QUERY,
                std::ptr::null_mut(),
                &mut rec,
                std::ptr::null_mut(),
            );
            if !rec.is_null() {
                DnsFree(rec as *mut _, DNS_FREE_RECORD_LIST);
            }
            rc == 0
        };
        let ours = cached_names()
            .iter()
            .any(|(_, n)| n.eq_ignore_ascii_case(host));
        if !cached_by_windows {
            eprintln!("NOT EXERCISED: the DNS client cache on this machine did not keep {host}");
        }
        assert_eq!(
            ours, cached_by_windows,
            "cache walk and DnsQuery_W(NO_WIRE_QUERY) disagree"
        );
    }

    #[test]
    fn reverse_dns_of_a_well_known_resolver() {
        let name = reverse(&"8.8.8.8".parse().unwrap())
            .expect("PTR for 8.8.8.8; this live test needs a network connection");
        assert_eq!(name, "dns.google");
        assert_eq!(org_domain(&name), "dns.google");
    }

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
        assert_eq!(
            ptr_name(&"1.2.3.4".parse().unwrap()),
            "4.3.2.1.in-addr.arpa"
        );
        assert!(ptr_name(&"2001:db8::1".parse().unwrap()).starts_with("1.0.0.0."));
        assert!(ptr_name(&"2001:db8::1".parse().unwrap()).ends_with("8.b.d.0.1.0.0.2.ip6.arpa"));
    }

    /// The cache entries are freed with DnsFree; a wrong free would corrupt the heap or leak.
    #[test]
    fn repeated_reads_are_stable() {
        let first = cached_names().len();
        for _ in 0..200 {
            cached_names();
        }
        let last = cached_names().len();
        assert!(
            last + 50 >= first,
            "cache shrank from {first} to {last} pairs"
        );
    }
}
