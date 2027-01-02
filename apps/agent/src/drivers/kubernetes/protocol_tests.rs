//! By which protocol an application's port is routed, against `FakeCluster`: the word its contract declares, as noted
//! when its version rolled out. No Node twin.

use std::rc::Rc;

use serde_json::{json, Value};
use telo_agent_protocol::{
    Inputs, Redactor,
    AbsentEnvironment, Deployment, DeploymentProgress, Desired, DesiredEnvironment, HostAddress, PresentEnvironment, RouteAddress,
    RouteUse, RoutingState, VolumeAccess, VolumeMount,
};
use tokio::task::LocalSet;

use super::api::Resource;
use super::driver_tests::{
    agent, agent_of, closure_declaring, deployment, desired, healthy, parts, running, take, until, view, volume, world, writes, World,
    APPLICATIONS, ENVIRONMENT, NEXT_IMAGE, ROLE, VOLUME,
};
use super::environments::pod_failure;
use super::objects::DEPLOYMENT_ANNOTATION;
use super::pod_output::last_words;
use super::preparation::tests::AGENT_IMAGE;
use super::routing::Layer;
use super::scale_to_zero_tests::workload;
use crate::driver::Driver;
use crate::ledger::Kind;

const FIRST: &str = "dpl_aaaaaaaaaa";
const SECOND: &str = "dpl_bbbbbbbbbb";
const THIRD: &str = "dpl_cccccccccc";
const HOST: &str = "shop.example.com";
const EXTRA: &str = "shop.example.org";

/// A deployment of a version whose one port, which its address leads to, speaks `protocol`.
fn speaking(world: &World, id: &str, number: &str, protocol: &str) -> Deployment {
    let port = json!({ "name": "http", "transport": "tcp", "exposure": "network", "protocol": protocol });
    let (bytes, closure) = closure_declaring(number, &json!({ "ports": [port] }));
    world.serves([(bytes, closure.clone())]);
    deployment(id, &closure)
}

/// Each host an Ingress of the environment routes, with the backend protocol it is annotated with.
fn ingresses(world: &World) -> Vec<(String, Value)> {
    let names = world.fake.names(&Resource::ingresses(), Some(APPLICATIONS));
    let objects = names.iter().filter_map(|name| world.fake.object(&Resource::ingresses(), Some(APPLICATIONS), name));
    let mut hosts: Vec<(String, Value)> = objects
        .flat_map(|object| {
            let speaks = object["metadata"]["annotations"]["nginx.ingress.kubernetes.io/backend-protocol"].clone();
            let rules = object["spec"]["rules"].as_array().cloned().unwrap_or_default();
            rules.into_iter().map(move |rule| (rule["host"].as_str().unwrap().to_owned(), speaks.clone()))
        })
        .collect();
    hosts.sort_by(|one, other| one.0.cmp(&other.0));
    hosts
}

fn by(protocol: Value) -> Vec<(String, Value)> {
    vec![(HOST.to_owned(), protocol)]
}

#[tokio::test]
async fn a_port_is_routed_by_the_protocol_its_version_declares_and_by_the_earlier_one_s_after_a_failed_rollout() {
    let world = world(true).await;
    *world.workloads.status.borrow_mut() = Rc::new(|metadata| match metadata["annotations"][DEPLOYMENT_ANNOTATION] == THIRD {
        true => json!({
            "phase": "Running",
            "containerStatuses": [{ "name": "app", "restartCount": 1, "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                "lastState": { "terminated": { "exitCode": 1, "message": "no database" } } }],
        }),
        false => running(true),
    });
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            take(&driver, &context, &desired(1, Some(speaking(&world, FIRST, "1.0.0", "grpc")), false)).await;
            until("the first version healthy", || healthy(&driver, FIRST)).await;
            assert_eq!(ingresses(&world), by(json!("GRPC")));

            let second = speaking(&world, SECOND, "1.1.0", "https");
            take(&driver, &context, &desired(2, Some(second), false)).await;
            until("the second version healthy", || healthy(&driver, SECOND)).await;
            assert_eq!(ingresses(&world), by(json!("HTTPS")));

            world.fake.clear_writes();
            take(&driver, &context, &desired(3, Some(speaking(&world, THIRD, "1.2.0", "http")), false)).await;
            until("the third version failed", || {
                view(&driver).deployment.is_some_and(|last| last.deployment_id == THIRD && last.status == DeploymentProgress::Failed)
            })
            .await;
            until("routed as the second again", || ingresses(&world) == by(json!("HTTPS"))).await;
            // Meanwhile it was routed as the version that rolled out.
            let http = format!("PATCH /apis/networking.k8s.io/v1/namespaces/{APPLICATIONS}/ingresses/routes-http-");
            assert!(writes(&world.fake).iter().any(|write| write.starts_with(&http)), "{:#?}", writes(&world.fake));
        })
        .await;
}

#[tokio::test]
async fn a_deployment_whose_protocols_no_agent_noted_is_routed_as_http_until_the_next() {
    let world = world(true).await;
    let mut first = speaking(&world, FIRST, "1.0.0", "grpc");
    first.mounts = vec![VolumeMount { volume_id: VOLUME.into(), at: "needs/data".into(), access: VolumeAccess::Shared }];
    let item = |generation: u64, deployment: &Deployment, change: &dyn Fn(&mut PresentEnvironment)| -> Desired {
        let mut desired = desired(generation, Some(deployment.clone()), false);
        let DesiredEnvironment::Present(environment) = &mut desired.deployments[0] else { panic!("it is there") };
        change(environment);
        desired.volumes = vec![volume(VolumeAccess::Shared)];
        desired
    };
    let instances = |wanted: u32| workload(&world)["spec"]["replicas"] == wanted;
    let local = LocalSet::new();
    local
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            take(&driver, &context, &item(1, &first, &|_| {})).await;
            until("the version healthy", || healthy(&driver, FIRST)).await;
        })
        .await;
    drop(local);
    // Its record as an agent from before the protocols wrote it, with what one of a later release may.
    let run = world.ledger.read(Kind::Run, ENVIRONMENT).await.unwrap().unwrap();
    let mut run: Value = serde_json::from_slice(&run).unwrap();
    run.as_object_mut().unwrap().remove("protocols").unwrap();
    run["saidByALaterRelease"] = json!({ FIRST: true });
    world.ledger.write(Kind::Run, ENVIRONMENT, run.to_string().into_bytes()).await.unwrap();
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent(&world, NEXT_IMAGE).await;
            // The routes are applied before the workload, in one step.
            take(&driver, &context, &item(2, &first, &|environment| environment.replicas = 3)).await;
            until("three instances", || instances(3)).await;
            assert_eq!(ingresses(&world), by(Value::Null));

            let extra = |environment: &mut PresentEnvironment| {
                let mut route = environment.routes[0].clone();
                (route.at, route.r#use) = (RouteAddress::Host(HostAddress { host: EXTRA.into() }), RouteUse::Extra);
                environment.routes.push(route);
            };
            let both = |protocol: Value| vec![(HOST.to_owned(), protocol.clone()), (EXTRA.to_owned(), protocol)];
            take(&driver, &context, &item(3, &first, &extra)).await;
            until("its other host routed", || ingresses(&world).len() == 2).await;
            assert_eq!(ingresses(&world), both(Value::Null));

            take(&driver, &context, &item(4, &first, &|environment| environment.suspended = true)).await;
            until("suspended", || instances(0)).await;
            take(&driver, &context, &item(5, &first, &|_| {})).await;
            until("resumed", || instances(2)).await;
            assert_eq!(ingresses(&world), by(Value::Null));

            // Gone to another target and back, the move having failed: the same deployment rolls out here again.
            let mut gone = item(6, &first, &|_| {});
            gone.deployments = vec![DesiredEnvironment::Absent(AbsentEnvironment {
                environment_id: ENVIRONMENT.into(),
                generation: 6,
                purge: false,
                moved_to_target_id: Some("tgt_bbbbbbbbbb".into()),
            })];
            take(&driver, &context, &gone).await;
            until("nothing of it runs", || driver.environment(ENVIRONMENT).is_none()).await;
            assert!(world.fake.object(&Resource::deployments(), Some(APPLICATIONS), "app").is_none());
            take(&driver, &context, &item(7, &first, &|_| {})).await;
            until("the version healthy again", || healthy(&driver, FIRST)).await;
            assert_eq!(ingresses(&world), by(Value::Null));

            // The next deployment, of the same version.
            let second = Deployment { id: SECOND.into(), ..first.clone() };
            take(&driver, &context, &item(8, &second, &extra)).await;
            until("the next deployment healthy", || healthy(&driver, SECOND)).await;
            assert_eq!(ingresses(&world), both(json!("GRPC")));
        })
        .await;
}

#[tokio::test]
async fn a_deployment_whose_port_speaks_grpc_turns_its_host_refused_on_a_gateway() {
    let world = world(true).await;
    world.fake.serve_group("gateway.networking.k8s.io", &["v1"]);
    let mut parts = parts(&world, AGENT_IMAGE).await;
    parts.layer = Layer::Gateway { version: "v1".into(), name: "public".into(), namespace: "gateway-system".into() };
    let routes = Resource::http_routes("v1");
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, parts).await;
            let route = || view(&driver).routes.first().cloned();
            take(&driver, &context, &desired(1, Some(speaking(&world, FIRST, "1.0.0", "http")), false)).await;
            until("the first version healthy", || healthy(&driver, FIRST)).await;
            let name = world.fake.names(&routes, Some(APPLICATIONS)).remove(0);
            let accepted = json!({ "parents": [{
                "parentRef": { "name": "public", "namespace": "gateway-system" },
                "conditions": [{ "type": "Accepted", "status": "True", "reason": "Accepted" }],
            }] });
            world.fake.set_status(&routes, Some(APPLICATIONS), &name, accepted);
            until("its host routed", || route().is_some_and(|route| route.routing == RoutingState::Routed)).await;

            take(&driver, &context, &desired(2, Some(speaking(&world, SECOND, "1.1.0", "grpc")), false)).await;
            until("the second version healthy", || healthy(&driver, SECOND)).await;
            let refused = route().unwrap();
            let why = "a Gateway routes http ports alone, and this one is grpc: set routing.mode ingress";
            assert_eq!((refused.routing, refused.message.as_deref()), (RoutingState::Refused, Some(why)));
            assert!(world.fake.names(&routes, Some(APPLICATIONS)).is_empty());
        })
        .await;
}

#[tokio::test]
async fn a_rollout_whose_app_exits_says_the_end_of_what_it_wrote_before_its_pod_goes() {
    let world = world(true).await;
    *world.workloads.status.borrow_mut() = Rc::new(|_| json!({ "phase": "Pending" }));
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent(&world, AGENT_IMAGE).await;
            take(&driver, &context, &desired(1, Some(speaking(&world, FIRST, "1.0.0", "http")), false)).await;
            let pods = || world.fake.names(&Resource::pods(), Some(APPLICATIONS));
            until("its pods made", || !pods().is_empty()).await;
            for pod in pods() {
                world.fake.log(APPLICATIONS, &pod, "2026-12-07T10:00:01Z", "starting");
                world.fake.log(APPLICATIONS, &pod, "2026-12-07T10:00:02Z", "Error: DATABASE_URL is not set");
            }
            // As a cluster has it: started again already, and nothing of the output is in the status.
            *world.workloads.status.borrow_mut() = Rc::new(|_| {
                json!({
                    "phase": "Running",
                    "containerStatuses": [{ "name": "app", "restartCount": 1, "state": { "running": { "startedAt": "2026-12-07T10:00:03Z" } },
                        "lastState": { "terminated": { "exitCode": 1, "reason": "Error" } } }],
                })
            });
            let failed = || view(&driver).deployment.filter(|last| last.status == DeploymentProgress::Failed);
            until("the version failed", || failed().is_some()).await;
            let outcome = failed().unwrap().outcome.unwrap();
            assert_eq!(outcome.message, "The app's instances keep exiting (exit code 1).");
            assert_eq!(outcome.detail.as_deref(), Some("starting\nError: DATABASE_URL is not set"));
            until("its namespace gone", || world.fake.object(&Resource::namespaces(), None, APPLICATIONS).is_none()).await;
        })
        .await;
}

#[test]
fn why_an_app_ended_says_nothing_it_wrote_which_may_hold_a_secret() {
    let ended = json!({ "terminated": { "exitCode": 1, "message": "cannot sign in with hunter2hunter2" } });
    let failure = pod_failure(&json!({ "status": { "containerStatuses": [{ "name": "app", "state": ended }] } })).unwrap();
    assert_eq!((failure.code.as_str(), failure.detail), ("rollout_failed", None));
}

#[tokio::test]
async fn the_last_output_of_an_app_that_starts_again_as_it_is_read_is_the_ended_run_s() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let (driver, _context) = agent(&world, AGENT_IMAGE).await;
            let pod = |run: u64, state: Value, last: Value| {
                json!({
                    "metadata": { "name": "app-1", "namespace": APPLICATIONS },
                    "status": { "containerStatuses": [{ "name": "app", "restartCount": run, "state": state, "lastState": last }] },
                })
            };
            let ended = json!({ "terminated": { "exitCode": 1 } });
            world.fake.put(&Resource::namespaces(), None, json!({ "metadata": { "name": APPLICATIONS } }));
            let binding = json!({ "metadata": { "name": "agent" }, "roleRef": { "name": ROLE } });
            world.fake.put(&Resource::role_bindings(), Some(APPLICATIONS), binding);
            let again = pod(1, json!({ "running": { "startedAt": "2026-12-07T10:00:03Z" } }), ended.clone());
            world.fake.put(&Resource::pods(), Some(APPLICATIONS), again);
            world.fake.log(APPLICATIONS, "app-1", "2026-12-07T10:00:02Z", "Error: DATABASE_URL is not set");
            let redactor = Redactor::new(&Inputs { values: Default::default() });
            // What its watch had shown: ended, and not started again yet.
            let said = last_words(&driver, &super::places::Place::Own(super::driver_tests::LABEL.into()), &pod(0, ended, json!({})), &redactor).await;
            assert_eq!(said.as_deref(), Some("Error: DATABASE_URL is not set"));
        })
        .await;
}
