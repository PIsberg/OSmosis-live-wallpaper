//! Reverse DNS through the C library's `getnameinfo`, which follows the system's own resolver
//! configuration (`/etc/nsswitch.conf`, systemd-resolved).

use std::ffi::CStr;
use std::net::IpAddr;

/// One PTR lookup. Blocks for up to the resolver's timeout; `None` when the address has no name.
pub fn reverse(ip: &IpAddr) -> Option<String> {
    // SAFETY: the sockaddr is zeroed and filled for its family, its length is passed with it, and
    // getnameinfo writes at most host.len() bytes, NUL-terminated, into host.
    unsafe {
        let mut ss: libc::sockaddr_storage = std::mem::zeroed();
        let len = match ip {
            IpAddr::V4(v) => {
                let sa = &mut ss as *mut _ as *mut libc::sockaddr_in;
                (*sa).sin_family = libc::AF_INET as libc::sa_family_t;
                (*sa).sin_addr.s_addr = u32::from_ne_bytes(v.octets());
                std::mem::size_of::<libc::sockaddr_in>()
            }
            IpAddr::V6(v) => {
                let sa = &mut ss as *mut _ as *mut libc::sockaddr_in6;
                (*sa).sin6_family = libc::AF_INET6 as libc::sa_family_t;
                (*sa).sin6_addr.s6_addr = v.octets();
                std::mem::size_of::<libc::sockaddr_in6>()
            }
        };
        let mut host = [0 as libc::c_char; 1025];
        let rc = libc::getnameinfo(
            &ss as *const _ as *const libc::sockaddr,
            len as libc::socklen_t,
            host.as_mut_ptr(),
            host.len() as libc::socklen_t,
            std::ptr::null_mut(),
            0,
            libc::NI_NAMEREQD,
        );
        if rc != 0 {
            return None;
        }
        CStr::from_ptr(host.as_ptr())
            .to_str()
            .ok()
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_dns_of_a_well_known_resolver() {
        let name = reverse(&"8.8.8.8".parse().unwrap())
            .expect("PTR for 8.8.8.8; this live test needs a network connection");
        assert_eq!(name, "dns.google");
    }

    #[test]
    fn an_address_without_a_name_is_none() {
        // 192.0.2.0/24 is TEST-NET-1 (RFC 5737): reserved for documentation, never named.
        assert_eq!(reverse(&"192.0.2.1".parse().unwrap()), None);
    }
}
