//! End to end: the real binary with this OS's default provider, its loopback server and the
//! WebSocket, as a wallpaper engine or browser would use them. Runs on every OS in CI, so a
//! platform where `serve` stops working fails here and not on a user's desktop.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "0123456789abcdef0123";

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start() -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_osmosis"))
        .args(["serve", "--token", TOKEN, "--port", "0", "--duration", "60"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn osmosis");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    // keep draining, so a later println in the server never hits a closed pipe
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    // "OSmosis 0.1.0 | provider nt | http://127.0.0.1:PORT/?t=TOKEN"
    let port = line
        .split("127.0.0.1:")
        .nth(1)
        .and_then(|s| s.split('/').next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no URL in the first line: {line:?}"));
    Server { child, port }
}

fn connect(port: u16) -> TcpStream {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

fn get(port: u16, path: &str, extra: &str) -> (u16, String) {
    let mut s = connect(port);
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}Connection: close\r\n\r\n"
    )
    .unwrap();
    // Headers, then Content-Length bytes: a wrongly accepted upgrade (101) never closes, so
    // reading to the end would hang until the server exits instead of failing fast.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        if s.read(&mut b).unwrap_or(0) == 0 {
            break;
        }
        head.push(b[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())?
        })
        .unwrap_or(0);
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).unwrap();
    let text = head + &String::from_utf8_lossy(&body);
    (status(&text), text)
}

fn status(response: &str) -> u16 {
    response
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0)
}

const UPGRADE: &str = "Upgrade: websocket\r\nConnection: Upgrade\r\n\
    Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n";

/// Reads one unmasked server frame: (opcode, payload).
fn frame(s: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut h = [0u8; 2];
    s.read_exact(&mut h).unwrap();
    let len = match h[1] & 127 {
        126 => {
            let mut b = [0u8; 2];
            s.read_exact(&mut b).unwrap();
            u16::from_be_bytes(b) as usize
        }
        127 => {
            let mut b = [0u8; 8];
            s.read_exact(&mut b).unwrap();
            u64::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    let mut p = vec![0u8; len];
    s.read_exact(&mut p).unwrap();
    (h[0] & 15, p)
}

#[test]
fn serve_answers_the_page_and_guards_machine_data() {
    let srv = start();
    let (code, body) = get(srv.port, &format!("/?t={TOKEN}"), "");
    assert_eq!(code, 200);
    assert!(body.contains("<canvas"), "the page: {body}");
    assert_eq!(get(srv.port, "/main.js", "").0, 200);
    assert_eq!(get(srv.port, "/gl.js", "").0, 200);
    assert_eq!(get(srv.port, &format!("/history?t={TOKEN}"), "").0, 200);
    assert_eq!(get(srv.port, "/history?t=wrong", "").0, 403);
    let evil = format!("Origin: https://evil.example\r\n{UPGRADE}");
    assert_eq!(get(srv.port, &format!("/ws?t={TOKEN}"), &evil).0, 403);
    assert_eq!(get(srv.port, "/ws?t=wrong", UPGRADE).0, 403);
}

#[test]
fn the_websocket_streams_this_machine_including_the_server_itself() {
    let srv = start();
    let mut s = connect(srv.port);
    write!(
        s,
        "GET /ws?t={TOKEN} HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: http://127.0.0.1:{p}\r\n{UPGRADE}\r\n",
        p = srv.port
    )
    .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        s.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    assert_eq!(status(&String::from_utf8_lossy(&head)), 101);

    let (op, hello) = frame(&mut s);
    assert_eq!(op, 1);
    let hello = String::from_utf8(hello).unwrap();
    assert!(hello.contains("\"type\":\"hello\""), "{hello}");
    let self_pid = format!(",{},", srv.child.id());
    assert!(
        hello.contains(&format!("\"self_pid\":{}", srv.child.id())),
        "{hello}"
    );

    // The process table must come from the real provider: it has to list the server's own pid.
    let deadline = Instant::now() + Duration::from_secs(15);
    let (mut ticks, mut saw_self) = (0, false);
    while Instant::now() < deadline && !(saw_self && ticks > 0) {
        let (op, p) = frame(&mut s);
        if op != 1 {
            continue;
        }
        let text = String::from_utf8_lossy(&p);
        if text.starts_with("{\"type\":\"tick\"") {
            ticks += 1;
        }
        if text.starts_with("{\"type\":\"procs\"") && text.contains(&self_pid) {
            saw_self = true;
        }
    }
    assert!(ticks > 0, "no tick frame within 15 s");
    assert!(
        saw_self,
        "the process table never listed the server's own pid"
    );
}
