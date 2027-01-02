//! An offering whose claimants reach it through a relay, on the machine and the instances of the rollout tests: each
//! relay is the real program, on a thread of its own as it has a container of its own. That container is Linux's, and
//! so are these tests.

use std::fs::File;

use telo_agent::bounds::CLAIM_RELAY_UNREACHABLE_AFTER;
use telo_agent::machine::claim_relay::{
    forwarder, host_name, ByRelay, ClaimRelays, Membership, RelayHost, RelaySpec, SeenRelay,
};
#[cfg(target_os = "linux")]
use tokio::net::TcpStream;
use tokio::sync::oneshot;
#[cfg(target_os = "linux")]
use tokio::time::timeout;

#[cfg(target_os = "linux")]
use super::offerings::{
    ask, claimant_deployment, claimant_serves, dropped_deployment, offered, offering_bench, provisioner, Beside, CLAIMANT,
};
use super::*;

pub struct Relay {
    seen: SeenRelay,
    /// Held open, as a container's mount holds the directory it was made with, whatever takes its name later.
    directory: File,
    at: Ipv4Addr,
    /// Ends its thread as it is dropped.
    runs: Option<(oneshot::Sender<()>, std::thread::JoinHandle<()>)>,
}

/// The directory that is held open, whatever its name leads to by now.
#[cfg(target_os = "linux")]
fn through(directory: &File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
}

#[cfg(not(target_os = "linux"))]
fn through(_: &File) -> PathBuf {
    unreachable!("a relay runs in a container of Linux")
}

impl Relay {
    pub fn is_in(&self, environment: &str) -> bool {
        self.seen.networks.contains_key(environment)
    }

    fn start(&mut self) {
        let (stop, stopped) = oneshot::channel();
        let (directory, at) = (through(&self.directory), self.at);
        let runs = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            LocalSet::new().block_on(&runtime, async {
                tokio::select! {
                    ended = forwarder::run(directory, at.into()) => ended.unwrap_or_else(|refusal| panic!("{refusal}")),
                    _ = stopped => {}
                }
            });
        });
        self.runs = Some((stop, runs));
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        if let Some((stop, runs)) = self.runs.take() {
            drop(stop);
            // Its ports are let go of with it.
            runs.join().unwrap();
        }
    }
}

struct Relays(Rc<World>);

pub fn claimants(world: &Rc<World>, state: &Path, faults: &Faults) -> Rc<dyn Claimants> {
    let patience = world.relay_patience.get().unwrap_or(CLAIM_RELAY_UNREACHABLE_AFTER);
    let relays = ClaimRelays::new(Rc::new(Relays(Rc::clone(world))), state, faults.clone(), patience);
    Rc::new(ByRelay(Rc::new(relays)))
}

impl Relays {
    fn with(&self, environment: &str, change: impl FnOnce(&mut Relay)) -> Done<'_, ()> {
        change(self.0.relays.borrow_mut().get_mut(environment).unwrap());
        done(())
    }
}

impl RelayHost for Relays {
    fn image(&self) -> Done<'_, String> {
        if self.0.relay_unmakeable.get() {
            return Box::pin(std::future::ready(Err(EngineError::Unavailable("no image yet".into()))));
        }
        done("this".to_owned())
    }

    fn seen<'a>(&'a self, environment: Option<&'a str>) -> Done<'a, Vec<SeenRelay>> {
        let relays = self.0.relays.borrow();
        let seen = relays.values().map(|relay| relay.seen.clone());
        done(seen.filter(|seen| environment.is_none_or(|id| id == seen.environment_id)).collect())
    }

    fn make<'a>(&'a self, spec: &'a RelaySpec) -> Done<'a, ()> {
        let id = spec.environment_id.clone();
        assert!(self.0.networks.borrow()[&id].contains(spec.address), "in its environment's network");
        let taken = self.0.made.borrow().values().any(|made| made.address.ip() == spec.address);
        assert!(!taken, "at an address no instance has");
        self.0.say("relay made".to_owned());
        let networks = BTreeMap::from([(id.clone(), Membership { address: spec.address, named: false })]);
        let seen = SeenRelay { environment_id: id.clone(), running: false, networks };
        let directory = File::open(&spec.directory).unwrap();
        let relay = Relay { seen, directory, at: spec.address, runs: None };
        assert!(self.0.relays.borrow_mut().insert(id, relay).is_none(), "one for each environment");
        done(())
    }

    fn start<'a>(&'a self, environment: &'a str) -> Done<'a, ()> {
        self.with(environment, |relay| {
            relay.start();
            relay.seen.running = true;
        })
    }

    fn join<'a>(&'a self, environment: &'a str, of: &'a str, address: Ipv4Addr, name: Option<&'a str>) -> Done<'a, ()> {
        assert!(self.0.networks.borrow()[of].contains(address), "in the claimant's network");
        assert_eq!(name, Some(host_name(environment).as_str()));
        if self.0.relay_unjoinable.get() {
            return Box::pin(std::future::ready(Err(EngineError::Unavailable("its network takes nobody".into()))));
        }
        self.0.say(format!("join {of}"));
        self.with(environment, |relay| {
            relay.seen.networks.insert(of.to_owned(), Membership { address, named: true });
        })
    }

    fn leave<'a>(&'a self, environment: &'a str, of: &'a str) -> Done<'a, ()> {
        self.0.say(format!("leave {of}"));
        self.with(environment, |relay| {
            relay.seen.networks.remove(of);
        })
    }

    fn remove<'a>(&'a self, environment: &'a str) -> Done<'a, ()> {
        if self.0.relays.borrow_mut().remove(environment).is_some() {
            self.0.say("relay removed".to_owned());
        }
        done(())
    }
}

/// A bench whose offering is reached through a relay.
#[cfg(target_os = "linux")]
fn relayed_bench(pool: u8, timing: Timing) -> Bench {
    let bench = offering_bench(pool, timing);
    *bench.world.relayed.borrow_mut() = Some((PathBuf::new(), Faults::default()));
    bench
}

/// Connects through the relay, as a claimant does, and hears which deployment's instance answers.
#[cfg(target_os = "linux")]
async fn heard(bench: &Bench, running: &Running) -> (TcpStream, String) {
    let at = SocketAddr::new(bench.world.relays.borrow()[ENVIRONMENT].at.into(), 8080);
    let answered = async {
        let mut visitor = TcpStream::connect(at).await.unwrap();
        let (mut said, mut byte) = (Vec::new(), [0; 1]);
        while visitor.read(&mut byte).await.unwrap() == 1 && byte[0] != b'\n' {
            said.push(byte[0]);
        }
        (visitor, String::from_utf8(said).unwrap())
    };
    running.tasks.run_until(timeout(Duration::from_secs(15), answered)).await.expect("nobody answers and nobody closes")
}

#[cfg(target_os = "linux")]
fn relay_is(bench: &Bench, networks: &[&str]) -> bool {
    let relays = bench.world.relays.borrow();
    relays.get(ENVIRONMENT).is_some_and(|relay| relay.seen.networks.keys().eq(networks))
}

#[cfg(target_os = "linux")]
fn called(running: &Running, of: &Deployment) -> bool {
    offered(running).is_some_and(|view| view.deployment_id == of.id && view.addresses.is_some())
}

#[cfg(target_os = "linux")]
#[test]
fn a_relay_is_with_a_claimant_from_before_it_starts_until_its_network_goes_and_leads_by_one_address_to_what_serves() {
    on_thread(|| async {
        let mut bench = relayed_bench(200, Timing::default());
        let running = bench.start(Faults::default()).await;
        let (first, second) = (provisioner("1"), provisioner("2"));
        ask(&mut bench, &running, Beside::Nothing, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "called", |_| called(&running, &first)).await;
        let addresses = offered(&running).unwrap().addresses.unwrap();
        assert_eq!(addresses.keys().collect::<Vec<_>>(), ["http"], "the provisioner's port has none");
        assert_eq!((addresses["http"].host.as_str(), addresses["http"].port), (host_name(ENVIRONMENT).as_str(), 8080));
        assert!(relay_is(&bench, &[ENVIRONMENT]), "nobody claims yet");

        bench.log();
        ask(&mut bench, &running, Beside::Claimant, |_| {}).await;
        bench.until(&running, "the claimant", |_| claimant_serves(&running)).await;
        let log = bench.log();
        let at = |what: &str| log.iter().position(|line| line.contains(what)).unwrap_or_else(|| panic!("{what}: {log:?}"));
        assert!(at(&format!("join {CLAIMANT}")) < at(&format!("start {}", claimant_deployment().id)), "{log:?}");

        // Another version is another table, for the relay there is.
        assert_eq!(heard(&bench, &running).await.1, first.id);
        ask(&mut bench, &running, Beside::Claimant, |wanted| wanted.deployment = Some(second.clone())).await;
        bench.until(&running, "the second", |view| serves(&second, 1)(view) && called(&running, &second)).await;
        assert_eq!(offered(&running).unwrap().addresses, Some(addresses));
        assert_eq!(heard(&bench, &running).await.1, second.id);

        // An agent that comes again finds it as it is.
        drop(running);
        let running = bench.start(Faults::default()).await;
        ask(&mut bench, &running, Beside::Claimant, |_| {}).await;
        bench.until(&running, "called again", |_| called(&running, &second)).await;
        assert!(!bench.log().iter().any(|line| line.contains("relay") || line.contains("join")));

        ask(&mut bench, &running, Beside::Gone, |_| {}).await;
        bench.until(&running, "gone", |_| !bench.world.networks.borrow().contains_key(CLAIMANT)).await;
        assert!(relay_is(&bench, &[ENVIRONMENT]));

        // It holds an offering no more.
        bench.ask(&running, |_| {}).await;
        let kept = || std::fs::read_dir(bench.state.path().join("claim-relays")).unwrap().count();
        bench.until(&running, "no relay", |_| bench.world.relays.borrow().is_empty() && kept() == 0).await;
        assert!(serves(&second, 1)(&running.machine.environment(ENVIRONMENT).unwrap()));
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_claimant_s_connection_through_a_relay_starts_what_sleeps_and_keeps_it_running() {
    on_thread(|| async {
        let timing = Timing { idle_after: Duration::from_millis(200), look_every: Duration::from_millis(20) };
        let mut bench = relayed_bench(201, timing);
        let running = bench.start(Faults::default()).await;
        let first = provisioner("1");
        ask(&mut bench, &running, Beside::Claimant, |wanted| {
            (wanted.deployment, wanted.scale_to_zero) = (Some(first.clone()), true);
        })
        .await;
        let asleep = |view: &EnvironmentView| view.scaled_to_zero == Some(true) && view.instances.is_empty();
        bench.until(&running, "asleep", asleep).await;
        let (visitor, said) = heard(&bench, &running).await;
        assert_eq!(said, first.id);
        // Nothing of the machine's own sees it: the relay alone knows it is there.
        let looks = bench.world.looks.get();
        bench.until(&running, "looked at", |_| bench.world.looks.get() > looks + 40).await;
        assert!(bench.world.running().contains(&first.id));
        drop(visitor);
        bench.until(&running, "asleep again", asleep).await;

        // A start that fails closes who waits for it, and says why.
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Ends(3));
        assert_eq!(heard(&bench, &running).await.1, "");
        bench.until(&running, "its failure", |view| asleep(view) && view.scaling.is_some()).await;
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_claimant_asked_for_with_its_offering_starts_only_once_the_relay_is_in_its_network() {
    on_thread(|| async {
        let mut bench = relayed_bench(211, Timing::default());
        let running = bench.start(Faults::default()).await;
        let first = provisioner("1");
        // The offering's own instance is not ready for as long as the test says.
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Waits);
        bench.world.relay_unmakeable.set(true);
        ask(&mut bench, &running, Beside::Claimant, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "its network", |_| bench.world.networks.borrow().contains_key(CLAIMANT)).await;
        running.tasks.run_until(tokio::time::sleep(Duration::from_secs(1))).await;
        let started = format!("start {}", claimant_deployment().id);
        assert!(!bench.world.log.borrow().contains(&started), "there is no relay to let it in");

        bench.world.relay_unmakeable.set(false);
        bench.until(&running, "the claimant", |_| claimant_serves(&running)).await;
        assert!(relay_is(&bench, &[ENVIRONMENT, CLAIMANT]), "it is there before the offering serves");
        let log = bench.log();
        let at = |what: &str| log.iter().position(|line| line.contains(what)).unwrap_or_else(|| panic!("{what}: {log:?}"));
        assert!(at(&format!("join {CLAIMANT}")) < at(&started), "{log:?}");
        bench.world.go.send_replace(true);
        bench.until(&running, "called", |view| serves(&first, 1)(view) && called(&running, &first)).await;
        assert_eq!(heard(&bench, &running).await.1, first.id);
    });
}

#[cfg(target_os = "linux")]
#[test]
fn an_offering_that_never_admits_holds_back_a_version_that_claims_from_it_and_no_other() {
    on_thread(|| async {
        let mut bench = relayed_bench(212, Timing::default());
        bench.world.relay_unjoinable.set(true);
        let running = bench.start(Faults::default()).await;
        let first = provisioner("1");
        ask(&mut bench, &running, Beside::Claimant, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "the offering", serves(&first, 1)).await;
        running.tasks.run_until(tokio::time::sleep(Duration::from_secs(1))).await;
        let started = format!("start {}", claimant_deployment().id);
        assert!(!bench.world.log.borrow().contains(&started), "it claims from what does not admit it");

        // Its claim is still there, detached, and the version that drops the need waits for nobody: not for that one,
        // and not for the claim it takes from an offering of another target, which this agent holds no item of.
        ask(&mut bench, &running, Beside::Dropped, |_| {}).await;
        let dropped = dropped_deployment();
        bench.until(&running, "the version without the need", |_| {
            running.machine.environment(CLAIMANT).is_some_and(|view| serves(&dropped, 1)(&view))
        })
        .await;
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_relay_whose_directory_was_deleted_and_made_again_is_made_anew_once_it_stays_unreachable() {
    on_thread(|| async {
        let mut bench = relayed_bench(208, Timing::default());
        bench.world.relay_patience.set(Some(Duration::from_secs(1)));
        let running = bench.start(Faults::default()).await;
        let first = provisioner("1");
        ask(&mut bench, &running, Beside::Claimant, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "both", |view| serves(&first, 1)(view) && claimant_serves(&running)).await;
        assert_eq!(heard(&bench, &running).await.1, first.id);

        let directory = bench.state.path().join("claim-relays").join(ENVIRONMENT);
        std::fs::remove_dir_all(&directory).unwrap();
        std::fs::create_dir(&directory).unwrap();
        bench.log();
        ask(&mut bench, &running, Beside::Claimant, |_| {}).await;
        let made_anew = || bench.world.log.borrow().iter().any(|line| line == "relay made");
        bench.until(&running, "made anew", |_| made_anew() && relay_is(&bench, &[ENVIRONMENT, CLAIMANT])).await;
        assert_eq!(heard(&bench, &running).await.1, first.id);
    });
}

/// Has a claimant come to an offering and go, then the offering go, with an agent that is killed at `kill`; every point
/// passed. Whatever it left, another agent ends with what was asked for.
#[cfg(target_os = "linux")]
fn claimed_and_gone(kill: Option<&str>, pool: u8) -> Vec<String> {
    let passed: Rc<RefCell<Vec<String>>> = Rc::default();
    let (noted, dies) = (Rc::clone(&passed), kill.map(str::to_owned));
    let what = format!("killed at {kill:?}");
    on_thread(|| async move {
        let mut bench = relayed_bench(pool, Timing::default());
        let died: Rc<Cell<bool>> = Rc::default();
        let dead = Rc::clone(&died);
        let faults = Faults::at(move |point| {
            if !dead.get() {
                noted.borrow_mut().push(point.to_owned());
            }
            // Killed, it reaches nothing further either.
            dead.set(dead.get() || dies.as_deref() == Some(point));
            dead.get()
        });
        let mut running = bench.start(faults).await;
        let first = provisioner("1");
        let steps: [(Beside, bool); 4] =
            [(Beside::Nothing, true), (Beside::Claimant, true), (Beside::Gone, true), (Beside::Nothing, false)];
        for (beside, holds) in steps {
            let done = |bench: &Bench, running: &Running| match (beside, holds) {
                (_, false) => bench.world.relays.borrow().is_empty(),
                (Beside::Claimant | Beside::Dropped, _) => claimant_serves(running) && relay_is(bench, &[ENVIRONMENT, CLAIMANT]),
                (Beside::Gone, _) => !bench.world.networks.borrow().contains_key(CLAIMANT) && relay_is(bench, &[ENVIRONMENT]),
                (Beside::Nothing, _) => called(running, &first) && relay_is(bench, &[ENVIRONMENT]),
            };
            let deployed = Some(first.clone());
            match holds {
                true => ask(&mut bench, &running, beside, |wanted| wanted.deployment = deployed).await,
                false => bench.ask(&running, |_| {}).await,
            }
            bench.until(&running, &what, |_| died.get() || done(&bench, &running)).await;
            if died.replace(false) {
                drop(running);
                running = bench.start(Faults::default()).await;
                bench.until(&running, &what, |_| done(&bench, &running)).await;
            }
            if holds {
                assert_eq!(heard(&bench, &running).await.1, first.id, "{what}");
            }
        }
    });
    passed.take()
}

#[cfg(target_os = "linux")]
#[test]
fn a_kill_at_any_step_of_making_joining_leaving_and_removing_a_relay_is_the_same_step_again() {
    let passed = claimed_and_gone(None, 202);
    for point in
        ["relay.recorded", "relay.table_written", "relay.made", "relay.started", "relay.joined", "relay.left", "relay.removed"]
    {
        assert!(passed.iter().any(|of| of == point), "{point} of {passed:?}");
        claimed_and_gone(Some(point), 202);
    }
}
