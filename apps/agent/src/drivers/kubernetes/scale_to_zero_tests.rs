//! Scale to zero in a cluster against `FakeCluster`: the pods are addresses of loopback a test answers at as an
//! application and its sidecar, and what the agent wrote is read in the order it wrote it. No Node twin.

use std::cell::Cell;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{json, Value};
use telo_agent_protocol::{Deployment, DeploymentProgress, Desired, DesiredEnvironment, EnvironmentHealth, PresentEnvironment};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{spawn_local, LocalSet};
use tokio::time::{sleep, timeout};
use telo_agent_protocol::{LogEndCode, LogInstanceState, VolumeAccess, VolumeMount};

use super::api::Resource;
use super::driver::{Kubernetes, Parts};
use super::driver_tests::{
    agent_of, closure_declaring, deployment, desired, healthy, parts, running, take, until, view, world, writes, World,
    APPLICATIONS, ENVIRONMENT, KUBERNETES_SLICE, NEXT_IMAGE, OWN,
};
use super::environments::ClusterRun;
use super::objects::{ACTIVATOR_SLICE, DEPLOYMENT_ANNOTATION};
use super::preparation::tests::AGENT_IMAGE;
use super::settings::Settings;
use crate::driver::{Context, Driver, Output, OutputRequest};
use crate::ledger::Kind;
use crate::scale_to_zero::Timing;

const FIRST: &str = "dpl_aaaaaaaaaa";
const SECOND: &str = "dpl_bbbbbbbbbb";
/// Where an instance's sidecar answers, beside a health listener at 9180.
const STATUS_PORT: u16 = 9181;

/// One test's loopback: the agent's pod, and the pods of each version, at `127.<of>.0.<n>`.
#[derive(Clone, Copy)]
pub(super) struct Loopback(pub(super) u8);

impl Loopback {
    pub(super) fn agent(self) -> String {
        format!("127.{}.0.1", self.0)
    }

    pub(super) fn pod(self, deployment: &str) -> String {
        format!("127.{}.0.{}", self.0, if deployment == FIRST { 2 } else { 3 })
    }
}

/// What a version's instances are to the agent: an application that greets who connects with its deployment, and a
/// sidecar that says how long nobody connected.
pub(super) struct Instances {
    pub(super) idle: Rc<Cell<u64>>,
    /// How often the sidecar was asked.
    asked: Rc<Cell<usize>>,
}

impl Instances {
    pub(super) fn asked(&self) -> usize {
        self.asked.get()
    }
}

pub(super) async fn instances(loopback: Loopback, id: &'static str) -> Instances {
    let (idle, asked) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let application = TcpListener::bind((loopback.pod(id), 8080)).await.unwrap();
    spawn_local(async move {
        while let Ok((mut stream, _)) = application.accept().await {
            // Whoever only looks whether it accepts is gone already.
            drop(stream.write_all(id.as_bytes()).await);
        }
    });
    let sidecar = TcpListener::bind((loopback.pod(id), STATUS_PORT)).await.unwrap();
    let (says, counts) = (Rc::clone(&idle), Rc::clone(&asked));
    spawn_local(async move {
        while let Ok((mut stream, _)) = sidecar.accept().await {
            let mut head = [0; 1024];
            let read = stream.read(&mut head).await.unwrap();
            assert!(head[..read].starts_with(b"GET /idle HTTP/1.1\r\n"));
            let body = json!({ "idleSeconds": says.get() }).to_string();
            let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            drop(stream.write_all(answer.as_bytes()).await);
            counts.set(counts.get() + 1);
        }
    });
    Instances { idle, asked }
}

/// What a connection held at `at` is answered in the end: the deployment that took it, or nothing where it is closed.
pub(super) async fn connect(at: SocketAddr) -> String {
    let mut stream = TcpStream::connect(at).await.unwrap();
    let mut answer = String::new();
    // A reset is no answer either.
    drop(stream.read_to_string(&mut answer).await);
    answer
}

/// Has the pods of applications come up by `status`, each at its version's address.
pub(super) fn pods_come_up(world: &World, loopback: Loopback, status: impl Fn(&str) -> Value + 'static) {
    *world.workloads.status.borrow_mut() = Rc::new(move |metadata| {
        let id = metadata["annotations"][DEPLOYMENT_ANNOTATION].as_str().unwrap();
        let mut status = status(id);
        if status["phase"] == "Running" {
            status["podIP"] = json!(loopback.pod(id));
        }
        status
    });
}

fn exited() -> Value {
    json!({
        "phase": "Running",
        "containerStatuses": [{ "name": "app", "restartCount": 1, "state": { "waiting": { "reason": "CrashLoopBackOff" } },
            "lastState": { "terminated": { "exitCode": 1, "message": "Error: connect ECONNREFUSED 10.0.3.7:5432" } } }],
    })
}

fn version(id: &str, number: &str) -> (Deployment, (Vec<u8>, telo_agent_protocol::ClosureReference)) {
    let inputs = json!({ "ports": [{ "name": "http", "transport": "tcp", "exposure": "network" }] });
    let (bytes, closure) = closure_declaring(number, &inputs);
    (deployment(id, &closure), (bytes, closure))
}

/// The environment as its item is, one instance of `deployment`, scaling to zero or not.
fn item(generation: u64, deployment: &Deployment, scale_to_zero: bool) -> Desired {
    item_with(generation, deployment, |item| item.scale_to_zero = scale_to_zero.then_some(true))
}

pub(super) fn item_with(generation: u64, deployment: &Deployment, change: impl FnOnce(&mut PresentEnvironment)) -> Desired {
    let mut desired = desired(generation, Some(deployment.clone()), false);
    let DesiredEnvironment::Present(item) = &mut desired.deployments[0] else { panic!("it is there") };
    item.replicas = 1;
    change(item);
    desired
}

/// A driver under a chart that admits connections to its activator, in the pod `pod` at `address`.
pub(super) async fn agent(world: &World, image: &str, pod: &str, address: &str) -> (Rc<Kubernetes>, Context) {
    agent_of(world, activating(world, image, pod, address).await).await
}

/// What it is opened with.
pub(super) async fn activating(world: &World, image: &str, pod: &str, address: &str) -> Parts {
    let own = json!({ "metadata": { "name": pod }, "status": { "podIP": address } });
    world.fake.put(&Resource::pods(), Some(OWN), own);
    let mut parts = parts(world, image).await;
    parts.pod = Some(pod.to_owned());
    parts.settings = Settings { activator_port_range: Some(20_000..=29_999), ..parts.settings };
    parts.scale_to_zero = Timing { idle_after: Duration::from_millis(200), look_every: Duration::from_millis(50) };
    parts
}

pub(super) fn slice(world: &World) -> Option<Value> {
    world.fake.object(&Resource::endpoint_slices(), Some(APPLICATIONS), ACTIVATOR_SLICE)
}

/// Where the environment's slice leads a connection to its port 8080.
pub(super) fn held_at(world: &World) -> SocketAddr {
    let slice = slice(world).unwrap();
    assert_eq!(slice["ports"][0]["name"], "p8080");
    let port = slice["ports"][0]["port"].as_u64().unwrap();
    format!("{}:{port}", slice["endpoints"][0]["addresses"][0].as_str().unwrap()).parse().unwrap()
}

pub(super) fn workload(world: &World) -> Value {
    world.fake.object(&Resource::deployments(), Some(APPLICATIONS), "app").unwrap()
}

pub(super) fn sleeps(driver: &Kubernetes) -> bool {
    view(driver).scaled_to_zero == Some(true)
}

fn failure(driver: &Kubernetes) -> Option<(String, Option<String>)> {
    view(driver).scaling.map(|failure| (failure.code, failure.detail))
}

/// What was written of the cluster but the agent's own records.
fn written(world: &World) -> Vec<String> {
    writes(&world.fake).into_iter().filter(|write| !write.contains("/telo-state/")).collect()
}

/// What was written of these, in order: the workload applied, and the slice applied or deleted.
fn switches(world: &World) -> Vec<&'static str> {
    let of = |write: String| match write {
        write if write.ends_with("/deployments/app") => Some("workload"),
        write if write.ends_with("/endpointslices/app-activator") => Some(if write.starts_with("DELETE") { "slice gone" } else { "slice" }),
        _ => None,
    };
    written(world).into_iter().filter_map(of).collect()
}

/// Deploys `version` as it scales to zero and waits until nobody uses it.
async fn asleep(world: &World, driver: &Kubernetes, context: &Context, version: &Deployment, instances: &Instances) {
    take(driver, context, &item(1, version, true)).await;
    until("the version healthy", || healthy(driver, &version.id)).await;
    instances.idle.set(1000);
    until("it sleeps", || sleeps(driver)).await;
    assert_eq!(workload(world)["spec"]["replicas"], 0);
}

#[tokio::test]
async fn an_unused_environment_is_led_to_the_activator_and_stopped_and_its_next_connection_starts_it() {
    let world = world(true).await;
    let loopback = Loopback(21);
    let (first, closure) = version(FIRST, "1.0.0");
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let fake = &world.fake;
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            take(&driver, &context, &item(1, &first, false)).await;
            until("the version healthy", || healthy(&driver, FIRST)).await;
            // The sidecar is in its pods whether or not it scales to zero, last of what starts before it, and the
            // probe asks it; the agent alone reaches both.
            let template = workload(&world)["spec"]["template"].clone();
            let counter = template["spec"]["initContainers"].as_array().unwrap().last().unwrap().clone();
            assert_eq!((&counter["name"], &counter["image"]), (&json!("connection-counter"), &json!(AGENT_IMAGE)));
            assert_eq!(counter["args"], json!(["connection-counter", "--port", "8080", "--health-port", "9180", "--listen", ":9181"]));
            assert_eq!(template["spec"]["containers"][0]["readinessProbe"]["httpGet"]["port"], 9181);
            let policy = fake.object(&Resource::network_policies(), Some(APPLICATIONS), "wakeable").unwrap();
            assert_eq!(policy["spec"]["ingress"][0]["ports"], json!([{ "port": 8080, "protocol": "TCP" }, { "port": 9181, "protocol": "TCP" }]));

            // Turned on, off and on again it changes no pod.
            let pods = fake.names(&Resource::pods(), Some(APPLICATIONS));
            fake.clear_writes();
            for (generation, on, replicas) in [(2, true, 2), (3, false, 1), (4, true, 2), (5, true, 1)] {
                take(&driver, &context, &item_with(generation, &first, |item| (item.scale_to_zero, item.replicas) = (Some(on), replicas))).await;
                // How many there are to be says that it was taken up.
                until("it is taken up", || workload(&world)["spec"]["replicas"] == replicas).await;
                assert_eq!(workload(&world)["spec"]["template"], template);
                assert_eq!(view(&driver).scaled_to_zero, Some(false));
            }
            assert_eq!(switches(&world), ["workload"; 4]);
            assert_eq!(written(&world).len(), 4, "{:?}", written(&world));
            until("one is left", || fake.names(&Resource::pods(), Some(APPLICATIONS)) == pods).await;
            // In use it goes on running, however often it is looked at.
            let asked = instances.asked.get();
            until("it is looked at", || instances.asked.get() > asked + 10).await;
            assert_eq!(switches(&world), ["workload"; 4]);
            fake.clear_writes();

            // Quiet for long enough: the slice first, then the workload, and nothing of the Service or of Kubernetes'.
            let kubernetes = fake.object(&Resource::endpoint_slices(), Some(APPLICATIONS), KUBERNETES_SLICE).unwrap();
            instances.idle.set(1000);
            until("it sleeps", || sleeps(&driver)).await;
            assert_eq!(switches(&world), ["slice", "workload"]);
            assert_eq!(written(&world).len(), 2, "{:?}", written(&world));
            assert_eq!(workload(&world)["spec"]["replicas"], 0);
            assert_eq!(workload(&world)["spec"]["template"], template);
            let led = slice(&world).unwrap();
            let target = json!({ "kind": "Pod", "namespace": OWN, "name": "telo-agent-x2k8p" });
            assert_eq!(
                led["endpoints"],
                json!([{ "addresses": [loopback.agent()], "conditions": { "ready": true }, "targetRef": target }])
            );
            assert!((20_000..=29_999).contains(&held_at(&world).port()));
            let sleeping = view(&driver);
            assert_eq!((sleeping.health, sleeping.replicas.wanted, sleeping.replicas.ready), (EnvironmentHealth::Healthy, 1, 0));
            assert!(sleeping.scaling.is_none() && sleeping.instances.is_empty());
            // Its claim is kept.
            assert_eq!(driver.facts().allocated.instances, 1);

            // Somebody connects: held until an instance is ready, asleep until then.
            fake.clear_writes();
            pods_come_up(&world, loopback, |_| running(false));
            let at = held_at(&world);
            let answer = spawn_local(connect(at));
            until("an instance starts", || view(&driver).instances.len() == 1).await;
            assert!(sleeps(&driver) && slice(&world).is_some() && !answer.is_finished());
            pods_come_up(&world, loopback, |_| running(true));
            assert_eq!(answer.await.unwrap(), FIRST);
            until("the slice gone", || slice(&world).is_none() && !sleeps(&driver)).await;
            assert_eq!(switches(&world), ["workload", "slice gone"]);
            assert_eq!(fake.object(&Resource::endpoint_slices(), Some(APPLICATIONS), KUBERNETES_SLICE), Some(kubernetes));

            // It sleeps again at the same port, and suspended it wakes on no connection.
            until("it sleeps again", || sleeps(&driver)).await;
            assert_eq!(held_at(&world), at);
            take(&driver, &context, &item_with(6, &first, |item| (item.scale_to_zero, item.suspended) = (Some(true), true))).await;
            until("the slice gone", || slice(&world).is_none() && !sleeps(&driver)).await;
            assert!(TcpStream::connect(at).await.is_err());
        })
        .await;
}

#[tokio::test]
async fn a_start_that_fails_closes_who_waited_is_told_until_one_succeeds_and_pauses_the_next() {
    let world = world(true).await;
    let loopback = Loopback(22);
    let (mut first, closure) = version(FIRST, "1.0.0");
    first.timeouts.start_seconds = 2;
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &instances).await;
            let at = held_at(&world);
            // Its application exits.
            pods_come_up(&world, loopback, |_| exited());
            assert_eq!(connect(at).await, "");
            let told = ("rollout_failed".to_owned(), Some("Error: connect ECONNREFUSED 10.0.3.7:5432".to_owned()));
            until("it is told why", || failure(&driver) == Some(told.clone())).await;
            assert!(sleeps(&driver));
            until("what it started is stopped", || workload(&world)["spec"]["replicas"] == 0).await;
            // No node has room: nothing is said of it but the failure before until the start is out of time, then
            // what the scheduler says.
            pods_come_up(&world, loopback, |_| {
                json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False", "reason": "Unschedulable",
                    "message": "0/3 nodes are available: 3 Insufficient memory." }] })
            });
            let answer = spawn_local(connect(at));
            until("an instance has no node", || view(&driver).instances.len() == 1).await;
            assert_eq!(failure(&driver), Some(told));
            assert_eq!(answer.await.unwrap(), "");
            until("it is told why", || failure(&driver).is_some_and(|(code, _)| code != "rollout_failed")).await;
            let scaling = view(&driver).scaling.unwrap();
            assert_eq!((scaling.code.as_str(), scaling.message.as_str()), ("rollout_timeout", "The app's instances did not become ready in time."));
            assert_eq!(scaling.detail.as_deref(), Some("0/3 nodes are available: 3 Insufficient memory."));
            // Room again: the next is answered, and nothing is told any more.
            pods_come_up(&world, loopback, |_| running(true));
            assert_eq!(connect(at).await, FIRST);
            until("it runs", || !sleeps(&driver) && failure(&driver).is_none()).await;
        })
        .await;
}

#[tokio::test]
async fn an_environment_started_at_once_for_want_of_the_setting_tells_why_its_pods_do_not_come_up_until_one_does() {
    let world = world(true).await;
    let loopback = Loopback(27);
    let (mut first, closure) = version(FIRST, "1.0.0");
    first.timeouts.start_seconds = 2;
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &instances).await;
            // The setting goes out of force, and its application exits.
            pods_come_up(&world, loopback, |_| exited());
            take(&driver, &context, &item(2, &first, false)).await;
            let told = ("rollout_failed".to_owned(), Some("Error: connect ECONNREFUSED 10.0.3.7:5432".to_owned()));
            until("it is told why", || failure(&driver) == Some(told.clone())).await;
            assert_eq!(view(&driver).scaled_to_zero, Some(false));
            // Room again: nothing is told any more.
            pods_come_up(&world, loopback, |_| running(true));
            until("it runs", || healthy(&driver, FIRST) && failure(&driver).is_none()).await;

            // A node with no room for it: what the scheduler says once the start is out of time.
            take(&driver, &context, &item(3, &first, true)).await;
            instances.idle.set(1000);
            until("it sleeps again", || sleeps(&driver)).await;
            pods_come_up(&world, loopback, |_| {
                json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False", "reason": "Unschedulable",
                    "message": "0/3 nodes are available: 3 Insufficient memory." }] })
            });
            take(&driver, &context, &item(4, &first, false)).await;
            until("it is told why", || failure(&driver).is_some()).await;
            let scaling = view(&driver).scaling.unwrap();
            assert_eq!((scaling.code.as_str(), scaling.detail.as_deref()), ("rollout_timeout", Some("0/3 nodes are available: 3 Insufficient memory.")));
            // A deployment forgets it.
            pods_come_up(&world, loopback, |_| running(true));
            let third = Deployment { id: "dpl_cccccccccc".into(), ..first.clone() };
            take(&driver, &context, &item(5, &third, false)).await;
            until("it is deployed", || healthy(&driver, "dpl_cccccccccc") && failure(&driver).is_none()).await;
        })
        .await;
}

#[tokio::test]
async fn a_pod_that_is_ready_and_ends_before_it_is_healthy_is_a_failed_start() {
    let world = world(true).await;
    let loopback = Loopback(33);
    let (mut first, closure) = version(FIRST, "1.0.0");
    first.timeouts.start_seconds = 1;
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &instances).await;
            // The setting goes out of force, and its pod is ready and not healthy yet: it is not late for that.
            world.workloads.not_yet.set(true);
            take(&driver, &context, &item(2, &first, false)).await;
            until("its pod is ready", || view(&driver).replicas.ready == 1).await;
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert_eq!(failure(&driver), None);
            // Then its application exits, at every start of it.
            pods_come_up(&world, loopback, |_| exited());
            let told = ("rollout_failed".to_owned(), Some("Error: connect ECONNREFUSED 10.0.3.7:5432".to_owned()));
            until("it is told why", || failure(&driver) == Some(told.clone())).await;
            // Ready again it is told still, until it is healthy.
            pods_come_up(&world, loopback, |_| running(true));
            until("its pod is ready", || view(&driver).replicas.ready == 1).await;
            assert_eq!(failure(&driver), Some(told));
            world.workloads.not_yet.set(false);
            until("nothing is told", || failure(&driver).is_none()).await;
        })
        .await;
}

#[tokio::test]
async fn a_start_that_fails_closes_what_it_held_and_takes_the_slice_away() {
    let world = world(true).await;
    let loopback = Loopback(29);
    let (mut first, closure) = version(FIRST, "1.0.0");
    first.timeouts.start_seconds = 2;
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &instances).await;
            // The setting goes out of force, and its pods come up and are never ready.
            pods_come_up(&world, loopback, |_| running(false));
            take(&driver, &context, &item(2, &first, false)).await;
            until("its pod is there", || view(&driver).instances.len() == 1).await;
            let answer = spawn_local(connect(held_at(&world)));
            until("it is held", || driver.activator.asked(ENVIRONMENT)).await;
            pods_come_up(&world, loopback, |_| exited());
            assert_eq!(answer.await.unwrap(), "");
            until("it is told why", || failure(&driver).is_some_and(|(code, _)| code == "rollout_failed")).await;
            until("its slice is gone", || slice(&world).is_none()).await;
            assert!(!driver.activator.asked(ENVIRONMENT));
        })
        .await;
}

#[tokio::test]
async fn a_start_a_deployment_interrupts_and_fails_is_judged_again_for_what_serves() {
    for (loopback, deployed_first) in [(Loopback(30), false), (Loopback(31), true)] {
        let world = world(true).await;
        let ((mut first, closure), (second, other)) = (version(FIRST, "1.0.0"), version(SECOND, "1.1.0"));
        first.timeouts.start_seconds = 1;
        world.serves([closure, other]);
        pods_come_up(&world, loopback, |_| running(true));
        LocalSet::new()
            .run_until(async {
                let instances = instances(loopback, FIRST).await;
                let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
                asleep(&world, &driver, &context, &first, &instances).await;
                pods_come_up(&world, loopback, |_| running(false));
                if deployed_first {
                    // The deployment is under way when the setting goes out of force, and fails after it.
                    take(&driver, &context, &item(2, &second, true)).await;
                    until("the second starts", || world.workloads.made.borrow().contains(&SECOND.to_owned())).await;
                    take(&driver, &context, &item(3, &second, false)).await;
                    // A rollout's own state is shown meanwhile, and nothing of the start under it.
                    assert_eq!(failure(&driver), None);
                } else {
                    // The deployment arrives before the start failed, and fails by itself.
                    take(&driver, &context, &item(2, &first, false)).await;
                    take(&driver, &context, &item(3, &second, false)).await;
                }
                pods_come_up(&world, loopback, |id| if id == SECOND { exited() } else { running(false) });
                until("it is told why", || failure(&driver).is_some_and(|(code, _)| code == "rollout_timeout")).await;
                let told = view(&driver);
                assert_eq!(told.deployment.map(|last| last.status), Some(DeploymentProgress::Failed));
                assert_eq!(told.serving.map(|serving| serving.deployment_id), Some(FIRST.to_owned()));
            })
            .await;
    }
}

#[tokio::test]
async fn an_agent_that_comes_again_past_start_seconds_judges_nothing_until_it_knows_the_pods() {
    let world = world(true).await;
    let loopback = Loopback(32);
    let (mut first, closure) = version(FIRST, "1.0.0");
    first.timeouts.start_seconds = 1;
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    let local = LocalSet::new();
    local
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &instances).await;
            pods_come_up(&world, loopback, |_| running(false));
            take(&driver, &context, &item(2, &first, false)).await;
            until("its pod is there", || view(&driver).instances.len() == 1).await;
        })
        .await;
    drop(local);
    // It came up while no agent looked, past the time it was given.
    pods_come_up(&world, loopback, |_| running(true));
    sleep(Duration::from_millis(1500)).await;
    LocalSet::new()
        .run_until(async {
            let _instances = instances(loopback, FIRST).await;
            let address = format!("127.{}.0.9", loopback.0);
            let (driver, _context) = agent(&world, NEXT_IMAGE, "telo-agent-q9d4z", &address).await;
            until("it runs", || {
                assert_eq!(failure(&driver), None);
                view(&driver).replicas.ready == 1
            })
            .await;
        })
        .await;
}

#[tokio::test]
async fn its_output_at_zero_ends_or_goes_on_with_what_the_next_connection_starts() {
    let world = world(true).await;
    let loopback = Loopback(28);
    let (first, closure) = version(FIRST, "1.0.0");
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &instances).await;
            let request = |follow| OutputRequest {
                environment_id: ENVIRONMENT.into(),
                follow,
                since: None,
                until: None,
                tail: None,
                instances: None,
            };
            // Not following, it ends with nothing.
            let mut whole = driver.output(request(false)).await;
            assert!(matches!(whole.recv().await, Some(Output::End(LogEndCode::Complete, _))));
            // Following, it is live, wakes nothing, and prints the instance the next connection starts.
            let mut followed = driver.output(request(true)).await;
            assert!(matches!(followed.recv().await, Some(Output::Live)));
            sleep(Duration::from_millis(300)).await;
            assert!(workload(&world)["spec"]["replicas"] == 0 && !driver.activator.asked(ENVIRONMENT));
            let at = held_at(&world);
            instances.idle.set(0);
            let answer = spawn_local(connect(at));
            assert_eq!(answer.await.unwrap(), FIRST);
            let came = timeout(Duration::from_secs(10), followed.recv()).await;
            let came = came.unwrap();
            let Some(Output::Instance { deployment_id, state, .. }) = came else { panic!("{came:?}") };
            assert_eq!((deployment_id.as_str(), state), (FIRST, LogInstanceState::Running));
        })
        .await;
}

#[tokio::test]
async fn a_deployment_into_a_sleeping_environment_is_what_its_connections_wait_for() {
    let world = world(true).await;
    let loopback = Loopback(23);
    let ((first, closure), (second, other)) = (version(FIRST, "1.0.0"), version(SECOND, "1.1.0"));
    world.serves([closure, other]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let old = instances(loopback, FIRST).await;
            let new = instances(loopback, SECOND).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &old).await;
            // The new version exits: who waited is closed, it sleeps on, and the failure is the deployment's alone.
            pods_come_up(&world, loopback, |id| if id == SECOND { running(false) } else { running(true) });
            world.workloads.made.borrow_mut().clear();
            take(&driver, &context, &item(2, &second, true)).await;
            until("the new version starts", || world.workloads.made.borrow().contains(&SECOND.to_owned())).await;
            let answer = spawn_local(connect(held_at(&world)));
            until("it is held", || driver.activator.asked(ENVIRONMENT)).await;
            pods_come_up(&world, loopback, |id| if id == SECOND { exited() } else { running(true) });
            assert_eq!(answer.await.unwrap(), "");
            until("the deployment failed", || {
                view(&driver).deployment.is_some_and(|last| last.status == DeploymentProgress::Failed)
            })
            .await;
            let failed = view(&driver);
            assert_eq!((failed.scaled_to_zero, failed.scaling), (Some(true), None));
            assert_eq!(*world.workloads.made.borrow(), [SECOND]);
            // The next is answered by what served before, with no pause.
            until("the new version is gone", || view(&driver).instances.is_empty()).await;
            assert_eq!(connect(held_at(&world)).await, FIRST);
            until("it runs", || !sleeps(&driver)).await;

            // A connection held by a start when a deployment comes is answered by the new version, in place of
            // what was starting.
            until("it sleeps again", || sleeps(&driver)).await;

            // The first instance that is ready takes them, before the deployment is healthy; where it ends after
            // that, they are led back to the activator before it is stopped.
            pods_come_up(&world, loopback, |_| running(true));
            world.workloads.not_yet.set(true);
            take(&driver, &context, &item(3, &Deployment { id: "dpl_dddddddddd".into(), ..second.clone() }, true)).await;
            assert_eq!(connect(held_at(&world)).await, SECOND);
            until("the instances are led to", || slice(&world).is_none() && !sleeps(&driver)).await;
            let taken = view(&driver);
            assert_eq!((taken.scaled_to_zero, taken.replicas.ready), (Some(false), 1));
            assert_eq!(taken.deployment.unwrap().status, DeploymentProgress::Progressing);
            world.fake.clear_writes();
            pods_come_up(&world, loopback, |id| if id == FIRST { running(true) } else { exited() });
            until("it sleeps on", || sleeps(&driver) && view(&driver).instances.is_empty()).await;
            assert_eq!(switches(&world)[..2], ["slice", "workload"]);
            world.workloads.not_yet.set(false);

            pods_come_up(&world, loopback, |id| running(id != FIRST));
            let answer = spawn_local(connect(held_at(&world)));
            until("the old version starts", || view(&driver).instances.len() == 1).await;
            world.workloads.made.borrow_mut().clear();
            let third = Deployment { id: "dpl_cccccccccc".into(), ..second.clone() };
            take(&driver, &context, &item(4, &third, true)).await;
            assert_eq!(answer.await.unwrap(), SECOND);
            assert_eq!(*world.workloads.made.borrow(), ["dpl_cccccccccc"]);
            until("it is healthy", || healthy(&driver, "dpl_cccccccccc") && !sleeps(&driver)).await;
            until("the slice gone", || slice(&world).is_none()).await;
            new.idle.set(1000);
            until("it sleeps", || sleeps(&driver)).await;
        })
        .await;
}

#[tokio::test]
async fn the_agent_that_holds_the_lease_next_leads_what_sleeps_to_its_own_pod_at_the_same_port() {
    let world = world(true).await;
    let loopback = Loopback(24);
    let (first, closure) = version(FIRST, "1.0.0");
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    let local = LocalSet::new();
    let before = local
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            asleep(&world, &driver, &context, &first, &instances).await;
            held_at(&world)
        })
        .await;
    drop(local);
    world.fake.clear_writes();
    let asked = world.fake.requests().len();
    LocalSet::new()
        .run_until(async {
            let _instances = instances(loopback, FIRST).await;
            let address = format!("127.{}.0.9", loopback.0);
            let (driver, _context) = agent(&world, NEXT_IMAGE, "telo-agent-q9d4z", &address).await;
            until("the slice leads to the new pod", || {
                slice(&world).is_some_and(|slice| slice["endpoints"][0]["targetRef"]["name"] == "telo-agent-q9d4z")
            })
            .await;
            let at = held_at(&world);
            assert_eq!((at.ip().to_string(), at.port()), (address, before.port()));
            // It sleeps on, and a connection wakes it, its pods as they were.
            until("it is seen asleep", || sleeps(&driver)).await;
            let pods = format!("GET {}", Resource::pods().collection(Some(APPLICATIONS)));
            until("its pods are watched", || world.fake.requests()[asked..].contains(&pods)).await;
            // It led there at once, before it was known whether anything may be scheduled.
            let requests = world.fake.requests()[asked..].to_vec();
            let first = |what: &str| requests.iter().position(|request| request.ends_with(what)).unwrap();
            assert!(first("/endpointslices/app-activator") < first(&pods));
            assert_eq!(switches(&world), ["slice"]);
            assert_eq!(connect(at).await, FIRST);
            let counter = workload(&world)["spec"]["template"]["spec"]["initContainers"].as_array().unwrap().last().unwrap().clone();
            assert_eq!(counter["image"], AGENT_IMAGE);
        })
        .await;
}

#[tokio::test]
async fn a_version_an_earlier_agent_rolled_out_is_rolled_once_and_only_when_it_scales_to_zero() {
    let world = world(true).await;
    let loopback = Loopback(25);
    let (first, closure) = version(FIRST, "1.0.0");
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    let local = LocalSet::new();
    local
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
            take(&driver, &context, &item(1, &first, false)).await;
            until("the version healthy", || healthy(&driver, FIRST)).await;
        })
        .await;
    drop(local);
    // Its record as that agent wrote it.
    let run = world.ledger.read(Kind::Run, ENVIRONMENT).await.unwrap().unwrap();
    let mut run: Value = serde_json::from_slice(&run).unwrap();
    run.as_object_mut().unwrap().remove("counters").unwrap();
    world.ledger.write(Kind::Run, ENVIRONMENT, run.to_string().into_bytes()).await.unwrap();
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent(&world, NEXT_IMAGE, "telo-agent-q9d4z", &loopback.agent()).await;
            let sidecar = || {
                let init = workload(&world)["spec"]["template"]["spec"]["initContainers"].as_array().unwrap().last().unwrap().clone();
                (init["name"] == "connection-counter").then(|| init["image"].clone())
            };
            // As the earlier agent left them, its pods have none.
            until("the environment seen", || sidecar().is_none()).await;
            take(&driver, &context, &item(2, &first, true)).await;
            until("it is rolled", || sidecar() == Some(json!(NEXT_IMAGE))).await;
            let rolled = workload(&world)["spec"]["template"].clone();
            until("it is looked at", || instances.asked.get() > 5).await;
            assert_eq!(view(&driver).scaling, None);
            instances.idle.set(1000);
            until("it sleeps", || sleeps(&driver)).await;
            assert_eq!(workload(&world)["spec"]["template"], rolled);
        })
        .await;
}

#[tokio::test]
async fn under_an_older_chart_nothing_scales_to_zero_and_no_slice_is_asked_for() {
    let world = world(true).await;
    world.fake.deny("escalate", "roles", None);
    let loopback = Loopback(26);
    let (first, closure) = version(FIRST, "1.0.0");
    world.serves([closure]);
    pods_come_up(&world, loopback, |_| running(true));
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            instances.idle.set(1000);
            let mut parts = parts(&world, AGENT_IMAGE).await;
            parts.scale_to_zero = Timing { idle_after: Duration::from_millis(1), look_every: Duration::from_millis(1) };
            let (driver, context) = agent_of(&world, parts).await;
            assert!(!driver.scales_to_zero());
            take(&driver, &context, &item(1, &first, true)).await;
            until("the version healthy", || healthy(&driver, FIRST)).await;
            assert_eq!(view(&driver).scaled_to_zero, None);
            // Its pods have the sidecar already, so the chart's upgrade replaces none.
            assert_eq!(workload(&world)["spec"]["template"]["spec"]["initContainers"][1]["name"], "connection-counter");
            assert_eq!(instances.asked.get(), 0);
            let asked = world.fake.requests().into_iter().filter(|request| request.contains("endpointslices")).collect::<Vec<_>>();
            assert_eq!(asked, Vec::<String>::new());
        })
        .await;
}

#[tokio::test]
async fn the_sidecar_is_counted_against_the_nodes_and_never_against_the_limits() {
    let world = world(true).await;
    let ((mut first, closure), (mut second, other)) = (version(FIRST, "1.0.0"), version(SECOND, "1.1.0"));
    world.serves([closure, other]);
    for version in [&mut first, &mut second] {
        version.resources = telo_agent_protocol::Resources { cpu_millicores: 1000, memory_mib: 512 };
    }
    LocalSet::new()
        .run_until(async {
            let mut parts = parts(&world, AGENT_IMAGE).await;
            let limits = "limits: { memoryMiB: 1024, instance: { cpuMillicores: 1000 } }";
            parts.config = Rc::new(crate::config::Config::load(Some(limits)).unwrap());
            let (driver, context) = agent_of(&world, parts).await;
            for (generation, version) in [(1, &first), (2, &second)] {
                take(&driver, &context, &item(generation, version, false)).await;
                until("it is healthy", || healthy(&driver, &version.id)).await;
            }
            let given = driver.facts().allocated;
            assert_eq!((given.memory_mib, given.cpu_millicores), (512, 1000));
            // A node with room for the application alone has none for both.
            world.fake.set_status(&Resource::nodes(), None, "node-1", json!({ "allocatable": { "cpu": "1", "memory": "16Gi" } }));
            driver.reconcile();
            until("the node is read", || driver.room().is_some_and(|room| room.whole_cpu_millicores == 1000)).await;
            let third = Deployment { id: "dpl_cccccccccc".into(), ..first.clone() };
            take(&driver, &context, &item(3, &third, false)).await;
            until("it is refused", || view(&driver).deployment.is_some_and(|last| last.status == DeploymentProgress::Failed)).await;
            let refused = view(&driver).deployment.unwrap().outcome.unwrap();
            assert_eq!(refused.code, "capacity_exceeded");
            assert!(refused.detail.unwrap().contains("32 MiB and 50 millicores of a connection counter beside each"));
        })
        .await;
}

#[test]
fn a_version_that_writes_alone_claims_no_room_for_a_second_instance() {
    let (first, _) = version(FIRST, "1.0.0");
    let mount = VolumeMount { volume_id: "vol_aaaaaaaaaa".into(), at: "needs/data".into(), access: VolumeAccess::SingleWriter };
    let alone = Deployment { mounts: vec![mount], ..first.clone() };
    let run = ClusterRun::default();
    assert!(run.claim(&first, None, 1).surges);
    assert!(!run.claim(&alone, None, 1).surges);
}
