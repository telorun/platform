//! An environment that holds a need offering, on the machine and the instances of the rollout tests: where its
//! provisioner is called, where its claimants reach it, and who they are.

use telo_agent::driver::{OfferingView, Offerings};
use tokio::net::TcpStream;

use super::*;

pub const CLAIMANT: &str = "env_cccccccccccccccccccccc";
const CLAIMANT_CLOSURE: &str = "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

/// A version with a port `http` its claimants reach and a port `api` its provisioner is called on.
pub fn provisioner(id: &str) -> Deployment {
    let mut deployment = deployment(id, false);
    deployment.ports.push(ApplicationPort { name: "api".into(), port: 8081, protocol: PortProtocol::Tcp });
    deployment
}

fn write_closure(bench: &Bench, digest: &str, ports: &str) {
    let closure = bench.state.path().join("closures").join(&digest[7..]);
    std::fs::create_dir_all(&closure).unwrap();
    let document = closure_document("tcp").replace(r#"[{"name":"http","transport":"tcp","exposure":"network"}]"#, ports);
    std::fs::write(closure.join("closure.json"), document).unwrap();
}

/// A bench whose one environment's closure is a provisioner's, with no public address. The claimant's is there as if
/// it had been fetched, and is named by every item from the first on: the machine lets go of what none named as it
/// looked, whenever that was, and there is no control plane here to fetch it from again.
pub fn offering_bench(pool: u8, timing: Timing) -> Bench {
    let mut bench = Bench { timing, ..Bench::new(pool) };
    bench.wanted.routed = false;
    let ports = r#"[{"name":"http","transport":"tcp","exposure":"network"},
        {"name":"api","transport":"tcp","exposure":"network","protocol":"telo.run/provisioner+http"}]"#;
    write_closure(&bench, CLOSURE, ports);
    write_closure(&bench, CLAIMANT_CLOSURE, r#"[{"name":"http","transport":"tcp","exposure":"network"}]"#);
    let Deployment { id: deployment_id, closure, runtime, .. } = claimant_deployment();
    bench.wanted.retained = vec![RetainedVersion { deployment_id, closure, runtime }];
    bench
}

/// What the desired state holds beside the offering's environment.
#[derive(Clone, Copy, PartialEq)]
pub enum Beside {
    Nothing,
    /// An environment and its claim.
    Claimant,
    /// The same environment, to be gone.
    Gone,
    /// The same environment and its claim, at a version that uses it no more.
    Dropped,
}

/// Asks for the offering's environment, and what is to be beside it.
pub async fn ask(bench: &mut Bench, running: &Running, beside: Beside, change: impl FnOnce(&mut Wanted)) {
    bench.wanted.generation += 1;
    change(&mut bench.wanted);
    let mut desired = bench.wanted.desired();
    let DesiredEnvironment::Present(offering) = &mut desired.deployments[0] else { unreachable!() };
    offering.need_offering_id = Some("off_aaaaaaaaaa".into());
    let generation = bench.wanted.generation;
    if matches!(beside, Beside::Claimant | Beside::Dropped) {
        let version = if beside == Beside::Dropped { dropped_deployment() } else { claimant_deployment() };
        let claimant = Wanted { deployment: Some(version), ..bench.wanted.clone() };
        let Some(DesiredEnvironment::Present(mut claimant)) = claimant.desired().deployments.pop() else { unreachable!() };
        (claimant.environment_id, claimant.scale_to_zero) = (CLAIMANT.into(), None);
        desired.deployments.push(DesiredEnvironment::Present(claimant));
        desired.need_claims = Some(vec![DesiredNeedClaim::Present(PresentNeedClaim {
            need_claim_id: "clm_a0000000".into(),
            generation,
            attempt: 0,
            offering_environment_id: ENVIRONMENT.into(),
            claimant_environment_id: CLAIMANT.into(),
            need: ClaimedNeed {
                path: "queue".into(),
                version: None,
                features: Vec::new(),
                parameters: serde_json::Map::new(),
            },
        })]);
    }
    if beside == Beside::Gone {
        let gone = AbsentEnvironment {
            environment_id: CLAIMANT.into(),
            generation,
            purge: false,
            moved_to_target_id: None,
        };
        desired.deployments.push(DesiredEnvironment::Absent(gone));
    }
    let changed = running.holdings.take(&desired).await.unwrap();
    running.tasks.run_until(async { running.machine.apply(&changed) }).await;
}

pub fn claimant_deployment() -> Deployment {
    let mut deployment = deployment("c", false);
    let digest = CLAIMANT_CLOSURE.to_owned();
    deployment.closure = ClosureReference { key: digest.clone(), digest, bytes: 1, missing: false };
    deployment.need_claim_ids = Some([("queue".to_owned(), "clm_a0000000".to_owned())].into());
    deployment
}

/// The claimant's next version: its need is gone, and it takes another from an offering on another target.
pub fn dropped_deployment() -> Deployment {
    let mut dropped = claimant_deployment();
    dropped.id = deployment("d", false).id;
    dropped.need_claim_ids = Some([("cache".to_owned(), "clm_b0000000".to_owned())].into());
    dropped
}

pub fn offered(running: &Running) -> Option<OfferingView> {
    running.machine.offering(ENVIRONMENT)
}

/// The ranges that reach the offering, as the packet filter has them.
fn admitted(bench: &Bench) -> Vec<Subnet> {
    let filtered = bench.world.filtered.borrow();
    filtered.services.get(ENVIRONMENT).into_iter().flat_map(|service| service.claimants.clone()).collect()
}

pub fn claimant_serves(running: &Running) -> bool {
    running.machine.environment(CLAIMANT).is_some_and(|view| serves(&claimant_deployment(), 1)(&view))
}

fn range_of(bench: &Bench, environment: &str) -> Subnet {
    bench.world.networks.borrow()[environment]
}

#[test]
fn an_offering_s_address_stays_and_whoever_claims_from_it_is_let_there_before_it_starts_and_until_it_is_gone() {
    on_thread(|| async {
        let mut bench = offering_bench(203, Timing::default());
        let running = bench.start(Faults::default()).await;
        let (first, second) = (provisioner("1"), provisioner("2"));
        ask(&mut bench, &running, Beside::Nothing, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "called", |_| offered(&running).is_some_and(|view| view.provisioner.is_ok())).await;
        let view = offered(&running).unwrap();
        let addresses = view.addresses.unwrap();
        let range = range_of(&bench, ENVIRONMENT);
        assert_eq!(view.deployment_id, first.id);
        assert_eq!(view.provisioner.unwrap(), SocketAddr::new(range.slot(0).unwrap().into(), 8081), "at the instance");
        assert_eq!(addresses.keys().collect::<Vec<_>>(), ["http"], "the provisioner's port has none");
        assert_eq!((addresses["http"].host.as_str(), addresses["http"].port), (range.service().to_string().as_str(), 8080));
        assert_eq!(admitted(&bench), []);

        bench.log();
        ask(&mut bench, &running, Beside::Claimant, |_| {}).await;
        bench.until(&running, "the claimant", |_| claimant_serves(&running)).await;
        let of_claimant = range_of(&bench, CLAIMANT);
        assert_eq!(admitted(&bench), [of_claimant]);
        let log = bench.log();
        let at = |what: &str| log.iter().position(|line| line.contains(what)).unwrap_or_else(|| panic!("{what}: {log:?}"));
        assert!(at("for 0.32/27") < at(&format!("start {}", claimant_deployment().id)), "{log:?}");

        ask(&mut bench, &running, Beside::Claimant, |wanted| wanted.deployment = Some(second.clone())).await;
        bench.until(&running, "the second", serves(&second, 1)).await;
        let view = offered(&running).unwrap();
        assert_eq!((view.deployment_id, view.addresses.as_ref()), (second.id.clone(), Some(&addresses)));

        // An agent that comes again finds it in force, and puts nothing in its place.
        drop(running);
        bench.log();
        let running = bench.start(Faults::default()).await;
        ask(&mut bench, &running, Beside::Claimant, |_| {}).await;
        bench.until(&running, "called again", |_| offered(&running).is_some_and(|view| view.provisioner.is_ok())).await;
        bench.until(&running, "the claimant again", |_| claimant_serves(&running)).await;
        assert_eq!((bench.log(), admitted(&bench)), (Vec::new(), vec![of_claimant]));

        ask(&mut bench, &running, Beside::Gone, |_| {}).await;
        // The network of one that is gone goes after it is let there no more, as the instances hold it to.
        bench.until(&running, "gone", |_| !bench.world.networks.borrow().contains_key(CLAIMANT)).await;
        assert_eq!(admitted(&bench), []);
    });
}

#[test]
fn a_sleeping_offering_is_started_by_a_call_of_its_provisioner_and_by_a_claimant_s_connection() {
    on_thread(|| async {
        let timing = Timing { idle_after: Duration::from_millis(200), look_every: Duration::from_millis(20) };
        let mut bench = offering_bench(204, timing);
        let running = bench.start(Faults::default()).await;
        let first = provisioner("1");
        ask(&mut bench, &running, Beside::Claimant, |wanted| {
            (wanted.deployment, wanted.scale_to_zero) = (Some(first.clone()), true);
        })
        .await;
        let asleep = |view: &EnvironmentView| view.scaled_to_zero == Some(true) && view.instances.is_empty();
        bench.until(&running, "asleep", asleep).await;
        assert!(offered(&running).unwrap().provisioner.unwrap_err().contains("asleep"));

        // It runs for as long as the call lasts, and sleeps again after it.
        let call = running.tasks.run_until(async { running.machine.calling(ENVIRONMENT) }).await;
        bench.until(&running, "awake", |_| offered(&running).is_some_and(|view| view.provisioner.is_ok())).await;
        let looks = bench.world.looks.get();
        bench.until(&running, "looked at", |_| bench.world.looks.get() > looks + 40).await;
        assert!(bench.world.running().contains(&first.id));
        drop(call);
        bench.until(&running, "asleep again", asleep).await;

        // Its claimants are led to the agent at the machine's address in its own range.
        let claimed = bench.world.filtered.borrow().services[ENVIRONMENT].claimed[&8080].clone();
        let [at] = claimed.to[..] else { panic!("{claimed:?}") };
        assert_eq!((*at.ip(), claimed.activator), (range_of(&bench, ENVIRONMENT).gateway(), Some(at)));
        let service = bench.world.filtered.borrow().services[ENVIRONMENT].address;
        *bench.world.opened.borrow_mut().entry((service, 8080, Whose::Claimants)).or_default() += 1;
        let answered = async {
            let mut visitor = TcpStream::connect(at).await.unwrap();
            let mut said = vec![0; first.id.len()];
            tokio::time::timeout(Duration::from_secs(15), visitor.read_exact(&mut said)).await.unwrap().unwrap();
            String::from_utf8(said).unwrap()
        };
        assert_eq!(running.tasks.run_until(answered).await, first.id);
        bench.until(&running, "led to its instance", |_| {
            bench.world.filtered.borrow().services[ENVIRONMENT].claimed[&8080].to == [
                SocketAddrV4::new(range_of(&bench, ENVIRONMENT).slot(0).unwrap(), 8080),
            ]
        })
        .await;
    });
}

#[test]
fn a_public_address_of_the_provisioner_s_port_fails_the_deployment_before_anything_of_it_runs() {
    on_thread(|| async {
        let mut bench = offering_bench(205, Timing::default());
        let running = bench.start(Faults::default()).await;
        ask(&mut bench, &running, Beside::Nothing, |wanted| {
            (wanted.deployment, wanted.more_routes) = (Some(provisioner("1")), vec!["api".into()]);
        })
        .await;
        let view = bench.until(&running, "refused", failed("routing_unavailable")).await;
        assert!(view.deployment.unwrap().outcome.unwrap().detail.unwrap().contains("never routed"));
        assert!(!bench.log().iter().any(|line| line.starts_with("start")));
    });
}

#[test]
fn a_contract_the_ledger_lacks_is_read_from_the_closure_and_never_taken_to_declare_no_provisioner() {
    on_thread(|| async {
        let mut bench = offering_bench(209, Timing::default());
        let contract = bench.state.path().join("ledger/contracts").join(format!("{}.json", &CLOSURE[7..]));
        let (lost, gone) = (contract.clone(), Rc::new(Cell::new(false)));
        let goes = Rc::clone(&gone);
        // Between the closure's fetch and what reads its contract.
        let running = bench
            .start(Faults::at(move |point| {
                if point == "closure.fetched" && lost.exists() {
                    std::fs::remove_file(&lost).unwrap();
                    goes.set(true);
                }
                false
            }))
            .await;
        ask(&mut bench, &running, Beside::Nothing, |wanted| {
            (wanted.deployment, wanted.more_routes) = (Some(provisioner("1")), vec!["api".into()]);
        })
        .await;
        bench.until(&running, "refused", failed("routing_unavailable")).await;
        assert!(gone.get() && contract.exists(), "kept again");
    });
}

/// Waits for a collection that begins from here on, asking again for as long as none does: one that finds something
/// being fetched ends before it gets there.
async fn another_collection(bench: &mut Bench, running: &Running) {
    let before = bench.world.collections.get();
    for _ in 0..500 {
        if bench.world.collections.get() > before {
            return;
        }
        ask(bench, running, Beside::Nothing, |_| {}).await;
        running.tasks.run_until(tokio::time::sleep(Duration::from_millis(20))).await;
    }
    panic!("no other collection");
}

#[test]
fn a_contract_fetched_while_a_collection_is_under_way_is_not_collected() {
    on_thread(|| async {
        let mut bench = offering_bench(210, Timing::default());
        let running = bench.start(Faults::default()).await;
        let first = provisioner("1");
        ask(&mut bench, &running, Beside::Nothing, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "the first", serves(&first, 1)).await;

        bench.world.collection_held.send_replace(true);
        another_collection(&mut bench, &running).await;
        // A version of another closure comes while it is under way.
        let digest = format!("sha256:{}", "d".repeat(64));
        write_closure(&bench, &digest, r#"[{"name":"http","transport":"tcp","exposure":"network"}]"#);
        let mut second = deployment("2", false);
        second.closure = ClosureReference { key: digest.clone(), digest: digest.clone(), bytes: 1, missing: false };
        ask(&mut bench, &running, Beside::Nothing, |wanted| wanted.deployment = Some(second.clone())).await;
        bench.until(&running, "the second", serves(&second, 1)).await;

        // The one held is over once another comes.
        bench.world.collection_held.send_replace(false);
        another_collection(&mut bench, &running).await;
        assert!(!bench.world.uncontracted.borrow().contains(&digest[7..].to_owned()));
    });
}

#[test]
fn a_kill_while_a_claimant_is_let_to_an_offering_is_the_same_step_again() {
    on_thread(|| async {
        for (point, pool) in [("claimants.admitting", 206), ("claimants.admitted", 207)] {
            let mut bench = offering_bench(pool, Timing::default());
            let (armed, died) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
            let (arms, dies) = (Rc::clone(&armed), Rc::clone(&died));
            let faults = Faults::at(move |reached| {
                dies.set(dies.get() || (arms.get() && reached == point));
                // Killed, it reaches nothing further either.
                dies.get()
            });
            let running = bench.start(faults).await;
            let first = provisioner("1");
            ask(&mut bench, &running, Beside::Nothing, |wanted| wanted.deployment = Some(first.clone())).await;
            bench.until(&running, "the first", serves(&first, 1)).await;
            armed.set(true);
            ask(&mut bench, &running, Beside::Claimant, |_| {}).await;
            bench.until(&running, point, |_| died.get()).await;
            drop(running);

            let running = bench.start(Faults::default()).await;
            ask(&mut bench, &running, Beside::Claimant, |_| {}).await;
            bench.until(&running, "the claimant", |_| claimant_serves(&running)).await;
            assert_eq!(admitted(&bench), [range_of(&bench, CLAIMANT)], "{point}");
        }
    });
}
