//! TCP connection table via `GetExtendedTcpTable(TCP_TABLE_OWNER_PID_ALL)`.
//! Rows are parsed from the raw byte buffer so there is no alignment guesswork.

use crate::model::ConnRaw;
use crate::win32::GetExtendedTcpTable;
use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const TCP_TABLE_OWNER_PID_ALL: u32 = 5;
const NO_ERROR: u32 = 0;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const MIB_TCP_STATE_ESTAB: u32 = 5;

fn table(af: u32) -> Vec<u8> {
    let mut size = 64 * 1024u32;
    for _ in 0..4 {
        let mut buf = vec![0u8; size as usize];
        let rc = unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr() as *mut c_void,
                &mut size,
                0,
                af,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        match rc {
            NO_ERROR => return buf,
            ERROR_INSUFFICIENT_BUFFER => size += 16 * 1024,
            _ => return Vec::new(),
        }
    }
    Vec::new()
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Ports are stored in network byte order in the low 16 bits of a DWORD.
fn port_at(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([b[o], b[o + 1]])
}

pub fn parse_v4(b: &[u8]) -> Vec<ConnRaw> {
    if b.len() < 4 {
        return Vec::new();
    }
    let n = u32_at(b, 0) as usize;
    let mut out = Vec::new();
    for i in 0..n {
        let o = 4 + i * 24; // MIB_TCPROW_OWNER_PID: state, laddr, lport, raddr, rport, pid
        if o + 24 > b.len() || u32_at(b, o) != MIB_TCP_STATE_ESTAB {
            continue;
        }
        out.push(ConnRaw {
            pid: u32_at(b, o + 20),
            local_ip: IpAddr::V4(Ipv4Addr::new(b[o + 4], b[o + 5], b[o + 6], b[o + 7])),
            local_port: port_at(b, o + 8),
            remote_ip: IpAddr::V4(Ipv4Addr::new(b[o + 12], b[o + 13], b[o + 14], b[o + 15])),
            remote_port: port_at(b, o + 16),
        });
    }
    out
}

pub fn parse_v6(b: &[u8]) -> Vec<ConnRaw> {
    if b.len() < 4 {
        return Vec::new();
    }
    let n = u32_at(b, 0) as usize;
    let mut out = Vec::new();
    for i in 0..n {
        // MIB_TCP6ROW_OWNER_PID: laddr[16], lscope, lport, raddr[16], rscope, rport, state, pid
        let o = 4 + i * 56;
        if o + 56 > b.len() || u32_at(b, o + 48) != MIB_TCP_STATE_ESTAB {
            continue;
        }
        let mut l = [0u8; 16];
        let mut r = [0u8; 16];
        l.copy_from_slice(&b[o..o + 16]);
        r.copy_from_slice(&b[o + 24..o + 40]);
        let as_ip = |a: [u8; 16]| {
            let v6 = Ipv6Addr::from(a);
            v6.to_ipv4_mapped()
                .map(IpAddr::V4)
                .unwrap_or(IpAddr::V6(v6))
        };
        out.push(ConnRaw {
            pid: u32_at(b, o + 52),
            local_ip: as_ip(l),
            local_port: port_at(b, o + 20),
            remote_ip: as_ip(r),
            remote_port: port_at(b, o + 44),
        });
    }
    out
}

pub fn tcp_established() -> Vec<ConnRaw> {
    let mut v = parse_v4(&table(AF_INET));
    v.extend(parse_v6(&table(AF_INET6)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_hand_built_v4_row() {
        let mut b = vec![0u8; 4 + 24];
        b[0] = 1;
        b[4..8].copy_from_slice(&5u32.to_le_bytes());
        b[8..12].copy_from_slice(&[192, 168, 1, 23]);
        b[12..14].copy_from_slice(&50000u16.to_be_bytes());
        b[16..20].copy_from_slice(&[140, 82, 112, 3]);
        b[20..22].copy_from_slice(&443u16.to_be_bytes());
        b[24..28].copy_from_slice(&4242u32.to_le_bytes());
        let rows = parse_v4(&b);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pid, 4242);
        assert_eq!(rows[0].remote_ip.to_string(), "140.82.112.3");
        assert_eq!((rows[0].local_port, rows[0].remote_port), (50000, 443));
    }

    #[test]
    fn sees_a_loopback_connection_this_test_opens() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let _c = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (_s, _) = l.accept().unwrap();
        let me = std::process::id();
        let rows = tcp_established();
        let mine: Vec<_> = rows.iter().filter(|r| r.pid == me).collect();
        assert!(
            mine.iter().any(|r| r.remote_port == port),
            "client half missing: {mine:?}"
        );
        assert!(
            mine.iter().any(|r| r.local_port == port),
            "server half missing: {mine:?}"
        );
    }
}
