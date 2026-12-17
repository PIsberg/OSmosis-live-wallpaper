//! Pure parsers for the /proc files the procfs provider reads. Each takes the file's text, so the
//! tests run on captured samples and none depends on the machine.
//!
//! Field positions follow proc_pid_stat(5), proc_pid_status(5), proc_pid_io(5), proc_stat(5),
//! proc_meminfo(5) and the kernel's `/proc/net/tcp` format (Documentation/networking/proc_net_tcp.rst).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// `PF_KTHREAD` in the stat `flags` field: a kernel thread.
pub const PF_KTHREAD: u32 = 0x0020_0000;

/// The fields of `/proc/<pid>/stat` the provider uses. Times are clock ticks.
#[derive(Debug, Default, PartialEq)]
pub struct Stat {
    pub comm: String,
    pub state: u8,
    pub ppid: u32,
    pub flags: u32,
    pub minflt: u64,
    pub majflt: u64,
    pub utime: u64,
    pub stime: u64,
    pub threads: u32,
    pub starttime: u64,
    pub rss_pages: u64,
}

/// The fields of `/proc/<pid>/task/<tid>/status` the provider uses. Sizes are kB.
#[derive(Debug, Default, PartialEq)]
pub struct Status {
    pub running: bool,
    /// voluntary + nonvoluntary context switches of this one thread.
    pub ctxt: u64,
    pub rss_anon_kb: u64,
    pub swap_kb: u64,
}

/// Cumulative jiffies of one CPU from `/proc/stat`.
#[derive(Debug, Default, PartialEq)]
pub struct CpuTicks {
    pub busy: u64,
    pub total: u64,
}

/// The `/proc/meminfo` lines the provider uses, in kB.
#[derive(Debug, Default, PartialEq)]
pub struct MemInfo {
    pub total_kb: u64,
    pub available_kb: u64,
    pub committed_kb: u64,
    pub commit_limit_kb: u64,
}

/// One ESTABLISHED row of `/proc/net/tcp` or `/proc/net/tcp6`.
#[derive(Debug, PartialEq)]
pub struct TcpRow {
    pub local_ip: IpAddr,
    pub local_port: u16,
    pub remote_ip: IpAddr,
    pub remote_port: u16,
    pub inode: u64,
}

/// Parses `/proc/<pid>/stat`. The command name sits in parentheses and may itself contain
/// spaces and parentheses, so the fields are counted from the last `)`.
pub fn stat(s: &str) -> Option<Stat> {
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    if close < open {
        return None;
    }
    let rest: Vec<&str> = s[close + 1..].split_ascii_whitespace().collect();
    // rest[0] is field 3 (state)
    let f = |n: usize| rest.get(n - 3).and_then(|v| v.parse::<u64>().ok());
    Some(Stat {
        comm: s[open + 1..close].to_string(),
        state: *rest.first()?.as_bytes().first()?,
        ppid: f(4)? as u32,
        flags: f(9)? as u32,
        minflt: f(10)?,
        majflt: f(12)?,
        utime: f(14)?,
        stime: f(15)?,
        threads: f(20)? as u32,
        starttime: f(22)?,
        rss_pages: f(24)?,
    })
}

fn first_number(v: &str) -> u64 {
    v.split_ascii_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0)
}

/// Parses `/proc/<pid>/task/<tid>/status`.
pub fn status(s: &str) -> Status {
    let mut out = Status::default();
    for line in s.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        match k {
            "State" => out.running = v.trim_start().starts_with('R'),
            "voluntary_ctxt_switches" | "nonvoluntary_ctxt_switches" => out.ctxt += first_number(v),
            "RssAnon" => out.rss_anon_kb = first_number(v),
            "VmSwap" => out.swap_kb = first_number(v),
            _ => {}
        }
    }
    out
}

/// Parses `/proc/<pid>/io`: (read_bytes, write_bytes), the bytes that reached storage. `rchar`
/// and `wchar` also count pipes, sockets and page-cache hits, which is not what "disk" means.
pub fn io(s: &str) -> (u64, u64) {
    let (mut r, mut w) = (0, 0);
    for line in s.lines() {
        match line.split_once(':') {
            Some(("read_bytes", v)) => r = first_number(v),
            Some(("write_bytes", v)) => w = first_number(v),
            _ => {}
        }
    }
    (r, w)
}

/// Parses the `cpuN` lines of `/proc/stat` (not the aggregate `cpu` line). Busy is everything
/// but idle and iowait. guest and guest_nice are left out: the kernel already counts them in user
/// and nice.
pub fn cpus(s: &str) -> Vec<CpuTicks> {
    s.lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
        .map(|l| {
            let v: Vec<u64> = l
                .split_ascii_whitespace()
                .skip(1)
                .take(8)
                .map(|x| x.parse().unwrap_or(0))
                .collect();
            let total: u64 = v.iter().sum();
            let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
            CpuTicks {
                busy: total.saturating_sub(idle),
                total,
            }
        })
        .collect()
}

/// Parses `/proc/meminfo`.
pub fn meminfo(s: &str) -> MemInfo {
    let mut m = MemInfo::default();
    for line in s.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let slot = match k {
            "MemTotal" => &mut m.total_kb,
            "MemAvailable" => &mut m.available_kb,
            "Committed_AS" => &mut m.committed_kb,
            "CommitLimit" => &mut m.commit_limit_kb,
            _ => continue,
        };
        *slot = first_number(v);
    }
    m
}

/// Parses `/proc/net/dev`: (received, transmitted) bytes summed over every interface except
/// `lo`, whose traffic never leaves the machine.
pub fn net_dev(s: &str) -> (u64, u64) {
    let (mut rx, mut tx) = (0, 0);
    for line in s.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        if name.trim() == "lo" {
            continue;
        }
        let v: Vec<u64> = rest
            .split_ascii_whitespace()
            .map(|x| x.parse().unwrap_or(0))
            .collect();
        if v.len() >= 9 {
            rx += v[0];
            tx += v[8];
        }
    }
    (rx, tx)
}

/// An address of `/proc/net/tcp{,6}`: hex words in host byte order, then a hex port. An IPv4
/// address mapped into IPv6 comes back as IPv4, as on the v4 table.
fn endpoint(s: &str) -> Option<(IpAddr, u16)> {
    let (a, p) = s.split_once(':')?;
    let port = u16::from_str_radix(p, 16).ok()?;
    let word = |i: usize| {
        a.get(i * 8..i * 8 + 8)
            .and_then(|w| u32::from_str_radix(w, 16).ok())
            .map(u32::to_ne_bytes)
    };
    let ip = match a.len() {
        8 => IpAddr::V4(Ipv4Addr::from(word(0)?)),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(i)?);
            }
            let v6 = Ipv6Addr::from(b);
            v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4)
        }
        _ => return None,
    };
    Some((ip, port))
}

/// The ESTABLISHED rows (state 01) of `/proc/net/tcp` or `/proc/net/tcp6`.
pub fn tcp(s: &str) -> Vec<TcpRow> {
    s.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_ascii_whitespace().collect();
            if f.get(3) != Some(&"01") {
                return None;
            }
            let (local_ip, local_port) = endpoint(f.get(1)?)?;
            let (remote_ip, remote_port) = endpoint(f.get(2)?)?;
            Some(TcpRow {
                local_ip,
                local_port,
                remote_ip,
                remote_port,
                inode: f.get(9)?.parse().ok()?,
            })
        })
        .collect()
}

/// The inode of a `/proc/<pid>/fd/<n>` link target such as `socket:[12345]`.
pub fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_survives_a_command_name_with_spaces_and_parentheses() {
        let s = "4321 (Web Content (x)) R 1200 4321 1200 0 -1 4194560 9100 0 37 0 \
                 512 128 0 0 20 0 23 0 987654 2147483648 30000 18446744073709551615 \
                 1 1 0 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0\n";
        assert_eq!(
            stat(s),
            Some(Stat {
                comm: "Web Content (x)".into(),
                state: b'R',
                ppid: 1200,
                flags: 4194560,
                minflt: 9100,
                majflt: 37,
                utime: 512,
                stime: 128,
                threads: 23,
                starttime: 987654,
                rss_pages: 30000,
            })
        );
        assert!(stat("4321 (truncated").is_none());
    }

    #[test]
    fn kernel_threads_are_recognised_by_their_flag() {
        let k = stat("2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 3 0 0 20 0 1 0 2 0 0 18446744073709551615 0 0 0 0 0 0 0 2147483647 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0").unwrap();
        assert_ne!(k.flags & PF_KTHREAD, 0);
        let u = stat("1 (systemd) S 0 1 1 0 -1 4194560 1 2 3 4 5 6 0 0 20 0 1 0 9 0 3000 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0").unwrap();
        assert_eq!(u.flags & PF_KTHREAD, 0);
    }

    #[test]
    fn status_sums_both_kinds_of_context_switch() {
        let s = "Name:\tfirefox\nState:\tR (running)\nTgid:\t4321\nVmRSS:\t  120000 kB\n\
                 RssAnon:\t   80000 kB\nRssFile:\t   40000 kB\nVmSwap:\t    1024 kB\n\
                 Threads:\t23\nvoluntary_ctxt_switches:\t150\nnonvoluntary_ctxt_switches:\t7\n";
        assert_eq!(
            status(s),
            Status {
                running: true,
                ctxt: 157,
                rss_anon_kb: 80000,
                swap_kb: 1024,
            }
        );
        assert!(!status("State:\tS (sleeping)\n").running);
    }

    #[test]
    fn io_reads_storage_bytes_not_rchar() {
        let s = "rchar: 999999\nwchar: 888888\nsyscr: 1\nsyscw: 2\nread_bytes: 4096\n\
                 write_bytes: 8192\ncancelled_write_bytes: 0\n";
        assert_eq!(io(s), (4096, 8192));
    }

    #[test]
    fn per_cpu_lines_only_and_iowait_counts_as_idle() {
        // user nice system idle iowait irq softirq steal guest guest_nice
        let s = "cpu  100 0 50 1000 10 0 0 0 0 0\n\
                 cpu0 60 0 30 400 10 0 0 0 0 0\n\
                 cpu1 40 0 20 600 0 5 5 0 30 0\n\
                 intr 12345\nctxt 999\nbtime 1\n";
        assert_eq!(
            cpus(s),
            vec![
                CpuTicks {
                    busy: 90,
                    total: 500
                },
                CpuTicks {
                    busy: 70,
                    total: 670
                },
            ]
        );
    }

    #[test]
    fn meminfo_fields() {
        let s = "MemTotal:       16000000 kB\nMemFree:  1000 kB\nMemAvailable:   12000000 kB\n\
                 CommitLimit:    20000000 kB\nCommitted_AS:    5000000 kB\n";
        assert_eq!(
            meminfo(s),
            MemInfo {
                total_kb: 16000000,
                available_kb: 12000000,
                committed_kb: 5000000,
                commit_limit_kb: 20000000,
            }
        );
    }

    #[test]
    fn net_dev_sums_every_interface_but_loopback() {
        let s = "Inter-|   Receive                                                |  Transmit\n \
                 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    \
                 lo: 5000 10 0 0 0 0 0 0 5000 10 0 0 0 0 0 0\n  \
                 eth0:1000 5 0 0 0 0 0 0 200 3 0 0 0 0 0 0\n \
                 wlan0: 30 1 0 0 0 0 0 0 4 1 0 0 0 0 0 0\n";
        assert_eq!(net_dev(s), (1030, 204));
    }

    // /proc/net/tcp prints each 32-bit word of an address in host byte order.
    #[cfg(target_endian = "little")]
    #[test]
    fn tcp_keeps_established_rows_and_unmaps_v4_in_v6() {
        let v4 = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
                  0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1 0 100 0 0 10 0\n   \
                  1: 0100007F:C350 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 222 1 0 20 4 30 10 -1\n   \
                  2: 0F02000A:D2C4 08080808:01BB 01 00000000:00000000 02:000003E8 00000000  1000        0 333 2 0 20 4 30 10 -1\n";
        let rows = tcp(v4);
        assert_eq!(
            rows,
            vec![
                TcpRow {
                    local_ip: "127.0.0.1".parse().unwrap(),
                    local_port: 50000,
                    remote_ip: "127.0.0.1".parse().unwrap(),
                    remote_port: 8080,
                    inode: 222,
                },
                TcpRow {
                    local_ip: "10.0.2.15".parse().unwrap(),
                    local_port: 53956,
                    remote_ip: "8.8.8.8".parse().unwrap(),
                    remote_port: 443,
                    inode: 333,
                },
            ]
        );
        let v6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
                  0: 0000000000000000FFFF00000100007F:9C40 0000000000000000FFFF00000100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 444 1 0 20 4 30 10 -1\n   \
                  1: 00000000000000000000000001000000:01BB 00000000000000000000000001000000:A000 01 00000000:00000000 00:00000000 00000000  1000        0 555 1 0 20 4 30 10 -1\n";
        let rows = tcp(v6);
        assert_eq!(rows[0].local_ip, "127.0.0.1".parse::<IpAddr>().unwrap());
        assert_eq!(rows[0].remote_port, 8080);
        assert_eq!(rows[1].remote_ip, "::1".parse::<IpAddr>().unwrap());
        assert_eq!(rows[1].inode, 555);
    }

    #[test]
    fn socket_links() {
        assert_eq!(socket_inode("socket:[12345]"), Some(12345));
        assert_eq!(socket_inode("pipe:[12345]"), None);
        assert_eq!(socket_inode("/dev/null"), None);
    }
}
