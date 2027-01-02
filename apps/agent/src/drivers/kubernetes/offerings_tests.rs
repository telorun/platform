//! Need offerings and namespace access in a cluster against `FakeCluster`: who the policies admit, what an environment
//! is given of its namespace, and when. No Node twin.

use serde_json::{json, Value};
use telo_agent_protocol::{
    AbsentNeedClaim, ApplicationPort, ClaimedNeed, ClosureReference, Deployment, DeploymentProgress, Desired, DesiredEnvironment,
    DesiredNeedClaim, PortProtocol, PresentEnvironment, PresentNeedClaim, VolumeAccess, VolumeMount,
};
use telorun_provisioner_protocol::Address;
use tokio::task::LocalSet;

use super::api::Resource;
use super::driver::{Kubernetes, Parts};
use super::driver_tests::{
    agent, agent_objects, agent_of, closure_declaring, closure_needing, deployment, desired, healthy, parts, running, take,
    tear_down, until, view, volume, world, World, APPLICATIONS, ENVIRONMENT, OWN, RELAY, ROLE, VOLUME,
};
use super::environments::{pod_failure, ClusterRun};
use super::places::stage_namespace;
use super::preparation::tests::AGENT_IMAGE;
use super::scale_to_zero_tests::{
    activating as activating_parts, agent as activating, connect, held_at, instances, item_with, pods_come_up, slice, sleeps, workload, Loopback,
};
use super::settings::Settings;
use super::secret_store::pointer_name;
use crate::driver::{Context, Driver, Offerings};
use crate::machine::run::{network_ports, Version, PROVISIONER_PROTOCOL};

const FIRST: &str = "dpl_aaaaaaaaaa";
const SECOND: &str = "dpl_bbbbbbbbbb";
pub(super) const CLAIMANT: &str = "env_cccccccccc";
pub(super) const CLAIMANT_NAMESPACE: &str = "telo-app-web-k2";
const CLAIM: &str = "clm_a0000000";
pub(super) const PROJECT: &str = "prj_platform1";

pub(super) fn port(name: &str, number: u16, protocol: PortProtocol) -> ApplicationPort {
    ApplicationPort { name: name.into(), port: number, protocol }
}

pub(super) fn declared(name: &str, transport: &str, protocol: Option<&str>) -> Value {
    json!({ "name": name, "transport": transport, "exposure": "network", "protocol": protocol })
}

/// A provisioner with a queue at `queues` and its metrics over UDP.
fn queue(world: &World, id: &str, number: &str, queues: u16) -> Deployment {
    let ports = [declared("api", "tcp", Some(PROVISIONER_PROTOCOL)), declared("queues", "tcp", None), declared("metrics", "udp", None)];
    let (bytes, closure) = closure_declaring(number, &json!({ "ports": ports }));
    world.serves([(bytes, closure.clone())]);
    let ports = vec![port("api", 8099, PortProtocol::Tcp), port("queues", queues, PortProtocol::Tcp), port("metrics", 8125, PortProtocol::Udp)];
    Deployment { ports, main_port: None, ..deployment(id, &closure) }
}

/// A version that has the values of its need from the claim.
fn claiming(deployment: Deployment) -> Deployment {
    let claims = [("queue".to_owned(), CLAIM.to_owned())];
    Deployment { need_claim_ids: Some(claims.into()), ..deployment }
}

pub(super) fn environment(desired: &mut Desired) -> &mut PresentEnvironment {
    match &mut desired.deployments[0] {
        DesiredEnvironment::Present(item) => item,
        DesiredEnvironment::Absent(_) => panic!("it is there"),
    }
}

/// An offering's environment as its item is.
fn offering(generation: u64, deployment: &Deployment) -> Desired {
    let mut desired = desired(generation, Some(deployment.clone()), false);
    let item = environment(&mut desired);
    (item.need_offering_id, item.routes) = (Some("off_aaaaaaaaaa".into()), Vec::new());
    desired
}

/// The same, with the environment that claims from it and its claim.
pub(super) fn claimed(generation: u64, deployment: &Deployment, claimant: &Deployment, claim: DesiredNeedClaim) -> Desired {
    let mut desired = offering(generation, deployment);
    let mut item = environment(&mut desired).clone();
    (item.environment_id, item.names.label) = (CLAIMANT.into(), "web-k2".into());
    (item.need_offering_id, item.deployment) = (None, Some(claimant.clone()));
    desired.deployments.push(DesiredEnvironment::Present(item));
    desired.need_claims = Some(vec![claim]);
    desired
}

pub(super) fn claim() -> DesiredNeedClaim {
    DesiredNeedClaim::Present(PresentNeedClaim {
        need_claim_id: CLAIM.into(),
        generation: 1,
        attempt: 0,
        offering_environment_id: ENVIRONMENT.into(),
        claimant_environment_id: CLAIMANT.into(),
        need: ClaimedNeed { path: "queue".into(), version: None, features: Vec::new(), parameters: serde_json::Map::new() },
    })
}

fn policy(world: &World, namespace: &str, name: &str) -> Value {
    let policy = world.fake.object(&Resource::network_policies(), Some(namespace), name);
    policy.map_or(Value::Null, |policy| policy["spec"].clone())
}

fn namespace(name: &str) -> Value {
    json!({ "namespaceSelector": { "matchLabels": { "kubernetes.io/metadata.name": name } } })
}

pub(super) fn deployed(driver: &Kubernetes, id: &str) -> bool {
    driver.environment(id).and_then(|view| view.deployment).is_some_and(|last| last.status == DeploymentProgress::Healthy)
}

#[tokio::test]
async fn claimants_alone_reach_an_offering_at_addresses_that_stay_and_are_admitted_before_they_start() {
    let world = world(true).await;
    pods_come_up(&world, Loopback(41), |_| running(true));
    LocalSet::new()
        .run_until(async {
            let fake = &world.fake;
            let first = queue(&world, FIRST, "1.0.0", 5672);
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            let mut unregistered = offering(1, &first);
            environment(&mut unregistered).need_offering_id = None;
            take(&driver, &context, &unregistered).await;
            until("the provisioner healthy", || healthy(&driver, FIRST)).await;
            assert_eq!(policy(&world, APPLICATIONS, "offering"), Value::Null);
            // Its offering is registered in place: no pod of it is another.
            let template = workload(&world)["spec"]["template"].clone();
            take(&driver, &context, &offering(2, &first)).await;
            until("its addresses", || driver.offering(ENVIRONMENT).is_some_and(|view| view.addresses.is_some())).await;
            until("its policy", || policy(&world, APPLICATIONS, "offering") != Value::Null).await;
            assert_eq!(workload(&world)["spec"]["template"], template);
            // Nobody claims yet: the agent alone reaches it, at the provisioner's port.
            let agent_only = policy(&world, APPLICATIONS, "offering");
            assert_eq!(agent_only["ingress"].as_array().unwrap().len(), 1);
            assert_eq!(agent_only["ingress"][0]["ports"], json!([{ "protocol": "TCP", "port": 8099 }]));
            assert_eq!(agent_only["ingress"][0]["from"][0]["podSelector"]["matchLabels"]["deploy.telo.run/role"], "agent");
            let entry = |name: &str, port: u16, protocol: &str| json!({ "name": name, "port": port, "targetPort": port, "protocol": protocol });
            let service = || fake.object(&Resource::services(), Some(APPLICATIONS), "app").unwrap()["spec"]["ports"].clone();
            assert_eq!(service(), json!([entry("p5672", 5672, "TCP"), entry("p8125-udp", 8125, "UDP")]));
            let host = format!("app.{APPLICATIONS}.svc");
            let at = |port| Address { host: host.clone(), port };
            let addresses = [("metrics".to_owned(), at(8125)), ("queues".to_owned(), at(5672))];
            let stands = driver.offering(ENVIRONMENT).unwrap();
            assert_eq!(stands.addresses, Some(addresses.clone().into()));
            assert_eq!(stands.provisioner, Ok(format!("{}:8099", Loopback(41).pod(FIRST)).parse().unwrap()));

            // It claims and rolls out at once; while the offering's environment cannot look, nothing of it is made.
            let (bytes, closure) = closure_declaring("2.0.0", &json!({}));
            world.serves([(bytes, closure.clone())]);
            let claimant = claiming(Deployment { ports: Vec::new(), main_port: None, ..deployment("dpl_cccccccccc", &closure) });
            let held = fake.hold_reads(&pointer_name("environments", ENVIRONMENT));
            take(&driver, &context, &claimed(3, &first, &claimant, claim())).await;
            held.answered().await;
            until("the claimant looked", || driver.environment(CLAIMANT).is_some_and(|view| view.deployment.is_some())).await;
            assert!(fake.object(&Resource::deployments(), Some(CLAIMANT_NAMESPACE), "app").is_none());
            fake.clear_writes();
            held.release();
            until("the claimant healthy", || deployed(&driver, CLAIMANT)).await;
            let written = fake.writes();
            let of = |path: String| written.iter().position(|write| *write == path).unwrap();
            let admitted = of(format!("PATCH /apis/networking.k8s.io/v1/namespaces/{APPLICATIONS}/networkpolicies/offering"));
            assert!(admitted < of(format!("PATCH /apis/apps/v1/namespaces/{CLAIMANT_NAMESPACE}/deployments/app")));
            let mut admitting = agent_only.clone();
            admitting["ingress"].as_array_mut().unwrap().push(json!({
                "from": [namespace(CLAIMANT_NAMESPACE)],
                "ports": [{ "protocol": "TCP", "port": 5672 }, { "protocol": "UDP", "port": 8125 }],
            }));
            assert_eq!(policy(&world, APPLICATIONS, "offering"), admitting);
            let egress = policy(&world, CLAIMANT_NAMESPACE, "egress")["egress"].clone();
            assert_eq!(egress.as_array().unwrap()[3..], [json!({ "to": [namespace(APPLICATIONS)] })]);

            // Another version listens elsewhere, and is reached where the first was.
            let second = queue(&world, SECOND, "1.1.0", 5673);
            take(&driver, &context, &claimed(4, &second, &claimant, claim())).await;
            until("the next provisioner healthy", || healthy(&driver, SECOND)).await;
            assert_eq!(driver.offering(ENVIRONMENT).unwrap().addresses, Some(addresses.into()));
            assert_eq!(service()[0], json!({ "name": "p5672", "port": 5672, "targetPort": 5673, "protocol": "TCP" }));

            // Its claim gone, it reaches nothing of the offering's.
            let absent = AbsentNeedClaim { need_claim_id: CLAIM.into(), generation: 2, offering_environment_id: ENVIRONMENT.into() };
            take(&driver, &context, &claimed(5, &second, &claimant, DesiredNeedClaim::Absent(absent))).await;
            until("the claimant admitted no more", || policy(&world, APPLICATIONS, "offering") == agent_only).await;
            until("the way out gone", || policy(&world, CLAIMANT_NAMESPACE, "egress")["egress"].as_array().unwrap().len() == 3).await;
        })
        .await;
}

#[tokio::test]
async fn an_offering_only_the_agent_calls_sleeps_and_is_started_by_its_call_and_one_claimants_reach_stays_awake() {
    let world = world(true).await;
    let loopback = Loopback(42);
    pods_come_up(&world, loopback, |_| running(true));
    let version = |id: &str, number: &str, protocol: Option<&str>| {
        let (bytes, closure) = closure_declaring(number, &json!({ "ports": [declared("http", "tcp", protocol)] }));
        world.serves([(bytes, closure.clone())]);
        deployment(id, &closure)
    };
    let provisioner = version(FIRST, "1.0.0", Some(PROVISIONER_PROTOCOL));
    let reached = version(SECOND, "1.1.0", None);
    let item = |generation, deployment: &Deployment, offered: bool| {
        item_with(generation, deployment, |item| {
            (item.scale_to_zero, item.routes) = (Some(true), Vec::new());
            item.need_offering_id = offered.then(|| "off_aaaaaaaaaa".into());
        })
    };
    LocalSet::new()
        .run_until(async {
            let (quiet, other) = (instances(loopback, FIRST).await, instances(loopback, SECOND).await);
            (quiet.idle.set(1000), other.idle.set(1000));
            let (driver, context) = activating(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            take(&driver, &context, &item(1, &provisioner, true)).await;
            until("it sleeps", || healthy(&driver, FIRST) && sleeps(&driver)).await;
            let why = driver.offering(ENVIRONMENT).unwrap().provisioner.unwrap_err();
            assert_eq!(why, "The offering's app is asleep, and is started for this.");
            let calling = driver.calling(ENVIRONMENT);
            until("an instance to call", || driver.offering(ENVIRONMENT).unwrap().provisioner.is_ok()).await;
            until("it is awake", || !sleeps(&driver)).await;
            drop(calling);
            until("it sleeps again", || sleeps(&driver)).await;

            // A version with a port others may reach sleeps too, until claimants are to: this chart leads them to no activator.
            take(&driver, &context, &item(2, &reached, false)).await;
            until("the next version sleeps", || healthy(&driver, SECOND) && sleeps(&driver)).await;
            take(&driver, &context, &item(3, &reached, true)).await;
            until("it is awake", || !sleeps(&driver) && workload(&world)["spec"]["replicas"] == 1).await;
        })
        .await;
}

/// What an agent whose chart lets it admit claimants to its activator is opened with.
pub(super) async fn leading(world: &World, loopback: Loopback) -> Parts {
    let mut parts = activating_parts(world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
    parts.settings = Settings { claimant_port_range: Some(10_000..=19_999), ..parts.settings };
    parts
}

/// An offering that scales to zero, with what claims from it where `claimant` does.
fn sleeping(generation: u64, deployment: &Deployment, claimant: Option<&Deployment>) -> Desired {
    let mut desired = match claimant {
        Some(claimant) => claimed(generation, deployment, claimant, claim()),
        None => offering(generation, deployment),
    };
    (environment(&mut desired).scale_to_zero, environment(&mut desired).replicas) = (Some(true), 1);
    desired
}

/// A version of an offering reached at its port `http`, beside its provisioner's, and one of an environment that claims.
fn offered_and_claimant(world: &World) -> (Deployment, Deployment) {
    let ports = [declared("api", "tcp", Some(PROVISIONER_PROTOCOL)), declared("http", "tcp", None)];
    let (bytes, closure) = closure_declaring("1.0.0", &json!({ "ports": ports }));
    world.serves([(bytes, closure.clone())]);
    let ports = vec![port("api", 8099, PortProtocol::Tcp), port("http", 8080, PortProtocol::Tcp)];
    (Deployment { ports, main_port: None, ..deployment(FIRST, &closure) }, claimant_of(world))
}

/// A version of an environment that claims.
pub(super) fn claimant_of(world: &World) -> Deployment {
    let (bytes, closure) = closure_declaring("2.0.0", &json!({}));
    world.serves([(bytes, closure.clone())]);
    claiming(Deployment { ports: Vec::new(), main_port: None, ..deployment("dpl_cccccccccc", &closure) })
}

/// The one policy the agent wrote in its own namespace.
fn to_activator(world: &World) -> Option<Value> {
    let names = world.fake.names(&Resource::network_policies(), Some(OWN));
    assert!(names.len() <= 1, "{names:?}");
    world.fake.object(&Resource::network_policies(), Some(OWN), names.first()?)
}

#[tokio::test]
async fn a_claimant_s_connection_starts_what_sleeps_by_a_policy_that_is_there_before_it_and_until_nobody_claims() {
    let world = world(true).await;
    let loopback = Loopback(43);
    pods_come_up(&world, loopback, |_| running(true));
    let (offered, claimant) = offered_and_claimant(&world);
    let local = LocalSet::new();
    local
        .run_until(async {
            let fake = &world.fake;
            instances(loopback, FIRST).await.idle.set(1000);
            let (driver, context) = agent_of(&world, leading(&world, loopback).await).await;
            take(&driver, &context, &sleeping(1, &offered, None)).await;
            until("it sleeps", || healthy(&driver, FIRST) && sleeps(&driver)).await;
            assert_eq!(to_activator(&world), None);
            // Its provisioner's port is listened for by nobody.
            let ports = slice(&world).unwrap()["ports"].as_array().unwrap().len();
            assert_eq!((ports, (10_000..=19_999).contains(&held_at(&world).port())), (1, true));

            fake.clear_writes();
            take(&driver, &context, &sleeping(2, &offered, Some(&claimant))).await;
            until("the claimant healthy", || deployed(&driver, CLAIMANT)).await;
            let admits = to_activator(&world).unwrap();
            let name = admits["metadata"]["name"].as_str().unwrap().to_owned();
            assert_eq!(format!("{}.internal", name.strip_prefix("acme-").unwrap()), crate::machine::claim_relay::host_name(ENVIRONMENT));
            let owner = |world: &World| to_activator(world).unwrap()["metadata"]["ownerReferences"].clone();
            let service = || fake.object(&Resource::services(), Some(OWN), RELAY).unwrap()["metadata"]["uid"].clone();
            assert_eq!(owner(&world), json!([{ "apiVersion": "v1", "kind": "Service", "name": RELAY, "uid": service() }]));
            assert_eq!(
                admits["spec"],
                json!({
                    "podSelector": { "matchLabels": { "deploy.telo.run/role": "agent", "deploy.telo.run/install": "acme" } },
                    "policyTypes": ["Ingress"],
                    "ingress": [{
                        "from": [{ "namespaceSelector": { "matchLabels": {
                            "kubernetes.io/metadata.name": CLAIMANT_NAMESPACE, "deploy.telo.run/install": "acme",
                        } } }],
                        "ports": [{ "protocol": "TCP", "port": held_at(&world).port() }],
                    }],
                })
            );
            let egress = policy(&world, CLAIMANT_NAMESPACE, "egress")["egress"].clone();
            assert_eq!(egress[4]["to"][0]["podSelector"]["matchLabels"]["deploy.telo.run/role"], "agent");
            assert_eq!(
                egress[4]["ports"],
                json!([{ "protocol": "TCP", "port": 20000, "endPort": 29999 }, { "protocol": "TCP", "port": 10000, "endPort": 19999 }])
            );
            let written = fake.writes();
            let admitted = written.iter().position(|write| write.ends_with(&format!("/namespaces/{OWN}/networkpolicies/{name}"))).unwrap();
            let started = written.iter().position(|write| write.ends_with(&format!("/namespaces/{CLAIMANT_NAMESPACE}/deployments/app")));
            assert!(admitted < started.unwrap());

            // Woken by who claims, and asleep again: no policy is written for either.
            fake.clear_writes();
            assert_eq!(connect(held_at(&world)).await, FIRST);
            until("it is awake", || !sleeps(&driver) && slice(&world).is_none()).await;
            until("it sleeps again", || sleeps(&driver) && slice(&world).is_some()).await;
            assert!(!fake.writes().iter().any(|write| write.contains("/networkpolicies/")), "{:?}", fake.writes());

            // The chart was installed again: the policy is the new Service's.
            fake.edit(&Resource::services(), Some(OWN), RELAY, |service| service["metadata"]["uid"] = json!("uid-anew"));
            driver.reconcile();
            until("owned by the Service there is", || owner(&world)[0]["uid"] == "uid-anew").await;

            // Routed as well, the port is one of the routing layer's, and its claimants follow it there.
            let mut routed = sleeping(3, &offered, Some(&claimant));
            environment(&mut routed).routes = match &desired(1, None, false).deployments[0] {
                DesiredEnvironment::Present(item) => item.routes.clone(),
                DesiredEnvironment::Absent(_) => Vec::new(),
            };
            take(&driver, &context, &routed).await;
            until("led as a routed port is", || (20_000..=29_999).contains(&held_at(&world).port())).await;
            until("admitted there", || to_activator(&world).unwrap()["spec"]["ingress"][0]["ports"][0]["port"] == held_at(&world).port()).await;

            // Nobody claims: it goes.
            let absent = AbsentNeedClaim { need_claim_id: CLAIM.into(), generation: 2, offering_environment_id: ENVIRONMENT.into() };
            let mut unclaimed = sleeping(4, &offered, Some(&claimant));
            unclaimed.need_claims = Some(vec![DesiredNeedClaim::Absent(absent)]);
            take(&driver, &context, &unclaimed).await;
            until("nobody admitted", || to_activator(&world).is_none()).await;
            let mut again = sleeping(5, &offered, Some(&claimant));
            let DesiredNeedClaim::Present(claim) = &mut again.need_claims.as_mut().unwrap()[0] else { panic!("it claims") };
            claim.generation = 3;
            take(&driver, &context, &again).await;
            until("the claimant admitted again", || to_activator(&world).is_some()).await;
        })
        .await;
    drop(local);
    // A teardown leaves none of it where the chart stays.
    LocalSet::new()
        .run_until(async {
            let driver = Kubernetes::new(leading(&world, loopback).await);
            driver.teardown(false).await.unwrap();
            assert_eq!(to_activator(&world), None);
        })
        .await;
}

#[tokio::test]
async fn an_offering_and_its_claimant_are_led_to_each_other_by_their_pods_where_they_are_in_a_stage_s_namespace() {
    const STAGE: &str = "stg_aaaaaaaaaa";
    for (loopback, offering_shares, claimant_shares) in [(Loopback(46), true, true), (Loopback(47), true, false), (Loopback(48), false, true)] {
        let world = world(true).await;
        pods_come_up(&world, loopback, |_| running(true));
        let (offered, claimant) = offered_and_claimant(&world);
        LocalSet::new()
            .run_until(async {
                let fake = &world.fake;
                instances(loopback, FIRST).await.idle.set(1000);
                let mut parts = leading(&world, loopback).await;
                parts.settings.stage_namespaces = true;
                let (driver, context) = agent_of(&world, parts).await;
                let mut both = sleeping(1, &offered, Some(&claimant));
                let mut stage = String::new();
                for (item, shares) in both.deployments.iter_mut().zip([offering_shares, claimant_shares]) {
                    let DesiredEnvironment::Present(item) = item else { panic!("it is there") };
                    item.stage_id = shares.then(|| STAGE.to_owned());
                    stage = stage_namespace(&Settings::default(), &item.names.project, &item.names.stage, STAGE);
                }
                take(&driver, &context, &both).await;
                until("the claimant healthy and the offering asleep", || deployed(&driver, CLAIMANT) && sleeps(&driver)).await;

                // One in a namespace of its own is named by that alone, as before stages had any.
                let named = |label: &str, shares: bool| match shares {
                    true => (stage.clone(), format!("app-{label}"), format!("app-{label}-")),
                    false => (format!("telo-app-{label}"), "app".to_owned(), String::new()),
                };
                let peer = |label: &str, shares: bool, install: bool| {
                    let mut peer = namespace(&named(label, shares).0);
                    if install {
                        peer["namespaceSelector"]["matchLabels"]["deploy.telo.run/install"] = json!("acme");
                    }
                    if shares {
                        peer["podSelector"] = json!({ "matchLabels": { "deploy.telo.run/workload": "app", "deploy.telo.run/app-label": label } });
                    }
                    peer
                };
                let (at, app, prefix) = named("shop-x7", offering_shares);
                let admits = policy(&world, &at, &format!("{prefix}offering"));
                assert_eq!(admits["ingress"][1]["from"], json!([peer("web-k2", claimant_shares, false)]));
                let (claims, _, its) = named("web-k2", claimant_shares);
                assert_eq!(policy(&world, &claims, &format!("{its}egress"))["egress"][3], json!({ "to": [peer("shop-x7", offering_shares, false)] }));
                assert_eq!(to_activator(&world).unwrap()["spec"]["ingress"][0]["from"], json!([peer("web-k2", claimant_shares, true)]));
                let addresses = driver.offering(ENVIRONMENT).unwrap().addresses.unwrap();
                assert_eq!(addresses["http"], Address { host: format!("{app}.{at}.svc"), port: 8080 });

                // Its connection starts it, by the slice beside its own Service.
                let slice = || fake.object(&Resource::endpoint_slices(), Some(&at), &format!("{app}-activator"));
                let leads = slice().unwrap();
                assert_eq!(leads["metadata"]["labels"]["kubernetes.io/service-name"], *app);
                let port = leads["ports"][0]["port"].as_u64().unwrap();
                assert_eq!(connect(format!("{}:{port}", loopback.agent()).parse().unwrap()).await, FIRST);
                until("it is awake", || !sleeps(&driver) && slice().is_none()).await;
            })
            .await;
    }
}

#[tokio::test]
async fn an_offering_whose_claimants_cannot_be_admitted_to_the_activator_runs_on_and_who_claims_anew_waits() {
    let world = world(true).await;
    let loopback = Loopback(44);
    pods_come_up(&world, loopback, |_| running(true));
    let (offered, claimant) = offered_and_claimant(&world);
    LocalSet::new()
        .run_until(async {
            let offers = instances(loopback, FIRST).await;
            let (driver, context) = agent_of(&world, leading(&world, loopback).await).await;
            take(&driver, &context, &sleeping(1, &offered, None)).await;
            until("the offering healthy", || healthy(&driver, FIRST)).await;
            world.fake.refuse_writes("networkpolicies", OWN);
            take(&driver, &context, &sleeping(2, &offered, Some(&claimant))).await;
            until("the claimant looked", || driver.environment(CLAIMANT).is_some_and(|view| view.deployment.is_some())).await;
            offers.idle.set(1000);
            let asked = offers.asked();
            until("it is found quiet again and again", || offers.asked() > asked + 12).await;
            assert!(!sleeps(&driver) && slice(&world).is_none() && workload(&world)["spec"]["replicas"] == 1);
            assert!(world.fake.object(&Resource::deployments(), Some(CLAIMANT_NAMESPACE), "app").is_none());
            world.fake.allow();
            driver.reconcile();
            until("the claimant healthy", || deployed(&driver, CLAIMANT)).await;
            until("it sleeps", || sleeps(&driver)).await;
        })
        .await;
}

#[tokio::test]
async fn an_offering_that_never_admits_holds_back_a_version_that_claims_from_it_and_no_other() {
    let world = world(true).await;
    let loopback = Loopback(45);
    pods_come_up(&world, loopback, |_| running(true));
    let (offered, claimant) = offered_and_claimant(&world);
    let (bytes, closure) = closure_declaring("3.0.0", &json!({}));
    world.serves([(bytes, closure.clone())]);
    // Its need is gone, and it takes another from an offering on another target, which this agent holds no item of.
    let dropped = Deployment {
        need_claim_ids: Some([("cache".to_owned(), "clm_b0000000".to_owned())].into()),
        ports: Vec::new(),
        main_port: None,
        ..deployment("dpl_dddddddddd", &closure)
    };
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            take(&driver, &context, &offering(1, &offered)).await;
            until("the offering healthy", || healthy(&driver, FIRST)).await;
            world.fake.refuse_writes("networkpolicies", APPLICATIONS);
            take(&driver, &context, &claimed(2, &offered, &claimant, claim())).await;
            until("the claimant looked", || driver.environment(CLAIMANT).is_some_and(|view| view.deployment.is_some())).await;
            assert!(world.fake.object(&Resource::deployments(), Some(CLAIMANT_NAMESPACE), "app").is_none());

            // Its claim is still there, detached.
            take(&driver, &context, &claimed(3, &offered, &dropped, claim())).await;
            until("the version without the need healthy", || {
                driver.environment(CLAIMANT).and_then(|view| view.deployment).is_some_and(|last| {
                    last.deployment_id == dropped.id && last.status == DeploymentProgress::Healthy
                })
            })
            .await;
        })
        .await;
}

/// The module of the need the driver supplies, as released telo writes it in a closure.
const ACCESS_MODULE: &str =
    "./../cache/manifests/oci/ghcr.io/telorun/kubernetes/sha256-04232c9503eeaf28c5d24db378e7c1d8551bfaf2ce8df357cfefc7f7395fe084";

pub(super) fn access(rules: Value) -> Value {
    json!({
        "path": "access",
        "type": { "module": ACCESS_MODULE, "name": "NamespaceAccess" },
        "parameters": { "rules": rules },
        "fields": {
            "server": { "env": "ACCESS_SERVER" }, "namespace": { "env": "ACCESS_NAMESPACE" },
            "caCertificate": { "env": "ACCESS_CA" }, "tokenFile": { "env": "ACCESS_TOKEN_FILE" },
        },
    })
}

pub(super) fn rule(resource: &str) -> Value {
    json!({ "apiGroups": ["acme.example"], "resources": [resource], "verbs": ["get", "create", "patch", "delete"] })
}

fn needing(world: &World, number: &str, needs: Value) -> ClosureReference {
    let (bytes, closure) = closure_needing(number, &json!({}), &json!({ "needs": needs }));
    world.serves([(bytes, closure.clone())]);
    closure
}

/// The API server's endpoints, as it keeps them itself.
pub(super) fn api_server_answers(world: &World) {
    let slice = json!({ "metadata": { "name": "kubernetes" }, "ports": [{ "name": "https", "port": 6443, "protocol": "TCP" }] });
    world.fake.put(&Resource::endpoint_slices(), Some("default"), slice);
}

/// Lists the projects given namespace access, as an answer with other settings and no other item does.
pub(super) fn allow(driver: &Kubernetes, context: &Context, projects: &[&str]) {
    let values = json!({ "namespaceAccess": { "allowedProjectIds": projects } });
    let mut settings = desired(1, None, false).settings;
    settings.values = values.as_object().unwrap().clone();
    *context.settings.borrow_mut() = Some(settings);
    driver.apply(&crate::holdings::Changed::default());
}

fn of_project(generation: u64, deployment: &Deployment) -> Desired {
    let mut desired = desired(generation, Some(deployment.clone()), false);
    environment(&mut desired).project_id = Some(PROJECT.into());
    desired
}

fn access_kinds() -> [Resource; 3] {
    [Resource::service_accounts(), Resource::roles(), Resource::role_bindings()]
}

#[tokio::test]
async fn an_environment_of_a_listed_project_acts_in_its_namespace_by_exactly_its_rules_and_only_while_it_is_listed() {
    let mut world = world(true).await;
    let lock = world.lock.take().unwrap();
    api_server_answers(&world);
    let asks = needing(&world, "1.0.0", json!([access(json!([rule("queues")]))]));
    let asks_not = needing(&world, "1.1.0", json!([]));
    let mut first = deployment(FIRST, &asks);
    first.mounts = vec![VolumeMount { volume_id: VOLUME.into(), at: "needs/data".into(), access: VolumeAccess::Shared }];
    let of = |generation, deployment: &Deployment| {
        let mut desired = of_project(generation, deployment);
        desired.volumes = vec![volume(VolumeAccess::Shared)];
        desired
    };
    let given = |world: &World| agent_objects(world, APPLICATIONS, &access_kinds());
    let all = ["ServiceAccount app", "Role app", "RoleBinding agent", "RoleBinding app"];
    let local = LocalSet::new();
    local
        .run_until(async {
            let fake = &world.fake;
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            assert_eq!(
                serde_json::to_value(driver.facts().supplied_needs).unwrap(),
                json!([{
                    "type": { "module": "oci://ghcr.io/telorun/kubernetes", "name": "NamespaceAccess" },
                    "label": "namespace access", "projectsSetting": "namespaceAccess.allowedProjectIds",
                }])
            );
            assert!(telo_agent_protocol::settings_schema(&driver.facts()).unwrap().is_some());
            allow(&driver, &context, &["prj_another01", PROJECT]);
            take(&driver, &context, &of(1, &first)).await;
            until("the version healthy", || healthy(&driver, FIRST)).await;

            assert_eq!(given(&world), all);
            let role = |kind: &Resource| fake.object(kind, Some(APPLICATIONS), "app").unwrap();
            assert_eq!(role(&Resource::roles())["rules"], json!([rule("queues")]));
            let binding = role(&Resource::role_bindings());
            assert_eq!(binding["roleRef"], json!({ "apiGroup": "rbac.authorization.k8s.io", "kind": "Role", "name": "app" }));
            assert_eq!(binding["subjects"], json!([{ "kind": "ServiceAccount", "name": "app", "namespace": APPLICATIONS }]));
            let template = workload(&world)["spec"]["template"].clone();
            let pod = &template["spec"];
            assert_eq!((&pod["serviceAccountName"], &pod["automountServiceAccountToken"]), (&json!("app"), &json!(false)));
            let container = &pod["containers"][0];
            let mount = container["volumeMounts"].as_array().unwrap().last().unwrap();
            let directory = mount["mountPath"].as_str().unwrap();
            assert_eq!(
                container["env"],
                json!([
                    { "name": "ACCESS_CA", "valueFrom": { "configMapKeyRef": { "name": "kube-root-ca.crt", "key": "ca.crt" } } },
                    { "name": "ACCESS_NAMESPACE", "value": APPLICATIONS },
                    { "name": "ACCESS_SERVER", "value": "https://kubernetes.default.svc" },
                    { "name": "ACCESS_TOKEN_FILE", "value": format!("{directory}/token") },
                ])
            );
            let token = pod["volumes"].as_array().unwrap().iter().find(|volume| volume["name"] == mount["name"]).unwrap();
            assert_eq!(token["projected"]["sources"][0]["serviceAccountToken"]["path"], "token");
            // No other container of the pod has it.
            let others = pod["initContainers"].as_array().unwrap();
            assert!(others.iter().all(|other| !other.to_string().contains(mount["name"].as_str().unwrap())));
            // What it makes there is reached from there, and reaches there and the API server.
            let api_server = json!({ "ports": [{ "protocol": "TCP", "port": 443 }, { "protocol": "TCP", "port": 6443 }] });
            let provisioned = policy(&world, APPLICATIONS, "provisioned");
            assert_eq!(
                provisioned,
                json!({
                    "podSelector": { "matchExpressions": [{ "key": "deploy.telo.run/machine", "operator": "DoesNotExist" }] },
                    "policyTypes": ["Ingress", "Egress"],
                    "ingress": [{ "from": [{ "podSelector": {} }] }],
                    "egress": [{ "to": [{ "podSelector": {} }] }, super::objects::dns(), api_server],
                })
            );
            assert_eq!(policy(&world, APPLICATIONS, "egress")["egress"][3], api_server);

            // Its project taken off the list, its rights go and nothing else; put back, they are there again.
            allow(&driver, &context, &["prj_another01"]);
            until("its rights gone", || given(&world) == [all[0], all[2]]).await;
            driver.reconcile();
            assert_eq!((&workload(&world)["spec"]["template"], &policy(&world, APPLICATIONS, "provisioned")), (&template, &provisioned));
            allow(&driver, &context, &[PROJECT]);
            until("its rights back", || given(&world) == all).await;
            assert_eq!(workload(&world)["spec"]["template"], template);

            // A version that does not ask runs as any other.
            let second = Deployment { closure: asks_not.clone(), ..deployment(SECOND, &asks_not) };
            take(&driver, &context, &of(2, &second)).await;
            until("the next version healthy", || healthy(&driver, SECOND)).await;
            until("nothing given", || given(&world) == [all[2]]).await;
            assert_eq!(policy(&world, APPLICATIONS, "provisioned"), Value::Null);
            let pod = workload(&world)["spec"]["template"]["spec"].clone();
            assert_eq!((&pod["serviceAccountName"], &pod["containers"][0]["env"]), (&Value::Null, &Value::Null));

            take(&driver, &context, &of(3, &Deployment { id: "dpl_cccccccccc".into(), ..first.clone() })).await;
            until("the first version again", || healthy(&driver, "dpl_cccccccccc") && given(&world) == all).await;
        })
        .await;
    // Its volume's namespace stays with the claim, and with what the agent reaches it by.
    drop(local);
    tear_down(&world, lock, false).await;
    assert_eq!(given(&world), ["RoleBinding agent"]);
}

#[tokio::test]
async fn an_unlisted_project_s_namespace_deleted_by_hand_is_made_again() {
    let world = world(true).await;
    api_server_answers(&world);
    // A telo that writes where the module is published.
    let mut published = access(json!([rule("queues")]));
    published["type"]["module"] = json!("oci://ghcr.io/telorun/kubernetes");
    let asks = needing(&world, "1.0.0", json!([published]));
    let version = deployment(FIRST, &asks);
    let before = LocalSet::new();
    before
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            allow(&driver, &context, &[PROJECT]);
            take(&driver, &context, &of_project(1, &version)).await;
            until("the version healthy", || healthy(&driver, FIRST)).await;
        })
        .await;
    drop(before);
    // Gone while no agent watched it, with everything in it: nothing is answered there without the agent's binding.
    world.fake.enforce_bindings(ROLE, &[OWN, "default"]);
    world.fake.remove(&Resource::namespaces(), None, APPLICATIONS);
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            allow(&driver, &context, &["prj_another01"]);
            take(&driver, &context, &of_project(1, &version)).await;
            until("the namespace again", || world.fake.object(&Resource::namespaces(), None, APPLICATIONS).is_some()).await;
        })
        .await;
}

/// How a deployment of a version whose needs report holds `need` fails, with its code and detail.
async fn failure(world: &World, driver: &Kubernetes, context: &Context, generation: u64, need: Value) -> (String, String) {
    let id = format!("dpl_{generation:0>10}");
    let version = deployment(&id, &needing(world, &format!("{generation}.0.0"), json!([need])));
    take(driver, context, &of_project(generation, &version)).await;
    until("the rollout ended", || {
        view(driver).deployment.is_some_and(|last| last.deployment_id == id && last.status == DeploymentProgress::Failed)
    })
    .await;
    let outcome = view(driver).deployment.unwrap().outcome.unwrap();
    (outcome.code, outcome.detail.unwrap())
}

#[tokio::test]
async fn a_version_that_cannot_be_given_the_access_it_needs_fails_saying_why() {
    let world = world(true).await;
    // A chart from before the access.
    world.fake.deny("escalate", "roles", None);
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            let need = || access(json!([rule("queues")]));
            allow(&driver, &context, &[PROJECT]);
            assert_eq!(driver.facts().supplied_needs, None);
            let before = "access (Kubernetes.NamespaceAccess): the agent's account lacks the rights namespace access takes: upgrade the agent's chart";
            assert_eq!(failure(&world, &driver, &context, 1, need()).await, ("inputs_missing".to_owned(), before.to_owned()));
            // Upgraded, the agent finds out by itself, and the slice the policy is made by is not there.
            world.fake.allow();
            driver.reconcile();
            until("it supplies the need", || driver.facts().supplied_needs.is_some()).await;
            let (code, detail) = failure(&world, &driver, &context, 2, need()).await;
            assert_eq!(code, "apply_failed");
            assert!(detail.starts_with("EndpointSlice kubernetes of default is not there"), "{detail}");
            api_server_answers(&world);
            // Its project is not listed.
            allow(&driver, &context, &["prj_another01"]);
            let unlisted = format!("access (Kubernetes.NamespaceAccess): this target does not allow namespace access for project {PROJECT}");
            assert_eq!(failure(&world, &driver, &context, 3, need()).await, ("inputs_missing".to_owned(), unlisted));
            // One that can do without runs without.
            let mut optional = need();
            optional["optional"] = json!(true);
            let version = deployment(FIRST, &needing(&world, "4.0.0", json!([optional])));
            take(&driver, &context, &of_project(4, &version)).await;
            until("the version healthy", || healthy(&driver, FIRST)).await;
            assert_eq!(workload(&world)["spec"]["template"]["spec"]["serviceAccountName"], Value::Null);
        })
        .await;
}

#[tokio::test]
async fn a_public_address_of_the_provisioners_port_fails_the_rollout() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, parts(&world, AGENT_IMAGE).await).await;
            let ports = json!({ "ports": [declared("http", "tcp", Some(PROVISIONER_PROTOCOL))] });
            let (bytes, closure) = closure_declaring("1.0.0", &ports);
            world.serves([(bytes, closure.clone())]);
            take(&driver, &context, &desired(1, Some(deployment(FIRST, &closure)), false)).await;
            until("the rollout refused", || view(&driver).deployment.is_some_and(|last| last.status == DeploymentProgress::Failed)).await;
            assert_eq!(view(&driver).deployment.unwrap().outcome.unwrap().code, "routing_unavailable");
            assert!(world.fake.object(&Resource::deployments(), Some(APPLICATIONS), "app").is_none());
        })
        .await;
}

#[test]
fn a_claimed_port_keeps_its_number_until_a_routed_port_has_to_be_there() {
    let inputs = json!({ "ports": [declared("queues", "tcp", None), declared("web", "tcp", None)] });
    let closure = ClosureReference { key: "k".into(), digest: "d".into(), bytes: 1, missing: false };
    let version = |id: &str, queues: u16, web: u16| {
        let ports = vec![port("queues", queues, PortProtocol::Tcp), port("web", web, PortProtocol::Tcp)];
        Version { deployment: Deployment { ports, ..deployment(id, &closure) }, since: 0 }
    };
    let mut desired = offering(1, &version(FIRST, 5672, 8080).deployment);
    let item = environment(&mut desired);
    let mut run = ClusterRun { serving: Some(version(FIRST, 5672, 8080)), ..ClusterRun::default() };
    for id in [FIRST, SECOND] {
        run.network_ports.insert(id.to_owned(), network_ports(inputs.as_object().unwrap()));
    }
    let at = |run: &ClusterRun| (run.claimed_ports["queues"].port, run.claimed_ports["web"].port);
    assert!(run.keep_claimed_ports(item));
    run.rolling = Some(version(SECOND, 5673, 5672));
    assert!(!run.keep_claimed_ports(item));
    assert_eq!(at(&run), (5672, 8080));
    // The routing layer leads to a port by its own number.
    item.routes = super::driver_tests::desired(1, None, false).deployments.into_iter().find_map(|item| match item {
        DesiredEnvironment::Present(item) => Some(item.routes),
        DesiredEnvironment::Absent(_) => None,
    })
    .unwrap();
    item.routes[0].port = "web".into();
    assert!(run.keep_claimed_ports(item));
    assert_eq!(at(&run), (5673, 8080));
    assert!(!run.keep_claimed_ports(item));
}

#[test]
fn a_pod_waits_for_the_authority_kubernetes_puts_in_a_new_namespace_and_for_nothing_else_missing() {
    let waiting = |missing: &str| {
        let waiting = json!({ "reason": "CreateContainerConfigError", "message": format!("configmap \"{missing}\" not found") });
        pod_failure(&json!({ "status": { "containerStatuses": [{ "name": "app", "state": { "waiting": waiting } }] } }))
    };
    assert_eq!(waiting("kube-root-ca.crt"), None);
    assert_eq!(waiting("another").unwrap().code, "instance_start_failed");
}
