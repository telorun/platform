//! Where an environment's one address leads, held by real packets in network namespaces of the test's own: a
//! machine, two instances of one application, another application, and a machine beside it. The machine's own
//! network is never touched.

#![cfg(target_os = "linux")]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use support::namespaces::in_namespaces;
use support::{as_network_admin, docker_tests, on_thread, AsNetworkAdmin};
use telo_agent::machine::instances::{Closed, Forwarding};
use telo_agent::machine::netfilter::{Attributes, Batch, Connection, DELETE_RULE, DELETE_TABLE};
use telo_agent::machine::nf_table::{ForwardSwitch, NfTable, IP_FORWARD, TABLE};
use telo_agent::machine::packet_filter::{Claimed, Filtered, Filtering, PacketFilter, Service};

const ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 214, 0, 30);
const ONE: &str = "10.214.0.2:9000";
const TWO: &str = "10.214.0.3:9000";
/// Where the agent's own activator listens, on the machine's loopback.
const ACTIVATOR: &str = "127.0.0.1:20000";

fn closed() -> Closed {
    Closed {
        pool: Some("10.214.0.0/16".parse().unwrap()),
        networks: Vec::new(),
        ports: vec![8080],
        admitted: vec![0, 65_530],
        forwarding: None,
    }
}

fn service(endpoints: &[&str]) -> Service {
    let endpoints = endpoints.iter().map(|endpoint| endpoint.parse().unwrap()).collect();
    unclaimed(ADDRESS, BTreeMap::from([(8080, endpoints)]))
}

fn unclaimed(address: Ipv4Addr, ports: BTreeMap<u16, Vec<SocketAddrV4>>) -> Service {
    Service { address, ports, claimed: BTreeMap::new(), claimants: BTreeSet::new() }
}

/// A connection, and who is at its other end.
struct Open(BufReader<TcpStream>);

impl Open {
    fn new() -> std::io::Result<Self> {
        let stream = TcpStream::connect_timeout(&SocketAddr::new(ADDRESS.into(), 8080), Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        Ok(Self(BufReader::new(stream)))
    }

    /// Its name, and from where it is asked.
    fn says(&mut self) -> String {
        self.0.get_mut().write_all(b"who\n").unwrap();
        let mut line = String::new();
        self.0.read_line(&mut line).unwrap();
        line.trim().to_owned()
    }
}

fn reaches(from: &str, to: &str) -> bool {
    let script =
        "import socket, sys\ns = socket.socket(); s.settimeout(1.5)\ns.connect((sys.argv[1], int(sys.argv[2])))";
    let (host, port) = to.split_once(':').unwrap();
    let done = Command::new("ip").args(["netns", "exec", from, "python3", "-c", script, host, port]).output().unwrap();
    done.status.success()
}

/// Answers as an instance does, on the machine's loopback.
fn answer_as_the_activator() {
    answer_at(ACTIVATOR);
}

fn answer_at(address: &str) {
    let listener = std::net::TcpListener::bind(address).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            std::thread::spawn(move || {
                while stream.read_line(&mut String::new()).is_ok_and(|read| read > 0) {
                    stream.get_mut().write_all(b"activator\n").unwrap();
                }
            });
        }
    });
}

/// Asks until nobody is seen to use the address: a connection that is closed ends a moment later.
async fn until_quiet(filtering: &Filtering, after: &str) {
    let (of, until) = (["env".to_owned()], Instant::now() + Duration::from_secs(10));
    while !filtering.used(&of).await.unwrap().is_empty() {
        assert!(Instant::now() < until, "it is used for ever after {after}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Run by the other test, in the namespace it makes.
#[test]
#[ignore = "is run by the other test, in a namespace of its own"]
fn within_asleep() {
    on_thread(|| async {
        answer_as_the_activator();
        let switch = ForwardSwitch { setting: IP_FORWARD.into(), record: "/run/ip-forward".into() };
        let table = Rc::new(NfTable::named(TABLE).switching(switch));
        let filtering = Filtering::new(Rc::clone(&table) as Rc<dyn PacketFilter>);
        filtering.resume("env", service(&[ONE]));
        filtering.close(closed()).await.unwrap();
        let of = ["env".to_owned()];
        until_quiet(&filtering, "its start").await;

        // One that ended, however short and whichever way it did, was a connection once.
        for reset in [false, true] {
            let open = Open::new().unwrap();
            if reset {
                rustix::net::sockopt::set_socket_linger(open.0.get_ref(), Some(Duration::ZERO)).unwrap();
            }
            drop(open);
            assert_eq!(filtering.used(&of).await.unwrap().len(), 1, "reset {reset}");
            until_quiet(&filtering, "one that ended").await;
        }
        // One that is open and says nothing goes on being one, and what was counted is no other table.
        let mut open = Open::new().unwrap();
        for _ in 0..3 {
            assert_eq!(filtering.used(&of).await.unwrap().len(), 1);
        }
        let as_it_was = Filtered { closed: closed(), services: BTreeMap::from([("env".to_owned(), service(&[ONE]))]) };
        assert!(table.holds(&as_it_was).await.unwrap());

        // Led to the activator, whoever connects is held there; who was connected before goes on.
        filtering.lead("env", Some(service(&[ACTIVATOR]))).await.unwrap();
        assert_eq!((Open::new().unwrap().says(), open.says()), ("activator".into(), "one 10.214.0.1".into()));
        // It is reached by the address alone, and by the machine's own alone.
        assert_eq!(TcpStream::connect(ACTIVATOR).unwrap_err().kind(), ErrorKind::ConnectionRefused);
        for from in ["one", "other", "lan"] {
            for to in ["10.214.0.30:8080", "10.214.0.1:20000", "10.214.0.33:20000", "192.0.2.1:20000"] {
                assert!(!reaches(from, to), "{from} {to}");
            }
        }
        // As it is where the machine forwards for its applications' networks itself.
        drop(open);
        until_quiet(&filtering, "the last instance's").await;
        drop(Open::new().unwrap());
        let forwarding = Forwarding { networks: "br".to_owned(), interfaces: vec!["br0".to_owned()] };
        filtering.close(Closed { forwarding: Some(forwarding), ..closed() }).await.unwrap();
        // What the counter showed was read before the whole table was written over it.
        assert_eq!(filtering.used(&of).await.unwrap().len(), 1);
        until_quiet(&filtering, "the whole table was put").await;
        assert_eq!(Open::new().unwrap().says(), "activator");
        until_quiet(&filtering, "the machine forwards").await;
        // Networks that come and go use nothing.
        filtering.close(closed()).await.unwrap();
        assert!(filtering.used(&of).await.unwrap().is_empty());

        // Back at an instance, nothing passes through the agent.
        filtering.lead("env", Some(service(&[TWO]))).await.unwrap();
        assert_eq!(Open::new().unwrap().says(), "two 10.214.0.1");
        filtering.remove().await.unwrap();
        assert!(TcpStream::connect(ACTIVATOR).is_ok(), "nothing of it is left");
    });
}

/// Run by the other test, in the namespace it makes.
#[test]
#[ignore = "is run by the other test, in a namespace of its own"]
fn within() {
    on_thread(|| async {
        let table = Rc::new(NfTable::named(TABLE));
        let mut filtered = Filtered { closed: closed(), ..Filtered::default() };
        let mut wants = |endpoints: &[&str]| {
            filtered.services.insert("env".to_owned(), service(endpoints));
            filtered.clone()
        };

        // With nowhere to lead it refuses, at once.
        table.put(&wants(&[])).await.unwrap();
        assert!(table.holds(&wants(&[])).await.unwrap());
        let began = Instant::now();
        assert_eq!(Open::new().err().unwrap().kind(), ErrorKind::ConnectionRefused);
        assert!(began.elapsed() < Duration::from_millis(500));

        // Whoever is asked is asked by the machine, and goes on being whoever it was.
        table.switch(Some(&service(&[])), Some(&service(&[ONE]))).await.unwrap();
        let mut first = Open::new().unwrap();
        assert_eq!(first.says(), "one 10.214.0.1");
        table.switch(Some(&service(&[ONE])), Some(&service(&[TWO]))).await.unwrap();
        assert!(table.holds(&wants(&[TWO])).await.unwrap() && !table.holds(&wants(&[ONE])).await.unwrap());
        let mut second = Open::new().unwrap();
        assert_eq!((first.says(), second.says()), ("one 10.214.0.1".into(), "two 10.214.0.1".into()));
        table.switch(Some(&service(&[TWO])), Some(&service(&[ONE, TWO]))).await.unwrap();
        let mut reached: Vec<_> = (0..40).map(|_| Open::new().unwrap().says()).collect();
        reached.sort_unstable();
        reached.dedup();
        assert_eq!(reached, ["one 10.214.0.1", "two 10.214.0.1"]);
        table.put(&wants(&[])).await.unwrap();
        assert_eq!((first.says(), second.says()), ("one 10.214.0.1".into(), "two 10.214.0.1".into()));

        // It is the machine's own alone: neither an instance's, its own application's included, nor another
        // machine's, whom its network would reach.
        table.put(&wants(&[ONE, TWO])).await.unwrap();
        for from in ["one", "other", "lan"] {
            assert!(!reaches(from, "10.214.0.30:8080"), "{from}");
        }
        assert!(reaches("one", TWO));

        // Put back at once by its owner, whatever somebody else did, while connections go on.
        let filtering = Rc::new(Filtering::new(Rc::clone(&table) as Rc<dyn PacketFilter>));
        filtering.resume("env", service(&[ONE]));
        filtering.close(closed()).await.unwrap();
        let keeper = Rc::clone(&filtering);
        tokio::task::spawn_local(async move {
            loop {
                keeper.touched().await.unwrap();
                keeper.restore().await.unwrap();
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let named = Attributes::default().text(1, TABLE);
        let rules = named.clone().text(2, "closed");
        for (operation, attributes) in
            [(DELETE_TABLE, &Attributes::default()), (DELETE_TABLE, &named), (DELETE_RULE, &rules)]
        {
            let mut batch = Batch::begun();
            batch.ask(operation, 0, attributes, "");
            Connection::open().unwrap().commit(batch).unwrap();
            assert!(!table.holds(&wants(&[ONE])).await.unwrap());
            let began = Instant::now();
            while !table.holds(&wants(&[ONE])).await.unwrap() {
                assert!(began.elapsed() < Duration::from_secs(1));
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(Open::new().unwrap().says(), "one 10.214.0.1");
            assert_eq!(first.says(), "one 10.214.0.1");
        }

        // Nothing of one that is gone is left.
        filtering.lead("env", None).await.unwrap();
        assert!(table.holds(&Filtered { closed: closed(), ..Filtered::default() }).await.unwrap());
        filtering.remove().await.unwrap();
        assert!(Open::new().is_err());
    });
}

/// Where the agent's activator listens for claimants: the machine's own address in the offering's range.
const GATE: &str = "10.214.0.1:20000";
/// Another application, and its range.
const CLAIMANT: &str = "app-other";
const RANGE: &str = "10.214.0.32/27";

/// A connection opened, or a socket that sends, in another network than the machine's.
struct Talk {
    child: Child,
    said: ChildStdin,
    heard: BufReader<ChildStdout>,
}

impl Talk {
    /// To a port of the offering's address; how it failed otherwise, and that was at once where it was refused.
    fn open(from: &str, kind: &str, port: u16) -> Result<Self, String> {
        let script = "import socket, sys\n\
            s = socket.socket(socket.AF_INET, getattr(socket, sys.argv[3])); s.settimeout(1.5)\n\
            try:\n    s.connect((sys.argv[1], int(sys.argv[2])))\n\
            except Exception as error:\n    print(type(error).__name__, flush=True); sys.exit()\n\
            print('open', flush=True)\n\
            for line in sys.stdin:\n\
            \x20   try:\n        s.sendall(line.encode()); print(s.recv(100).decode().strip(), flush=True)\n\
            \x20   except Exception as error:\n        print(type(error).__name__, flush=True)";
        let mut command = Command::new("ip");
        command.args(["netns", "exec", from, "python3", "-c", script, &ADDRESS.to_string(), &port.to_string(), kind]);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (said, heard) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        let mut talk = Self { child, said, heard };
        match talk.hears().as_str() {
            "open" => Ok(talk),
            failed => Err(failed.to_owned()),
        }
    }

    fn hears(&mut self) -> String {
        let mut line = String::new();
        self.heard.read_line(&mut line).unwrap();
        line.trim().to_owned()
    }

    fn says(&mut self) -> String {
        self.said.write_all(b"who\n").unwrap();
        self.hears()
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        // It may have ended by itself.
        drop(self.child.kill());
        self.child.wait().unwrap();
    }
}

/// An offering's service: its claimants reach a TCP port and a UDP one, and `leads` is where the first does.
fn offering(leads: &[&str]) -> Service {
    let to = |endpoints: &[&str]| endpoints.iter().map(|endpoint| endpoint.parse().unwrap()).collect::<Vec<_>>();
    Service {
        claimed: BTreeMap::from([
            (8080, Claimed { udp: false, to: to(leads), activator: Some(GATE.parse().unwrap()) }),
            (8053, Claimed { udp: true, to: to(&[ONE]), activator: None }),
        ]),
        ..service(&[ONE])
    }
}

/// Run by the other test, in the namespace it makes.
#[test]
#[ignore = "is run by the other test, in a namespace of its own"]
fn within_claimed() {
    on_thread(|| async {
        answer_at(GATE);
        let table = || {
            let switch = ForwardSwitch { setting: IP_FORWARD.into(), record: "/run/ip-forward".into() };
            Rc::new(NfTable::named(TABLE).switching(switch))
        };
        let forwarding =
            Forwarding { networks: "app-".to_owned(), interfaces: ["app-br", CLAIMANT].map(str::to_owned).to_vec() };
        let closed = Closed { forwarding: Some(forwarding), ..closed() };
        let claimants = |ranges: &[&str]| {
            BTreeMap::from([("env".to_owned(), ranges.iter().map(|range| range.parse().unwrap()).collect())])
        };
        let of = ["env".to_owned()];
        let (tcp, udp) = ("SOCK_STREAM", "SOCK_DGRAM");
        let filtering = Filtering::new(table() as Rc<dyn PacketFilter>);
        filtering.resume("env", offering(&[ONE]));
        filtering.close(closed.clone()).await.unwrap();

        // Kept apart until it claims, and still where another does.
        assert!(Talk::open(CLAIMANT, tcp, 8080).is_err());
        filtering.admit(claimants(&["10.214.0.64/27"])).await.unwrap();
        assert!(Talk::open(CLAIMANT, tcp, 8080).is_err());
        until_quiet(&filtering, "its start").await;

        // As itself, at what is claimed alone; and nobody else.
        filtering.admit(claimants(&[RANGE, "10.214.0.64/27"])).await.unwrap();
        let mut open = Talk::open(CLAIMANT, tcp, 8080).unwrap();
        assert_eq!(open.says(), "one 10.214.0.34");
        assert_eq!(Talk::open(CLAIMANT, udp, 8053).unwrap().says(), "one-udp 10.214.0.34");
        for (kind, port) in [(tcp, 8053), (tcp, 9000)] {
            assert!(Talk::open(CLAIMANT, kind, port).is_err(), "{kind} {port}");
        }
        assert_ne!(Talk::open(CLAIMANT, udp, 8080).unwrap().says(), "one-udp 10.214.0.34");
        assert!(!reaches(CLAIMANT, ONE), "its instances are reached at that address alone");
        for from in ["one", "lan"] {
            assert!(Talk::open(from, tcp, 8080).is_err(), "{from}");
        }
        // It is used while one of theirs is open, and what comes by is counted.
        assert_eq!(filtering.used(&of).await.unwrap().len(), 1);

        // An agent that comes again finds all of it, and cuts nothing.
        let (again, held) = (table(), {
            let service = Service { claimants: claimants(&[RANGE, "10.214.0.64/27"])["env"].clone(), ..offering(&[ONE]) };
            Filtered { closed: closed.clone(), services: BTreeMap::from([("env".to_owned(), service)]) }
        });
        assert!(again.holds(&held).await.unwrap());
        let filtering = Filtering::new(again as Rc<dyn PacketFilter>);
        filtering.resume("env", offering(&[ONE]));
        filtering.admit(claimants(&[RANGE, "10.214.0.64/27"])).await.unwrap();
        filtering.close(closed.clone()).await.unwrap();
        assert_eq!(open.says(), "one 10.214.0.34");

        // Asleep, they are led to the activator, which nobody reaches where it listens for them.
        filtering.lead("env", Some(offering(&[GATE]))).await.unwrap();
        let mut held = Talk::open(CLAIMANT, tcp, 8080).unwrap();
        assert_eq!((held.says(), open.says()), ("activator".into(), "one 10.214.0.34".into()));
        for from in ["one", CLAIMANT, "lan"] {
            assert!(!reaches(from, GATE), "{from}");
        }
        assert!(TcpStream::connect(GATE).is_err());
        // One that is awake again leaves the activator listening, as closed as before.
        filtering.lead("env", Some(offering(&[TWO]))).await.unwrap();
        assert_eq!(Talk::open(CLAIMANT, tcp, 8080).unwrap().says(), "two 10.214.0.34");
        assert_eq!(held.says(), "activator");
        assert!(!reaches(CLAIMANT, GATE) && !reaches("one", GATE));

        // Led nowhere it refuses, at once.
        filtering.lead("env", Some(offering(&[]))).await.unwrap();
        assert_eq!(Talk::open(CLAIMANT, tcp, 8080).err().unwrap(), "ConnectionRefusedError");

        // Who claims no more opens none; what is open ends by itself.
        filtering.lead("env", Some(offering(&[ONE]))).await.unwrap();
        filtering.admit(BTreeMap::new()).await.unwrap();
        assert!(Talk::open(CLAIMANT, tcp, 8080).is_err());
        assert_eq!(open.says(), "one 10.214.0.34");
    });
}

/// Instances on one bridge, as an application's are; every machine here passes packets on.
const SCRIPT: &str = r#"
set -e
mount -t tmpfs none /run
mkdir /run/netns
ip link set lo up
echo 1 > /proc/sys/net/ipv4/ip_forward
ip link add br0 type bridge && ip addr add 10.214.0.1/27 dev br0 && ip link set br0 up
for at in one:2 two:3; do
  name=${at%:*}
  ip netns add $name
  ip link add $name type veth peer name eth0 netns $name
  ip link set $name master br0 up
  ip netns exec $name sh -c "ip link set lo up; ip addr add 10.214.0.${at#*:}/27 dev eth0; ip link set eth0 up; ip route add default via 10.214.0.1"
done
for at in other:10.214.0.33:10.214.0.34 lan:192.0.2.1:192.0.2.2; do
  name=${at%%:*} rest=${at#*:}
  ip netns add $name
  ip link add $name type veth peer name eth0 netns $name
  ip addr add ${rest%:*}/27 dev $name && ip link set $name up
  ip netns exec $name sh -c "ip addr add ${rest#*:}/27 dev eth0; ip link set eth0 up; ip route add default via ${rest%:*}"
done
served=
for name in one two; do
  ip netns exec $name python3 - $name <<'PY' &
import socket, sys, threading
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("0.0.0.0", 9000)); s.listen(64)
u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); u.bind(("0.0.0.0", 9000))
def datagrams():
    while True:
        _, peer = u.recvfrom(100)
        u.sendto(f"{sys.argv[1]}-udp {peer[0]}\n".encode(), peer)
threading.Thread(target=datagrams, daemon=True).start()
def serve(c, peer):
    for _ in c.makefile("r"):
        c.sendall(f"{sys.argv[1]} {peer[0]}\n".encode())
while True:
    threading.Thread(target=serve, args=s.accept(), daemon=True).start()
PY
  served="$served $!"
done
trap 'kill $served' EXIT
for name in one two; do
  for at in 1 2 3 4 5 6 7 8 9 10; do
    ip netns exec $name python3 -c 'import socket; socket.create_connection(("127.0.0.1", 9000), 1)' 2>/dev/null && break
    sleep 0.2
  done
done
"$TEST" --ignored --exact "$WITHIN" --quiet --nocapture >&2
"#;

/// Runs one of the tests above among them.
fn run_within(test: &str) {
    run_among(SCRIPT, test);
}

fn run_among(script: &str, test: &str) {
    if !docker_tests() {
        return;
    }
    let output = in_namespaces(script)
        .env("TEST", std::env::current_exe().unwrap())
        .env("WITHIN", test)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn an_address_leads_where_it_is_told_for_new_connections_of_the_machine_alone() {
    run_within("within");
}

#[test]
fn at_zero_an_address_leads_to_the_activator_which_nothing_else_reaches_and_what_connects_is_counted() {
    run_within("within_asleep");
}

#[test]
fn the_claimants_of_an_offering_reach_its_address_and_nobody_else_does() {
    // Applications' networks are told by what their names begin with.
    let script = SCRIPT.replace("br0", "app-br").replace("other:10", "app-other:10");
    run_among(&script, "within_claimed");
}

/// Whether a program of the machine's, run as `uid`, reaches an application's address.
fn reaches_as(uid: u32, to: &str) -> bool {
    let script = "import os, socket, sys\nos.setgid(int(sys.argv[1])); os.setuid(int(sys.argv[1]))\n\
                  s = socket.socket(); s.settimeout(1.5)\ns.connect((sys.argv[2], int(sys.argv[3])))";
    let (host, port) = to.split_once(':').unwrap();
    let done = Command::new("python3").args(["-c", script, &uid.to_string(), host, port]).output().unwrap();
    done.status.success()
}

#[test]
fn of_the_machine_s_own_programs_root_s_and_the_edge_s_alone_reach_an_application() {
    if !docker_tests() {
        return;
    }
    const TEST: &str = "of_the_machine_s_own_programs_root_s_and_the_edge_s_alone_reach_an_application";
    if let AsNetworkAdmin::Outside = as_network_admin(TEST, "none", &[]) {
        return;
    }
    let added = Command::new("ip").args(["addr", "add", "10.214.0.2/32", "dev", "lo"]).status().unwrap();
    assert!(added.success());
    let listener = std::net::TcpListener::bind("10.214.0.2:9000").unwrap();
    std::thread::spawn(move || listener.incoming().for_each(drop));
    let routed = Command::new("ip").args(["route", "add", "10.214.0.0/27", "dev", "lo"]).status().unwrap();
    assert!(routed.success());
    answer_as_the_activator();
    on_thread(|| async {
        let table = NfTable::named(TABLE);
        table.put(&Filtered { closed: closed(), ..Filtered::default() }).await.unwrap();
        assert!(reaches_as(0, ONE) && reaches_as(65_530, ONE));
        // As it is of one that sleeps, whose address leads to the machine's loopback.
        table.switch(None, Some(&service(&[ACTIVATOR]))).await.unwrap();
        let address = format!("{ADDRESS}:8080");
        assert!(reaches_as(0, &address) && reaches_as(65_530, &address));
        assert!(!reaches_as(1000, &address) && !reaches_as(1000, ACTIVATOR));
        let began = Instant::now();
        assert!(!reaches_as(1000, ONE));
        assert!(began.elapsed() < Duration::from_secs(1), "refused at once");
        table.remove().await.unwrap();
        assert!(reaches_as(1000, ONE));
    });
}

#[test]
fn a_thousand_environments_make_a_switch_no_slower() {
    if !docker_tests() {
        return;
    }
    const TEST: &str = "a_thousand_environments_make_a_switch_no_slower";
    // A network of its own with nothing on it, and the right to send as much at once as it takes.
    if let AsNetworkAdmin::Outside = as_network_admin(TEST, "none", &[]) {
        return;
    }
    on_thread(|| async {
        let table = NfTable::named(TABLE);
        let mut medians = Vec::new();
        for count in [10u32, 1000] {
            let mut filtered = Filtered { closed: closed(), ..Filtered::default() };
            let pool = u32::from(Ipv4Addr::new(10, 214, 0, 0));
            for at in 0..count {
                let address = Ipv4Addr::from(pool + at * 32 + 30);
                let endpoint = Ipv4Addr::from(pool + at * 32 + 2);
                let ports = BTreeMap::from([(8080, vec![format!("{endpoint}:8080").parse().unwrap()])]);
                filtered.services.insert(format!("env_{at}"), unclaimed(address, ports));
            }
            table.put(&filtered).await.unwrap();
            let (one, two) = (service(&[ONE]), service(&[TWO]));
            table.switch(filtered.services.get("env_0"), Some(&two)).await.unwrap();
            let mut took = Vec::new();
            for at in 0..40 {
                let (from, to) = if at % 2 == 0 { (&two, &one) } else { (&one, &two) };
                let began = Instant::now();
                table.switch(Some(from), Some(to)).await.unwrap();
                took.push(began.elapsed());
            }
            took.sort_unstable();
            let began = Instant::now();
            filtered.services.insert("env_0".to_owned(), two);
            assert!(table.holds(&filtered).await.unwrap());
            eprintln!("{count}: a switch in {:?}, all of it read in {:?}", took[20], began.elapsed());
            medians.push(took[20]);
        }
        assert!(medians[1] <= medians[0] * 2 + Duration::from_millis(5), "{medians:?}");
    });
}
