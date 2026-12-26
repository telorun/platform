//! **The connection counter**: the sidecar of every version a connection can start, in the agent's own image as the
//! hidden `connection-counter`. It shares its pod's network, passes no traffic, and says how long nobody connected to
//! the application (`GET /idle`) by two things the kernel keeps for the pod: how many TCP connections were accepted,
//! which misses none however short, and which are open on the ports that wake it. The readiness probe asks it instead
//! of the application (`GET /readyz`), so it knows every connection made to look at the pod, its own and the
//! probe's, and takes those alone for no use; any other is one, the application's own to itself included.
//!
//! Its image is pinned in the version's run record, so an agent writes this container for, and reads these answers
//! from, an older one: neither ever changes meaning (`vectors/connection-counter.json`). No Node twin.

use std::cell::{Cell, RefCell};
use std::io::{self, BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use telo_agent_protocol::ApplicationPort;
use telorun_http_transport::http::{Method, StatusCode};
use telorun_http_transport::{Body, Deadlines, HttpClient, Request};
use tokio::io::{copy, sink, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::{Mutex, Semaphore};
use tokio::task::{spawn_local, yield_now};
use tokio::time::{sleep, timeout, Instant};

use super::objects::restricted_container;
use crate::bounds::{
    ACTIVATOR_ACCEPT_PAUSE, COUNTER_APP_ANSWERS_WITHIN, COUNTER_CPU_MILLICORES, COUNTER_HEAD_BYTES, COUNTER_LINES,
    COUNTER_MEMORY_MIB, COUNTER_READINGS, COUNTER_REQUESTS, COUNTER_REQUEST_WITHIN, IDLE_ANSWER_BYTES,
    IDLE_ANSWER_WITHIN,
};
use crate::machine::run::health_port;

/// The container, and the hidden command it runs.
pub const COUNTER: &str = "connection-counter";
/// The name of the port it answers at.
pub const STATUS: &str = "status";
const IDLE_PATH: &str = "/idle";
const READY_PATH: &str = "/readyz";
/// What the kernel keeps of the network of whoever reads it.
const KERNEL: &str = "/proc/net";
const ANSWER_ENDS_WITHIN: Duration = Duration::from_millis(100);

/// Where the sidecar of an application with these ports answers: a port neither it nor its health listener has.
pub fn status_port(ports: &[ApplicationPort]) -> u16 {
    let health = health_port(ports);
    (health.saturating_add(1)..=u16::MAX).find(|port| ports.iter().all(|of| of.port != *port)).unwrap_or(u16::MAX)
}

/// The container as a version's pods have it, last of their init containers: `ports` wake the application, which
/// answers for its health at `health_port`.
pub fn counter_container(image: &str, ports: &[u16], health_port: u16, status_port: u16) -> Value {
    let mut arguments = vec![COUNTER.to_owned()];
    arguments.extend(ports.iter().flat_map(|port| ["--port".to_owned(), port.to_string()]));
    arguments.extend(["--health-port".to_owned(), health_port.to_string()]);
    arguments.extend(["--listen".to_owned(), format!(":{status_port}")]);
    let mut container = restricted_container(COUNTER, image, COUNTER_MEMORY_MIB, COUNTER_CPU_MILLICORES, json!(arguments));
    container["restartPolicy"] = json!("Always");
    container["ports"] = json!([{ "name": STATUS, "containerPort": status_port, "protocol": "TCP" }]);
    container
}

/// What it says of how long its pod was quiet.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Idle {
    idle_seconds: u64,
}

/// Asks the sidecar at `at` for how many whole seconds nobody has been connected to its pod.
pub async fn idle_seconds(http: &HttpClient, at: SocketAddr) -> Result<u64, String> {
    let request = Request::builder().method(Method::GET).uri(format!("http://{at}{IDLE_PATH}")).body(Body::empty());
    let request = request.map_err(|error| error.to_string())?;
    let deadlines = Deadlines { connect: IDLE_ANSWER_WITHIN, idle: IDLE_ANSWER_WITHIN, overall: Some(IDLE_ANSWER_WITHIN) };
    let answer = http.send(request, deadlines).await.map_err(|error| error.message)?;
    if answer.status() != StatusCode::OK {
        return Err(format!("it answered {}", answer.status().as_u16()));
    }
    let said = answer.into_body().read_to_end(IDLE_ANSWER_BYTES).await.map_err(|error| error.message)?;
    let said: Idle = serde_json::from_slice(&said).map_err(|error| format!("its answer does not read: {error}"))?;
    Ok(said.idle_seconds)
}

/// What the container is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counting {
    ports: Vec<u16>,
    health_port: u16,
    listen: u16,
}

impl Counting {
    /// `None` for anything but what [`counter_container`] writes.
    pub fn parse(flags: &[&str]) -> Option<Self> {
        let (mut ports, mut health_port, mut listen) = (Vec::new(), None, None);
        let (pairs, rest) = flags.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        for [flag, value] in pairs {
            match *flag {
                "--port" => ports.push(value.parse().ok()?),
                "--health-port" => health_port = Some(value.parse().ok()?),
                "--listen" => listen = Some(value.strip_prefix(':')?.parse().ok()?),
                _ => return None,
            }
        }
        Some(Self { ports, health_port: health_port?, listen: listen? })
    }
}

/// Counts and answers until the pod ends.
pub async fn run(counting: Counting) -> Result<(), String> {
    let mut ended = signal(SignalKind::terminate()).map_err(|error| format!("signals cannot be listened to: {error}"))?;
    let listener = listen(counting.listen).map_err(|error| format!("port {} cannot be listened on: {error}", counting.listen))?;
    let counter = Counter::new(counting, KERNEL.into(), listener);
    tokio::select! {
        served = counter.serve() => served.map_err(|error| format!("it cannot listen any more: {error}")),
        // As its pod's first process it is not ended by a signal nobody takes.
        _ = ended.recv() => Ok(()),
    }
}

/// Every address of the pod, of either family.
fn listen(port: u16) -> io::Result<std::net::TcpListener> {
    std::net::TcpListener::bind((Ipv6Addr::UNSPECIFIED, port))
        // A node without IPv6.
        .or_else(|_| std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)))
}

struct Counter {
    counting: Counting,
    kernel: PathBuf,
    /// Never waited on: what waits to be accepted is taken from it at once ([`Self::take_waiting`]).
    listener: std::net::TcpListener,
    /// Connections accepted in the pod that were made to look at it: those to this sidecar, and its own to the
    /// application.
    own: Cell<u64>,
    /// Held while the sidecar has a connection to the application, which is counted a moment after it is made.
    asking: Mutex<()>,
    /// The connections of everybody else at the last reading; `None` where that was none.
    others: Cell<Option<u64>>,
    /// When a connection of anybody else was last seen, or this began.
    seen: Cell<Instant>,
    /// Said once, until it reads again.
    unread: RefCell<Option<String>>,
    room: Arc<Semaphore>,
}

impl Counter {
    fn new(counting: Counting, kernel: PathBuf, listener: std::net::TcpListener) -> Rc<Self> {
        let counter = Self {
            counting,
            kernel,
            listener,
            own: Cell::new(0),
            asking: Mutex::new(()),
            others: Cell::new(None),
            seen: Cell::new(Instant::now()),
            unread: RefCell::default(),
            room: Arc::new(Semaphore::new(COUNTER_REQUESTS)),
        };
        counter.others.set(counter.accepted().ok());
        Rc::new(counter)
    }

    async fn serve(self: Rc<Self>) -> io::Result<()> {
        self.listener.set_nonblocking(true)?;
        let waiting = TcpListener::from_std(self.listener.try_clone()?)?;
        loop {
            match waiting.accept().await {
                Ok((stream, _)) => self.taken(stream),
                Err(error) => {
                    eprintln!("a connection cannot be taken: {error}");
                    sleep(ACTIVATOR_ACCEPT_PAUSE).await;
                }
            }
            self.take_waiting();
        }
    }

    /// Takes every connection that waits to be accepted now, whatever the runtime was told of yet.
    fn take_waiting(self: &Rc<Self>) {
        while let Ok((stream, _)) = self.listener.accept() {
            let stream = stream.set_nonblocking(true).and_then(|()| TcpStream::from_std(stream));
            match stream {
                Ok(stream) => self.taken(stream),
                Err(error) => {
                    self.own.set(self.own.get() + 1);
                    eprintln!("a connection cannot be answered: {error}");
                }
            }
        }
    }

    fn taken(self: &Rc<Self>, mut stream: TcpStream) {
        self.own.set(self.own.get() + 1);
        // One beyond the bound is closed: whoever asks again finds room.
        let Ok(permit) = Arc::clone(&self.room).try_acquire_owned() else { return };
        let me = Rc::clone(self);
        spawn_local(async move {
            let _permit = permit;
            let Ok(Some(line)) = timeout(COUNTER_REQUEST_WITHIN, head_line(&mut stream)).await else { return };
            let answer = me.answer(&line, Instant::now()).await;
            // Whoever asked and is gone is told nothing.
            drop(timeout(COUNTER_REQUEST_WITHIN, stream.write_all(answer.as_bytes())).await);
        });
    }

    /// The whole answer to the request that begins with `line`.
    async fn answer(self: &Rc<Self>, line: &str, now: Instant) -> String {
        let (status, body) = match line.split(' ').collect::<Vec<_>>().as_slice() {
            ["GET", IDLE_PATH, _] => match self.idle(now).await {
                Ok(seconds) => {
                    self.unread.borrow_mut().take();
                    (StatusCode::OK, Some(json!({ "idleSeconds": seconds })))
                }
                Err(error) => {
                    let why = error.to_string();
                    if self.unread.replace(Some(why.clone())).as_ref() != Some(&why) {
                        eprintln!("what the kernel keeps of the pod's connections cannot be read: {why}");
                    }
                    (StatusCode::SERVICE_UNAVAILABLE, None)
                }
            },
            ["GET", READY_PATH, _] => (self.ready().await, None),
            _ => (StatusCode::NOT_FOUND, None),
        };
        let reason = status.canonical_reason().unwrap_or_default();
        let head = format!("HTTP/1.1 {} {reason}\r\nConnection: close\r\n", status.as_u16());
        match body.map(|body| body.to_string()) {
            Some(body) => format!("{head}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()),
            None => format!("{head}Content-Length: 0\r\n\r\n"),
        }
    }

    /// The application's own answer for its health, `503` where it gives none.
    async fn ready(&self) -> StatusCode {
        let _asking = self.asking.lock().await;
        let answered = timeout(COUNTER_APP_ANSWERS_WITHIN, self.ask_application()).await;
        answered.ok().flatten().unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
    }

    async fn ask_application(&self) -> Option<StatusCode> {
        let port = self.counting.health_port;
        for address in [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)] {
            // Refused, none was accepted.
            let Ok(mut stream) = TcpStream::connect((address, port)).await else { continue };
            self.own.set(self.own.get() + 1);
            let at = SocketAddr::new(address, port);
            let request = format!("GET {READY_PATH} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n");
            stream.write_all(request.as_bytes()).await.ok()?;
            let line = head_line(&mut stream).await?;
            // What is left of its answer is read, so that it is not cut off while the application still ends it.
            drop(timeout(ANSWER_ENDS_WITHIN, copy(&mut stream.take(COUNTER_HEAD_BYTES), &mut sink())).await);
            return StatusCode::from_bytes(line.split(' ').nth(1)?.as_bytes()).ok();
        }
        None
    }

    /// Whole seconds since a connection of anybody else was last seen, or since this began; 0 while one is open.
    async fn idle(self: &Rc<Self>, now: Instant) -> io::Result<u64> {
        let others = self.count_others().await?;
        // The list is long where many are open, and the counter alone says it was used.
        let quiet = others.is_some() && self.others.replace(others) == others;
        if !quiet || self.is_open().await? {
            self.seen.set(now);
            return Ok(0);
        }
        Ok(now.saturating_duration_since(self.seen.get()).as_secs())
    }

    /// How many connections were accepted in the pod that were not made to look at it; `None` where so many come
    /// that no reading is whole.
    async fn count_others(self: &Rc<Self>) -> io::Result<Option<u64>> {
        let _asking = self.asking.lock().await;
        for _ in 0..COUNTER_READINGS {
            // One of its own the kernel counted and nobody took yet would be somebody's use: a reading holds where
            // none came while it was read twice.
            self.take_waiting();
            let (own, first) = (self.own.get(), self.accepted()?);
            self.take_waiting();
            if self.accepted()? == first && self.own.get() == own {
                return Ok(Some(first.wrapping_sub(own)));
            }
        }
        Ok(None)
    }

    /// How many TCP connections were accepted in the pod's network, of either family.
    fn accepted(&self) -> io::Result<u64> {
        let text = std::fs::read_to_string(self.kernel.join("snmp"))?;
        let mut lines = text.lines().filter_map(|line| line.strip_prefix("Tcp:"));
        let counted = lines.next().zip(lines.next()).and_then(|(names, values)| {
            let at = names.split_whitespace().position(|name| name == "PassiveOpens")?;
            values.split_whitespace().nth(at)?.parse().ok()
        });
        counted.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "snmp says nothing of PassiveOpens"))
    }

    /// Whether a connection is open on a port that wakes the application: read line by line, up to the first.
    async fn is_open(&self) -> io::Result<bool> {
        for list in ["tcp", "tcp6"] {
            let file = match std::fs::File::open(self.kernel.join(list)) {
                Ok(file) => file,
                // A node without IPv6.
                Err(error) if list == "tcp6" && error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let mut lines = BufReader::new(file);
            let mut line = Vec::new();
            for at in 1.. {
                line.clear();
                if lines.by_ref().take(COUNTER_HEAD_BYTES).read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                if open_port(&line)?.is_some_and(|port| self.counting.ports.contains(&port)) {
                    return Ok(true);
                }
                if at % COUNTER_LINES == 0 {
                    // The readiness probe is answered meanwhile.
                    yield_now().await;
                }
            }
        }
        Ok(false)
    }
}

/// The pod's port a line of the kernel's list says a connection is open on: none for the list's head, a socket that
/// listens, and a connection that is over (`TIME_WAIT`, `CLOSE`).
fn open_port(line: &[u8]) -> io::Result<Option<u16>> {
    const NOT_OPEN: [&str; 3] = ["06", "07", "0A"];
    let unread = || io::Error::new(io::ErrorKind::InvalidData, "a line of the list of connections does not read");
    let line = std::str::from_utf8(line).map_err(|_| unread())?;
    let mut fields = line.split_ascii_whitespace();
    let (Some(number), Some(local), Some(_), Some(state)) = (fields.next(), fields.next(), fields.next(), fields.next()) else {
        return Err(unread());
    };
    if number == "sl" || NOT_OPEN.contains(&state) {
        return Ok(None);
    }
    let port = local.rsplit_once(':').and_then(|(_, port)| u16::from_str_radix(port, 16).ok());
    port.map(Some).ok_or_else(unread)
}

/// The first line of a head, once all of the head is there; `None` where none comes.
async fn head_line(stream: &mut TcpStream) -> Option<String> {
    let (mut head, mut limited) = (Vec::new(), stream.take(COUNTER_HEAD_BYTES));
    while !head.windows(4).any(|end| end == b"\r\n\r\n") {
        if limited.read_buf(&mut head).await.ok()? == 0 {
            return None;
        }
    }
    let end = head.windows(2).position(|end| end == b"\r\n")?;
    String::from_utf8(head[..end].to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use telorun_http_transport::EgressPolicy;
    use tokio::task::LocalSet;

    use super::*;

    const HEAD: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
    const HEAD6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../vectors/connection-counter.json")).unwrap()
    }

    /// What the kernel keeps, as it writes it.
    fn kernel(at: &Path, accepted: u64, tcp: &[&str], tcp6: &[&str]) {
        let snmp = format!(
            "Ip: Forwarding DefaultTTL\nIp: 1 64\nTcp: RtoAlgorithm RtoMin RtoMax MaxConn ActiveOpens PassiveOpens AttemptFails\n\
             Tcp: 1 200 120000 -1 895908 {accepted} 29281\nUdp: InDatagrams\nUdp: 7\n"
        );
        std::fs::write(at.join("snmp"), snmp).unwrap();
        std::fs::write(at.join("tcp"), format!("{HEAD}{}", tcp.concat())).unwrap();
        std::fs::write(at.join("tcp6"), format!("{HEAD6}{}", tcp6.concat())).unwrap();
    }

    /// A line of `/proc/net/tcp`: a socket at `10.0.0.5:<port>` in `state`.
    fn socket(port: u16, state: &str) -> String {
        format!("   7: 0500000A:{port:04X} 0100000A:D431 {state} 00000000:00000000 00:00000000 00000000  1000        0 48567912 1 0000000000000000 20 4 30 10 -1\n")
    }

    /// The same of `/proc/net/tcp6`.
    fn socket6(port: u16, state: &str) -> String {
        format!("   7: 0000000000000000FFFF00000500000A:{port:04X} 0000000000000000FFFF00000100000A:D431 {state} 00000000:00000000 00:00000000 00000000  1000        0 48567912 1 0000000000000000 20 4 30 10 -1\n")
    }

    fn counter(at: &Path, health_port: u16) -> Rc<Counter> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        Counter::new(Counting { ports: vec![8080, 9000], health_port, listen: 0 }, at.into(), listener)
    }

    #[test]
    fn the_container_is_the_vector_s_and_is_told_what_it_is_written_with() {
        let vector = &vectors()["container"];
        let given = &vector["given"];
        let number = |value: &Value| u16::try_from(value.as_u64().unwrap()).unwrap();
        let ports: Vec<u16> = given["ports"].as_array().unwrap().iter().map(number).collect();
        let (health_port, status_port) = (number(&given["healthPort"]), number(&given["statusPort"]));
        let made = counter_container(given["image"].as_str().unwrap(), &ports, health_port, status_port);
        assert_eq!(made, vector["written"]);
        let arguments: Vec<&str> = made["args"].as_array().unwrap().iter().map(|argument| argument.as_str().unwrap()).collect();
        assert_eq!(arguments[0], COUNTER);
        assert_eq!(Counting::parse(&arguments[1..]), Some(Counting { ports, health_port, listen: status_port }));
        assert_eq!(Counting::parse(&["--listen", ":9181"]), None);
        assert_eq!(Counting::parse(&["--health-port", "9180", "--listen", ":9181", "--other", "1"]), None);
    }

    #[tokio::test]
    async fn it_answers_as_the_vector_says_and_the_agent_reads_it() {
        LocalSet::new()
            .run_until(async {
                let directory = tempfile::tempdir().unwrap();
                kernel(directory.path(), 7, &[&socket(8080, "0A")], &[]);
                let vectors = vectors();
                let counter = counter(directory.path(), 1);
                let began = counter.seen.get();
                for case in vectors["idle"].as_array().unwrap() {
                    let after = Duration::from_secs(case["quietSeconds"].as_u64().unwrap());
                    let answered = counter.answer(case["request"].as_str().unwrap(), began + after).await;
                    let (head, body) = answered.split_once("\r\n\r\n").unwrap();
                    assert_eq!(head.lines().next(), case["status"].as_str());
                    assert!(head.contains("\r\nContent-Type: application/json\r\n"), "{head}");
                    assert_eq!(serde_json::from_str::<Value>(body).unwrap(), case["body"]);
                }
                for case in vectors["readyz"].as_array().unwrap() {
                    // An application that answers this, and one that listens nowhere.
                    let application = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                    let port = application.local_addr().unwrap().port();
                    if let Some(says) = case["application"].as_str().map(str::to_owned) {
                        application.set_nonblocking(true).unwrap();
                        let application = TcpListener::from_std(application).unwrap();
                        spawn_local(async move {
                            let (mut stream, _) = application.accept().await.unwrap();
                            assert_eq!(head_line(&mut stream).await.unwrap(), "GET /readyz HTTP/1.1");
                            stream.write_all(format!("{says}\r\nContent-Length: 6\r\n\r\nready\n").as_bytes()).await.unwrap();
                        });
                    } else {
                        drop(application);
                    }
                    let counter = Counter::new(
                        Counting { ports: vec![8080], health_port: port, listen: 0 },
                        directory.path().into(),
                        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
                    );
                    let answered = counter.answer(case["request"].as_str().unwrap(), began).await;
                    assert_eq!(answered.lines().next(), case["status"].as_str());
                    assert!(answered.ends_with("\r\nContent-Length: 0\r\n\r\n"), "{answered}");
                }
                // Over a real connection, which is the agent's own and no use of the application.
                kernel(directory.path(), 8, &[], &[]);
                let at = counter.listener.local_addr().unwrap();
                counter.own.set(0);
                spawn_local(Rc::clone(&counter).serve());
                let http = HttpClient::tcp(None, EgressPolicy::open());
                assert_eq!(idle_seconds(&http, at).await, Ok(0));
                assert_eq!(counter.others.get(), Some(7));
            })
            .await;
    }

    #[tokio::test]
    async fn only_a_connection_of_somebody_else_begins_the_quiet_anew_and_an_open_one_keeps_it_at_zero() {
        LocalSet::new()
            .run_until(async {
                let directory = tempfile::tempdir().unwrap();
                let at = directory.path();
                let quiet = [socket(8080, "0A"), socket(8080, "06"), socket(5432, "01")];
                let quiet: Vec<&str> = quiet.iter().map(String::as_str).collect();
                kernel(at, 40, &quiet, &[]);
                let counter = counter(at, 1);
                let began = counter.seen.get();
                let after = |seconds| began + Duration::from_secs(seconds);
                assert_eq!(counter.idle(after(30)).await.unwrap(), 30);
                // Two that look at the pod: accepted by the kernel, and still waiting for the sidecar to take them.
                let looks: Vec<_> = (0..2).map(|_| std::net::TcpStream::connect(counter.listener.local_addr().unwrap()).unwrap()).collect();
                kernel(at, 42, &quiet, &[]);
                assert_eq!(counter.idle(after(60)).await.unwrap(), 60);
                drop(looks);
                // One of somebody else that is over already, however it ended.
                kernel(at, 43, &quiet, &[]);
                assert_eq!(counter.idle(after(90)).await.unwrap(), 0);
                assert_eq!(counter.idle(after(120)).await.unwrap(), 30);
                // One that is open and says nothing, of either family and on any port that wakes it.
                for (tcp, tcp6) in [(vec![socket(9000, "01")], Vec::new()), (Vec::new(), vec![socket6(8080, "08")])] {
                    let lines = |of: &[String]| of.iter().map(String::as_str).map(str::to_owned).collect::<Vec<_>>();
                    let (tcp, tcp6) = (lines(&tcp), lines(&tcp6));
                    let of = |lines: &[String]| lines.concat();
                    kernel(at, 43, &[&of(&tcp)], &[&of(&tcp6)]);
                    assert_eq!(counter.idle(after(700)).await.unwrap(), 0);
                }
                kernel(at, 43, &quiet, &[]);
                assert_eq!(counter.idle(after(900)).await.unwrap(), 200);
                // What cannot be read is no quiet: nothing is said of it.
                std::fs::write(at.join("tcp"), format!("{HEAD}   0: nonsense\n")).unwrap();
                let answered = counter.answer("GET /idle HTTP/1.1", after(930)).await;
                assert!(answered.starts_with("HTTP/1.1 503 ") && !answered.contains("idleSeconds"), "{answered}");
            })
            .await;
    }
}
