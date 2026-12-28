//! The connection counter as a pod runs it, by the kernel's own account: the shipped program in a network of the
//! test's own, beside an application that is this process, asked over real connections. The machine's own network is
//! never touched.

#![cfg(target_os = "linux")]

mod support;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use support::{as_network_admin, docker_tests, AsNetworkAdmin};
use telo_agent::bounds::COUNTER_MEMORY_MIB;

const APPLICATION: u16 = 8080;
const HEALTH: u16 = 9180;
const SIDECAR: u16 = 9181;
/// More than an application is likely to hold open, all of which the kernel lists to the sidecar.
const MANY: usize = 10_000;

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

/// The status and the body `path` is answered with.
fn ask(path: &str) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", SIDECAR))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{SIDECAR}\r\n\r\n")?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    Ok((head.split(' ').nth(1).unwrap().parse().unwrap(), body.to_owned()))
}

fn idle() -> u64 {
    let (status, body) = ask("/idle").unwrap();
    assert_eq!(status, 200, "{body}");
    serde_json::from_str::<serde_json::Value>(&body).unwrap()["idleSeconds"].as_u64().unwrap()
}

/// Asks, and probes meanwhile as a kubelet does, until nobody was connected for `seconds`.
fn until_idle_for(seconds: u64, after: &str) {
    let until = Instant::now() + Duration::from_secs(30);
    while idle() < seconds {
        assert!(Instant::now() < until, "it is in use for ever after {after}");
        assert_eq!(ask("/readyz").unwrap().0, 200);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Run by the other test, in the network it makes.
#[test]
#[ignore = "is run by the other test, in a network of its own"]
fn within() {
    telo_agent::platform::raise_open_files().unwrap();
    // The application: it takes connections of either family and says nothing, and answers for its health.
    let application = TcpListener::bind(("::", APPLICATION)).unwrap();
    let health = TcpListener::bind(("127.0.0.1", HEALTH)).unwrap();
    std::thread::spawn(move || {
        for stream in health.incoming() {
            let mut stream = stream.unwrap();
            stream.read_exact(&mut [0; 64]).unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        }
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_telo-agent"));
    command.args(["connection-counter", "--port", "8080", "--health-port", "9180", "--listen", ":9181"]);
    let sidecar = Running(command.spawn().unwrap());
    let until = Instant::now() + Duration::from_secs(10);
    while ask("/readyz").is_err() {
        assert!(Instant::now() < until, "it does not listen");
        std::thread::sleep(Duration::from_millis(20));
    }

    // What asks it and what it asks for is no use of the application, however often.
    until_idle_for(2, "its start");

    // One that ended is seen however short it was, whichever way it ended and whatever its family.
    for (address, reset) in [("127.0.0.1", false), ("127.0.0.1", true), ("::1", false)] {
        let client = TcpStream::connect((address, APPLICATION)).unwrap();
        let (server, _) = application.accept().unwrap();
        if reset {
            rustix::net::sockopt::set_socket_linger(&client, Some(Duration::ZERO)).unwrap();
        }
        drop((client, server));
        assert_eq!(idle(), 0, "{address} {reset}");
        until_idle_for(1, "one that ended");
    }

    // Ones that are open and say nothing keep it at 0, however many there are, within the memory the container has
    // and with every probe answered in time.
    let open: Vec<(TcpStream, (TcpStream, SocketAddr))> = (0..MANY)
        .map(|_| (TcpStream::connect(("127.0.0.1", APPLICATION)).unwrap(), application.accept().unwrap()))
        .collect();
    for _ in 0..20 {
        assert_eq!(idle(), 0);
        let began = Instant::now();
        assert_eq!(ask("/readyz").unwrap().0, 200);
        assert!(began.elapsed() < Duration::from_secs(2), "a probe is answered after {:?}", began.elapsed());
    }
    // What it has to hold: pages of its executable, hundreds of megabytes in a debug build, are read again when the
    // container runs short.
    let status = std::fs::read_to_string(format!("/proc/{}/status", sidecar.0.id())).unwrap();
    let kib = |of: &str| -> u64 {
        let line = status.lines().find_map(|line| line.strip_prefix(of)).unwrap();
        line.trim().trim_end_matches(" kB").parse().unwrap()
    };
    let held = kib("VmHWM:") - kib("RssFile:");
    assert!(held < COUNTER_MEMORY_MIB * 1024, "it took {held} KiB");
    drop(open);
    until_idle_for(1, "the last was closed");
}

#[test]
fn it_tells_use_from_quiet_by_the_kernel_s_account_with_ten_thousand_connections_open() {
    if !docker_tests() {
        return;
    }
    assert!(matches!(as_network_admin("within", "none", &[]), AsNetworkAdmin::Outside));
}
