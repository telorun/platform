//! The namespace the apps of a stage share, against `FakeCluster`: which apps are in it, what of theirs is whose, and
//! how long it is there. No Node twin.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{json, Value};
use telo_agent_protocol::{
    AbsentEnvironment, AbsentVolume, CopyRole, Deployment, DeploymentProgress, Desired, DesiredEnvironment, DesiredVolume,
    EnvironmentHealth, HostAddress, Listing, PresentEnvironment, PresentVolume, RouteAddress, VolumeAccess, VolumeCopy, VolumeMount, VolumeState,
};
use tokio::task::LocalSet;
use tokio::time::{sleep, Duration};

use super::api::Resource;
use super::driver::{Kubernetes, Parts};
use super::driver_tests::{
    agent_of, closure_needing, closure_of, copy_kubelet, deployment, desired, parts, reported, running, take, tear_down, until, world, World, OWN,
};
use super::offerings_tests::{access, allow, api_server_answers, rule, PROJECT};
use super::scale_to_zero_tests::{activating, connect, instances, pods_come_up, version as version_with_a_port, Loopback};
use super::environments::ClusterRun;
use super::objects::DEPLOYMENT_ANNOTATION;
use super::places::{stage_namespace, InStage, Place};
use super::routing::EDGE_TLS_SECRET;
use super::preparation::tests::AGENT_IMAGE;
use super::settings::Settings;
use super::{APP_LABEL, MACHINE_LABEL};
use crate::bounds::HEALTHY_FOR;
use crate::driver::{Context, Driver, Faults, Output, OutputRequest};
use crate::ledger::{write_document, Kind, Ledger, LedgerError};
use crate::Work;

const TODO: &str = "env_aaaaaaaaaa";
const BILLING: &str = "env_bbbbbbbbbb";
const TODO_LABEL: &str = "todo-production-m4p7r1";
const BILLING_LABEL: &str = "billing-productio-k3x9q2";
const STAGE: &str = "stg_2WsX6cRf8VbG4nHy1JmK9p";
const FIRST: &str = "dpl_aaaaaaaaaa";
const SECOND: &str = "dpl_bbbbbbbbbb";

/// What an agent is opened with under a chart that knows of stages' namespaces.
async fn sharing(world: &World) -> Parts {
    let mut parts = parts(world, AGENT_IMAGE).await;
    parts.settings = Settings { stage_namespaces: true, ..parts.settings };
    parts
}

fn shared() -> String {
    stage_namespace(&Settings::default(), "acme", "production", STAGE)
}

fn version(world: &World, id: &str, number: &str) -> Deployment {
    let (bytes, closure) = closure_of(number);
    world.serves([(bytes, closure.clone())]);
    deployment(id, &closure)
}

/// An app of the stage as its item is, answered at `<app>.example.com`.
fn item(generation: u64, id: &str, label: &str, deployment: &Deployment) -> PresentEnvironment {
    let DesiredEnvironment::Present(mut item) = desired(generation, Some(deployment.clone()), false).deployments.remove(0) else {
        unreachable!()
    };
    (item.environment_id, item.names.label, item.replicas) = (id.into(), label.into(), 1);
    (item.stage_id, item.project_id) = (Some(STAGE.into()), Some(PROJECT.into()));
    item.routes[0].at = RouteAddress::Host(HostAddress { host: format!("{}.example.com", label.split('-').next().unwrap()) });
    item
}

/// An answer that changes these items and no other.
fn answer(generation: u64, items: Vec<DesiredEnvironment>, volumes: Vec<DesiredVolume>) -> Desired {
    let mut answer = desired(generation, None, false);
    (answer.deployments, answer.volumes, answer.listing) = (items, volumes, Some(Listing { complete: false }));
    answer
}

async fn give(driver: &Kubernetes, context: &Context, items: impl IntoIterator<Item = PresentEnvironment>) {
    take(driver, context, &answer(1, items.into_iter().map(DesiredEnvironment::Present).collect(), Vec::new())).await;
}

fn absent(id: &str, generation: u64) -> DesiredEnvironment {
    DesiredEnvironment::Absent(AbsentEnvironment { environment_id: id.into(), generation, purge: false, moved_to_target_id: None })
}

const VOLUME: &str = "vol_aaaaaaaaaa";

fn volume(of: &str) -> PresentVolume {
    PresentVolume {
        volume_id: VOLUME.into(),
        generation: 1,
        environment_id: of.into(),
        need: Some("data".into()),
        access: VolumeAccess::SingleWriter,
        size_mib: 1024,
        offering: None,
        copy: None,
    }
}

fn writing(deployment: Deployment) -> Deployment {
    let mounts = vec![VolumeMount { volume_id: VOLUME.into(), at: "needs/data".into(), access: VolumeAccess::SingleWriter }];
    Deployment { mounts, ..deployment }
}

fn ended(driver: &Kubernetes, id: &str, deployment: &str, how: DeploymentProgress) -> bool {
    let last = driver.environment(id).and_then(|view| view.deployment);
    last.is_some_and(|last| last.deployment_id == deployment && last.status == how)
}

fn healthy(driver: &Kubernetes, id: &str, deployment: &str) -> bool {
    ended(driver, id, deployment, DeploymentProgress::Healthy)
}

fn namespaces(world: &World) -> Vec<String> {
    let all = world.fake.names(&Resource::namespaces(), None);
    all.into_iter().filter(|name| name.starts_with("telo-app-") || name.starts_with("telo-stage-")).collect()
}

fn kinds() -> Vec<Resource> {
    vec![
        Resource::secrets(), Resource::services(), Resource::deployments(), Resource::stateful_sets(), Resource::network_policies(),
        Resource::persistent_volume_claims(), Resource::ingresses(), Resource::jobs(), Resource::pods(),
    ]
}

/// The objects in the stage's namespace whose names hold `label`, as `<kind> <name>`.
fn of_app(world: &World, label: &str) -> Vec<String> {
    let names = |kind: &Resource| world.fake.names(kind, Some(&shared())).into_iter().map(|name| format!("{} {name}", kind.kind)).collect::<Vec<_>>();
    kinds().iter().flat_map(names).filter(|name| name.contains(label)).collect()
}

fn object(world: &World, kind: &Resource, name: &str) -> Value {
    world.fake.object(kind, Some(&shared()), name).unwrap_or_else(|| panic!("no {} {name}: {:?}", kind.kind, world.fake.names(kind, Some(&shared()))))
}

fn recorded(run: &[u8]) -> Value {
    serde_json::from_slice::<Value>(run).unwrap()["label"].clone()
}

#[tokio::test]
async fn the_apps_of_a_stage_deployed_at_once_share_its_namespace_and_nothing_else_there() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let fake = &world.fake;
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            let (todo, billing) = (version(&world, FIRST, "1.0.0"), version(&world, SECOND, "2.0.0"));
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &todo), item(1, BILLING, BILLING_LABEL, &billing)]).await;
            until("both healthy", || healthy(&driver, TODO, FIRST) && healthy(&driver, BILLING, SECOND)).await;
            assert_eq!(namespaces(&world), [shared()]);
            let labels = || fake.object(&Resource::namespaces(), None, &shared()).unwrap()["metadata"]["labels"].clone();
            let named = |labels: &Value| ["project", "stage", "stage-id", "role", "install"].map(|of| labels[format!("deploy.telo.run/{of}")].clone());
            assert_eq!(named(&labels()), ["acme", "production", STAGE, "environment", "acme"].map(Value::from));

            // Everything of an app is named after it, and selects and carries its label; the rest is the namespace's.
            let (app, pods) = (format!("app-{TODO_LABEL}"), json!({ "deploy.telo.run/workload": "app", APP_LABEL: TODO_LABEL }));
            let workload = object(&world, &Resource::deployments(), &app);
            assert_eq!(workload["spec"]["selector"]["matchLabels"], pods);
            let template = &workload["spec"]["template"]["metadata"]["labels"];
            assert_eq!((&template[APP_LABEL], &template[MACHINE_LABEL]), (&json!(TODO_LABEL), &json!(world.machine)));
            assert_eq!(object(&world, &Resource::services(), &app)["spec"]["selector"], pods);
            for policy in ["egress", "routed"] {
                assert_eq!(object(&world, &Resource::network_policies(), &format!("{app}-{policy}"))["spec"]["podSelector"]["matchLabels"], pods);
            }
            let deny = json!({ "podSelector": {}, "policyTypes": ["Ingress", "Egress"] });
            assert_eq!(object(&world, &Resource::network_policies(), "deny-all")["spec"], deny);
            let shared_by_both: Vec<String> = kinds()
                .iter()
                .flat_map(|kind| fake.names(kind, Some(&shared())))
                .filter(|name| !name.starts_with(&app) && !name.starts_with(&format!("app-{BILLING_LABEL}")))
                .collect();
            assert_eq!(shared_by_both, ["copies", "deny-all"]);

            // What one app's pods write is read for it alone.
            let one = |id: &str| driver.environment(id).unwrap().instances.iter().map(|one| one.label.clone()).collect::<Vec<_>>();
            assert!(one(TODO).len() == 1 && one(BILLING).len() == 1);
            for (id, label) in [(TODO, TODO_LABEL), (BILLING, BILLING_LABEL)] {
                let pods = fake.names(&Resource::pods(), Some(&shared()));
                let pod = pods.iter().find(|name| name.starts_with(&format!("app-{label}-"))).unwrap();
                // Called as in a namespace of its own.
                assert_eq!(one(id), [pod.replace(&format!("-{label}"), "")]);
                fake.log(&shared(), pod, "2026-12-07T10:00:01Z", &format!("of {id}"));
            }
            let told = reported(&world, &driver, &context).await;
            assert_eq!(told.environments.iter().map(|one| one.instances.len()).collect::<Vec<_>>(), [1, 1]);
            let instances = Some(one(TODO));
            let request = OutputRequest { environment_id: TODO.into(), follow: false, since: None, until: None, tail: None, instances };
            let mut output = driver.output(request).await;
            let Some(Output::Line { bytes, instance, .. }) = output.recv().await else { panic!("no line") };
            assert_eq!((bytes.as_slice(), &instance), (format!("of {TODO}").as_bytes(), &one(TODO)[0]));
            assert!(matches!(output.recv().await, Some(Output::End(..))));

            // A host that passes from one app to the other has a certificate of its own there.
            let certificate = |label: &str, host: &str| {
                let names = fake.names(&Resource::ingresses(), Some(&shared())).into_iter().filter(|name| name.contains(label));
                let mut entries = names.flat_map(|name| object(&world, &Resource::ingresses(), &name)["spec"]["tls"].as_array().unwrap().clone());
                entries.find(|entry| entry["hosts"] == json!([host])).map(|entry| entry["secretName"].as_str().unwrap().to_owned())
            };
            let before = certificate(TODO_LABEL, "todo.example.com").unwrap();
            // codeql[rust/cleartext-logging] the name of a Secret of a fake cluster, not what it holds.
            assert!(before.starts_with(&format!("{app}-tls-")), "{before}");
            let (mut left, mut given) = (item(2, TODO, TODO_LABEL, &todo), item(2, BILLING, BILLING_LABEL, &billing));
            given.routes.append(&mut left.routes);
            give(&driver, &context, [left, given]).await;
            until("the host passed", || certificate(BILLING_LABEL, "todo.example.com").is_some()).await;
            assert_eq!(certificate(BILLING_LABEL, "todo.example.com").unwrap(), before.replace(TODO_LABEL, BILLING_LABEL));

            let pruned = |kind: &Resource| !fake.names(kind, Some(&shared())).iter().any(|name| name.contains(TODO_LABEL));
            until("what routed the first gone", || pruned(&Resource::services()) && pruned(&Resource::ingresses())).await;

            // Renamed, the namespace has two other labels, whichever of its apps is told of it first.
            fake.clear_writes();
            let mut renamed = item(3, TODO, TODO_LABEL, &todo);
            (renamed.names.project, renamed.names.stage, renamed.routes) = ("acme-web".into(), "live".into(), Vec::new());
            give(&driver, &context, [renamed]).await;
            until("the labels follow", || named(&labels())[..2] == ["acme-web", "live"].map(Value::from)).await;
            driver.reconcile();
            sleep(Duration::from_millis(300)).await;
            let written: Vec<String> = super::driver_tests::writes(fake).into_iter().filter(|write| !write.contains("/telo-state/")).collect();
            // A namespace applied has the agent's binding there applied after it, which changes nothing.
            assert!(written.len() == 2 && written[0] == format!("PATCH /api/v1/namespaces/{}", shared()) && written[1].ends_with("/rolebindings/agent"), "{written:?}");
            assert_eq!(namespaces(&world), [shared()]);
        })
        .await;
}

#[tokio::test]
async fn a_stage_s_namespace_is_there_while_an_app_or_a_kept_volume_is_and_a_deployment_waits_while_it_goes() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let fake = &world.fake;
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            // A first deployment that fails leaves it, and nothing of its own.
            *world.workloads.status.borrow_mut() = Rc::new(|metadata| match metadata["annotations"][DEPLOYMENT_ANNOTATION] == FIRST {
                true => json!({ "phase": "Pending", "containerStatuses": [{ "name": "app",
                    "state": { "waiting": { "reason": "InvalidImageName", "message": "no image" } } }] }),
                false => running(true),
            });
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &version(&world, FIRST, "1.0.0"))]).await;
            until("it failed", || ended(&driver, TODO, FIRST, DeploymentProgress::Failed)).await;
            until("nothing of it there", || of_app(&world, TODO_LABEL).is_empty()).await;
            driver.reconcile();
            sleep(Duration::from_millis(300)).await;
            let there = fake.object(&Resource::namespaces(), None, &shared()).unwrap();
            assert_eq!(there["metadata"]["labels"]["deploy.telo.run/project"], "acme");

            // Two apps, one of which keeps a volume.
            let (todo, billing) = (writing(version(&world, SECOND, "1.1.0")), version(&world, "dpl_cccccccccc", "2.0.0"));
            let both = vec![DesiredEnvironment::Present(item(2, TODO, TODO_LABEL, &todo)), DesiredEnvironment::Present(item(1, BILLING, BILLING_LABEL, &billing))];
            take(&driver, &context, &answer(2, both, vec![DesiredVolume::Present(volume(TODO))])).await;
            until("both healthy", || healthy(&driver, TODO, SECOND) && healthy(&driver, BILLING, "dpl_cccccccccc")).await;
            assert_eq!(fake.names(&Resource::persistent_volume_claims(), Some(&shared())), [format!("app-{TODO_LABEL}-volume-34955c5030f2bc7b")]);
            assert_eq!(driver.volume(VOLUME).unwrap().state, VolumeState::Ready);

            // One goes: the other's objects stay as they are.
            let beside = of_app(&world, TODO_LABEL);
            take(&driver, &context, &answer(3, vec![absent(BILLING, 2)], Vec::new())).await;
            until("nothing of the first there", || of_app(&world, BILLING_LABEL).is_empty() && driver.environment(BILLING).is_none()).await;
            until("its record gone", || driver.places.get(BILLING).is_none()).await;
            assert_eq!(of_app(&world, TODO_LABEL), beside);
            // The other goes, and its volume stays: so does the namespace, which still denies all.
            take(&driver, &context, &answer(4, vec![absent(TODO, 3)], Vec::new())).await;
            until("its claim alone", || of_app(&world, TODO_LABEL) == [format!("PersistentVolumeClaim app-{TODO_LABEL}-volume-34955c5030f2bc7b")]).await;
            assert_eq!(fake.names(&Resource::network_policies(), Some(&shared())), ["copies", "deny-all"]);

            // The volume goes, and with it the namespace; an app deployed meanwhile has it again once it is gone.
            let gone = DesiredVolume::Absent(AbsentVolume { volume_id: VOLUME.into(), generation: 2 });
            take(&driver, &context, &answer(5, Vec::new(), vec![gone])).await;
            until("the namespace gone", || namespaces(&world).is_empty()).await;
            until("its record gone", || driver.places.get(TODO).is_none()).await;
            let mut going = there.clone();
            going["metadata"]["deletionTimestamp"] = json!("2026-12-07T10:00:00Z");
            fake.put(&Resource::namespaces(), None, going);
            give(&driver, &context, [item(3, BILLING, BILLING_LABEL, &Deployment { id: "dpl_dddddddddd".into(), ..billing.clone() })]).await;
            until("it is placed", || driver.places.get(BILLING).is_some()).await;
            sleep(Duration::from_millis(300)).await;
            assert_eq!(of_app(&world, BILLING_LABEL), Vec::<String>::new());
            fake.remove(&Resource::namespaces(), None, &shared());
            until("it is healthy", || healthy(&driver, BILLING, "dpl_dddddddddd")).await;
        })
        .await;
}

/// The version of an app that asks for namespace access, or can do without.
fn asking(world: &World, id: &str, number: &str, optional: bool) -> Deployment {
    let mut need = access(json!([rule("queues")]));
    (need["path"], need["optional"]) = (json!("cluster"), json!(optional));
    let (bytes, closure) = closure_needing(number, &json!({}), &json!({ "needs": [need] }));
    world.serves([(bytes, closure.clone())]);
    deployment(id, &closure)
}

#[tokio::test]
async fn an_app_stays_where_it_was_first_deployed_and_has_a_namespace_of_its_own_where_it_has_access_to_it() {
    let world = world(true).await;
    api_server_answers(&world);
    let own = |label: &str| format!("telo-app-{label}");
    let (todo, billing) = (version(&world, FIRST, "1.0.0"), version(&world, SECOND, "2.0.0"));
    // Under a chart from before, and beside a control plane that says no stage.
    let before = LocalSet::new();
    before
        .run_until(async {
            let (driver, context) = agent_of(&world, parts(&world, AGENT_IMAGE).await).await;
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &todo)]).await;
            until("the first healthy", || healthy(&driver, TODO, FIRST)).await;
        })
        .await;
    drop(before);
    let chart_before = LocalSet::new();
    chart_before
        .run_until(async {
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            give(&driver, &context, [PresentEnvironment { stage_id: None, ..item(1, BILLING, BILLING_LABEL, &billing) }]).await;
            until("the second healthy", || healthy(&driver, BILLING, SECOND)).await;
            assert_eq!(namespaces(&world), [own(BILLING_LABEL), own(TODO_LABEL)]);
        })
        .await;
    drop(chart_before);
    LocalSet::new()
        .run_until(async {
            let fake = &world.fake;
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            allow(&driver, &context, &[PROJECT]);
            // Both are of the stage now, and roll out where they are: nothing of theirs is changed before.
            until("the network check passed", || matches!(driver.gate(), super::driver::Gate::Passed(_))).await;
            fake.clear_writes();
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &todo), item(1, BILLING, BILLING_LABEL, &billing)]).await;
            until("the second's stage known", || {
                let held = context.holdings.environments.get(BILLING);
                held.is_some() && healthy(&driver, BILLING, SECOND) && healthy(&driver, TODO, FIRST)
            })
            .await;
            driver.reconcile();
            sleep(Duration::from_millis(300)).await;
            assert!(!fake.writes().iter().any(|write| write.contains("telo-app-") || write.contains("telo-stage-")), "{:?}", fake.writes());
            let next = |id: &str, of: &Deployment| Deployment { id: id.into(), ..of.clone() };
            give(&driver, &context, [item(2, TODO, TODO_LABEL, &next("dpl_cccccccccc", &todo)), item(2, BILLING, BILLING_LABEL, &next("dpl_dddddddddd", &billing))]).await;
            until("both again", || healthy(&driver, TODO, "dpl_cccccccccc") && healthy(&driver, BILLING, "dpl_dddddddddd")).await;
            assert_eq!(namespaces(&world), [own(BILLING_LABEL), own(TODO_LABEL)]);
            for id in [TODO, BILLING] {
                assert!(recorded(&world.ledger.read(Kind::Run, id).await.unwrap().unwrap()).is_string());
            }

            // Of two that come after, one asks for the access, and one only once it runs in the stage's namespace.
            let (operator, reports) = ("env_cccccccccc", "env_dddddddddd");
            let asks = asking(&world, "dpl_eeeeeeeeee", "3.0.0", false);
            let plain = version(&world, "dpl_ffffffffff", "4.0.0");
            give(&driver, &context, [item(1, operator, "operator-product-h5d8w3", &asks), item(1, reports, "reports-production-x1", &plain)]).await;
            until("both healthy", || healthy(&driver, operator, "dpl_eeeeeeeeee") && healthy(&driver, reports, "dpl_ffffffffff")).await;
            assert_eq!(namespaces(&world), [own(BILLING_LABEL), own("operator-product-h5d8w3"), own(TODO_LABEL), shared()]);
            assert!(fake.object(&Resource::service_accounts(), Some(&own("operator-product-h5d8w3")), "app").is_some());
            assert_eq!(
                recorded(&world.ledger.read(Kind::Run, reports).await.unwrap().unwrap()),
                json!({ "app": "reports-production-x1", "namespace": shared(), "stageId": STAGE })
            );
            let adds = asking(&world, "dpl_gggggggggg", "4.1.0", false);
            give(&driver, &context, [item(2, reports, "reports-production-x1", &adds)]).await;
            until("it is refused", || ended(&driver, reports, "dpl_gggggggggg", DeploymentProgress::Failed)).await;
            let refused = driver.environment(reports).unwrap().deployment.unwrap().outcome.unwrap();
            assert_eq!((refused.code.as_str(), refused.message.as_str()), ("inputs_missing", "The app needs values it does not have in this stage."));
            assert_eq!(
                refused.detail.as_deref(),
                Some("cluster (Kubernetes.NamespaceAccess): this app runs in its stage's namespace, where namespace access is not given: deploy it as a new app")
            );
            assert_eq!(driver.environment(reports).unwrap().serving.unwrap().deployment_id, "dpl_ffffffffff");
            give(&driver, &context, [item(3, reports, "reports-production-x1", &asking(&world, "dpl_hhhhhhhhhh", "4.2.0", true))]).await;
            until("it goes on without", || healthy(&driver, reports, "dpl_hhhhhhhhhh")).await;
            let pod = object(&world, &Resource::deployments(), "app-reports-production-x1")["spec"]["template"]["spec"].clone();
            assert_eq!(pod["serviceAccountName"], Value::Null);
        })
        .await;
}

#[tokio::test]
async fn an_app_finds_its_kept_volume_after_the_agent_was_torn_down_wherever_it_was() {
    for (shares, expected) in [(true, shared()), (false, format!("telo-app-{TODO_LABEL}"))] {
        let mut world = world(true).await;
        api_server_answers(&world);
        let lock = world.lock.take().unwrap();
        let volumes = || vec![DesiredVolume::Present(volume(TODO))];
        let first = writing(version(&world, FIRST, "1.0.0"));
        let claims = |world: &World| world.fake.names(&Resource::persistent_volume_claims(), Some(&expected));
        let local = LocalSet::new();
        local
            .run_until(async {
                let mut parts = sharing(&world).await;
                parts.settings.stage_namespaces = shares;
                let (driver, context) = agent_of(&world, parts).await;
                let items = vec![DesiredEnvironment::Present(item(1, TODO, TODO_LABEL, &first))];
                take(&driver, &context, &answer(1, items, volumes())).await;
                until("the version healthy", || healthy(&driver, TODO, FIRST)).await;
            })
            .await;
        drop(local);
        let claim = claims(&world);
        assert_eq!(claim.len(), 1);
        tear_down(&world, lock, false).await;
        assert!(world.ledger.read(Kind::Run, TODO).await.unwrap().is_none());
        assert_eq!((namespaces(&world), claims(&world)), (vec![expected.clone()], claim.clone()));
        // Enrolled again, the chart's the newest, its last version asks for access it can do without.
        LocalSet::new()
            .run_until(async {
                let (driver, context) = agent_of(&world, sharing(&world).await).await;
                let items = vec![DesiredEnvironment::Present(item(1, TODO, TODO_LABEL, &writing(asking(&world, SECOND, "1.1.0", true))))];
                take(&driver, &context, &answer(1, items, volumes())).await;
                until("it is healthy again", || healthy(&driver, TODO, SECOND)).await;
                assert_eq!((namespaces(&world), claims(&world)), (vec![expected.clone()], claim.clone()));
            })
            .await;
    }
}

#[tokio::test]
async fn a_kill_as_an_app_is_placed_or_leaves_is_the_same_step_again() {
    let world = world(true).await;
    let todo = version(&world, FIRST, "1.0.0");
    let dying = async |at: &'static str, item: DesiredEnvironment, dead: &dyn Fn() -> bool| {
        let local = LocalSet::new();
        let reached = Rc::new(std::cell::Cell::new(false));
        local
            .run_until(async {
                let mut parts = sharing(&world).await;
                let dies = Rc::clone(&reached);
                parts.faults = Faults::at(move |point| point == at && { dies.set(true); true });
                let (driver, context) = agent_of(&world, parts).await;
                take(&driver, &context, &answer(1, vec![item], Vec::new())).await;
                until(at, || reached.get()).await;
                assert!(dead(), "{at}");
            })
            .await;
    };
    let present = || DesiredEnvironment::Present(item(1, TODO, TODO_LABEL, &todo));
    dying("place.recorded", present(), &|| namespaces(&world).is_empty()).await;
    // Another agent goes on where the record says, whatever its chart.
    let local = LocalSet::new();
    local
        .run_until(async {
            let (driver, _context) = agent_of(&world, parts(&world, AGENT_IMAGE).await).await;
            until("it is healthy", || healthy(&driver, TODO, FIRST)).await;
            assert_eq!(namespaces(&world), [shared()]);
        })
        .await;
    drop(local);
    dying("place.left", absent(TODO, 2), &|| namespaces(&world) == [shared()] && of_app(&world, TODO_LABEL).iter().all(|name| name.starts_with("Pod"))).await;
    dying("place.namespace_removed", absent(TODO, 2), &|| namespaces(&world).is_empty()).await;
    assert!(world.ledger.read(Kind::Run, TODO).await.unwrap().is_some());
    LocalSet::new()
        .run_until(async {
            let (driver, _context) = agent_of(&world, sharing(&world).await).await;
            until("its record gone", || driver.places.get(TODO).is_none()).await;
            assert!(world.ledger.read(Kind::Run, TODO).await.unwrap().is_none());
            assert!(namespaces(&world).is_empty());
        })
        .await;
}

#[tokio::test]
async fn a_claim_no_record_names_keeps_the_namespace_of_a_stage_whose_last_app_goes() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let fake = &world.fake;
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &version(&world, FIRST, "1.0.0"))]).await;
            until("it is healthy", || healthy(&driver, TODO, FIRST)).await;
            // As an agent enrolled again finds the volume of an app that is not deployed here now.
            let scope = Place::Own(BILLING_LABEL.into()).scope();
            let claim = json!({ "metadata": { "name": "kept", "labels": { MACHINE_LABEL: world.machine, "deploy.telo.run/scope": scope } } });
            fake.put(&Resource::persistent_volume_claims(), Some(&shared()), claim);
            take(&driver, &context, &answer(2, vec![absent(TODO, 2)], Vec::new())).await;
            until("its record gone", || driver.places.get(TODO).is_none()).await;
            assert_eq!(fake.names(&Resource::persistent_volume_claims(), Some(&shared())), ["kept"]);
        })
        .await;
}

#[tokio::test]
async fn a_volume_s_copy_runs_beside_its_own_app_s_instance_and_goes_with_the_app() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            let todo = writing(version(&world, FIRST, "1.0.0"));
            let billing = version(&world, SECOND, "2.0.0");
            let both = vec![DesiredEnvironment::Present(item(1, TODO, TODO_LABEL, &todo)), DesiredEnvironment::Present(item(1, BILLING, BILLING_LABEL, &billing))];
            take(&driver, &context, &answer(1, both, vec![DesiredVolume::Present(volume(TODO))])).await;
            until("both healthy", || healthy(&driver, TODO, FIRST) && healthy(&driver, BILLING, SECOND)).await;
            let copy = VolumeCopy { id: "vcp_aaaaaaaaaa".into(), role: CopyRole::Send, round: 1, r#final: false };
            let copied = PresentVolume { generation: 2, copy: Some(copy), ..volume(TODO) };
            take(&driver, &context, &answer(2, Vec::new(), vec![DesiredVolume::Present(copied)])).await;
            let job = format!("app-{TODO_LABEL}-copy-34955c5030f2bc7b");
            until("the copy's Job", || world.fake.names(&Resource::jobs(), Some(&shared())) == [job.clone()]).await;
            let made = object(&world, &Resource::jobs(), &job);
            let affinity = &made["spec"]["template"]["spec"]["affinity"]["podAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"][0];
            assert_eq!(affinity["labelSelector"]["matchLabels"], json!({ "deploy.telo.run/workload": "app", APP_LABEL: TODO_LABEL }));
            // Made and followed to its end.
            let disks = Rc::new(tempfile::tempdir().unwrap());
            let claim = format!("app-{TODO_LABEL}-volume-34955c5030f2bc7b");
            std::fs::create_dir_all(disks.path().join(claim).join("files")).unwrap();
            let jobs = Rc::new(RefCell::new(Vec::new()));
            tokio::task::spawn_local(copy_kubelet(Rc::clone(&world.fake), disks, std::sync::Arc::clone(&world.plane), None, jobs));
            until("the round sent", || driver.volume(VOLUME).and_then(|view| view.copy).is_some_and(|copy| copy.round == 1 && copy.complete)).await;

            // One an agent that ended left goes with its app.
            until("the Job removed", || world.fake.names(&Resource::jobs(), Some(&shared())).is_empty()).await;
            let mut left = made.clone();
            left["metadata"]["name"] = json!(format!("{job}-left"));
            world.fake.put(&Resource::jobs(), Some(&shared()), left);
            let gone = DesiredVolume::Absent(AbsentVolume { volume_id: VOLUME.into(), generation: 3 });
            take(&driver, &context, &answer(3, vec![absent(TODO, 2)], vec![gone])).await;
            until("its record gone", || driver.places.get(TODO).is_none()).await;
            until("its pods gone", || of_app(&world, TODO_LABEL).iter().all(|name| name.contains("copy") && !name.starts_with("Job"))).await;
            assert!(healthy(&driver, BILLING, SECOND) && namespaces(&world) == [shared()]);
        })
        .await;
}

/// A ledger that answers the next `torn` records saying where `TODO` is with an error, each written or `lost`.
struct Torn {
    kept: Rc<dyn Ledger>,
    torn: Rc<Cell<u32>>,
    lost: bool,
}

impl Ledger for Torn {
    fn ids(&self, kind: Kind) -> Work<'_, Result<Vec<String>, LedgerError>> {
        self.kept.ids(kind)
    }

    fn read<'a>(&'a self, kind: Kind, id: &'a str) -> Work<'a, Result<Option<Vec<u8>>, LedgerError>> {
        self.kept.read(kind, id)
    }

    fn write<'a>(&'a self, kind: Kind, id: &'a str, document: Vec<u8>) -> Work<'a, Result<(), LedgerError>> {
        let tears = kind == Kind::Run && id == TODO && self.torn.get() > 0 && recorded(&document).is_object();
        if tears {
            self.torn.set(self.torn.get() - 1);
        }
        Box::pin(async move {
            if !(tears && self.lost) {
                self.kept.write(kind, id, document).await?;
            }
            match tears {
                true => Err(LedgerError("no answer came".to_owned())),
                false => Ok(()),
            }
        })
    }

    fn remove<'a>(&'a self, kind: Kind, id: &'a str) -> Work<'a, Result<(), LedgerError>> {
        self.kept.remove(kind, id)
    }
}

#[tokio::test]
async fn a_place_whose_write_was_answered_an_error_keeps_the_stage_s_namespace_when_the_app_beside_it_goes() {
    let mut world = world(true).await;
    let torn = Rc::new(Cell::new(0));
    world.ledger = Rc::new(Torn { kept: Rc::clone(&world.ledger), torn: Rc::clone(&torn), lost: false });
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            give(&driver, &context, [item(1, BILLING, BILLING_LABEL, &version(&world, SECOND, "2.0.0"))]).await;
            until("the neighbour healthy", || healthy(&driver, BILLING, SECOND)).await;
            // Once as its record is also written without the place, once as nothing else of it changed.
            torn.set(2);
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &version(&world, FIRST, "1.0.0"))]).await;
            until("it is healthy", || healthy(&driver, TODO, FIRST)).await;
            assert_eq!(torn.get(), 0);
            assert!(driver.places.get(TODO).is_some());
            take(&driver, &context, &answer(2, vec![absent(BILLING, 2)], Vec::new())).await;
            until("the neighbour's record gone", || driver.places.get(BILLING).is_none()).await;
            assert_eq!(namespaces(&world), [shared()]);
            assert!(healthy(&driver, TODO, FIRST));
        })
        .await;
}

#[tokio::test]
async fn an_app_whose_place_was_never_written_names_the_namespace_for_its_neighbour_and_does_not_keep_it() {
    let mut world = world(true).await;
    let torn = Rc::new(Cell::new(u32::MAX));
    world.ledger = Rc::new(Torn { kept: Rc::clone(&world.ledger), torn: Rc::clone(&torn), lost: true });
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &version(&world, FIRST, "1.0.0"))]).await;
            until("its record was not written", || torn.get() < u32::MAX).await;
            let mut renamed = item(1, BILLING, BILLING_LABEL, &version(&world, SECOND, "2.0.0"));
            (renamed.names.project, renamed.names.stage) = ("acme-web".into(), "live".into());
            give(&driver, &context, [renamed]).await;
            until("the neighbour healthy", || healthy(&driver, BILLING, SECOND)).await;
            assert_eq!(namespaces(&world), [shared()]);
            take(&driver, &context, &answer(2, vec![absent(BILLING, 2)], Vec::new())).await;
            until("the neighbour's record gone", || driver.places.get(BILLING).is_none()).await;
            assert_eq!(namespaces(&world), Vec::<String>::new());
        })
        .await;
}

#[tokio::test]
async fn a_record_not_held_in_memory_keeps_the_namespace_it_names() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            give(&driver, &context, [item(1, BILLING, BILLING_LABEL, &version(&world, SECOND, "2.0.0"))]).await;
            until("it is healthy", || healthy(&driver, BILLING, SECOND)).await;
            // As one is whose write was answered an error, before its app is looked at again.
            let place = Place::Stage(InStage { app: TODO_LABEL.into(), namespace: shared(), stage_id: STAGE.into() });
            write_document(&*world.ledger, Kind::Run, TODO, &ClusterRun { place: Some(place), ..ClusterRun::default() }).await.unwrap();
            take(&driver, &context, &answer(2, vec![absent(BILLING, 2)], Vec::new())).await;
            until("its record gone", || driver.places.get(BILLING).is_none()).await;
            assert_eq!(namespaces(&world), [shared()]);
        })
        .await;
}

/// Lets the time a version is given to start pass at once.
async fn pass_the_start_of(deployment: &Deployment) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(deployment.timeouts.start_seconds + 1) + HEALTHY_FOR).await;
    tokio::time::resume();
}

/// The code and detail a deployment of `id` failed with.
fn failure(driver: &Kubernetes, id: &str) -> (String, String) {
    let outcome = driver.environment(id).unwrap().deployment.unwrap().outcome.unwrap();
    (outcome.code, outcome.detail.unwrap())
}

#[tokio::test]
async fn a_deployment_whose_stage_s_namespace_is_not_gone_in_the_time_it_is_given_to_start_fails_naming_it() {
    let world = world(true).await;
    LocalSet::new()
        .run_until(async {
            let going = json!({ "metadata": { "name": shared(), "deletionTimestamp": "2026-12-07T10:00:00Z" } });
            world.fake.put(&Resource::namespaces(), None, going);
            let (driver, context) = agent_of(&world, sharing(&world).await).await;
            let todo = version(&world, FIRST, "1.0.0");
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &todo)]).await;
            until("it is placed", || driver.places.get(TODO).is_some()).await;
            sleep(Duration::from_millis(300)).await;
            assert!(ended(&driver, TODO, FIRST, DeploymentProgress::Applying));
            pass_the_start_of(&todo).await;
            until("it failed", || ended(&driver, TODO, FIRST, DeploymentProgress::Failed)).await;
            let why = format!("the namespace {} is still being deleted", shared());
            assert_eq!(failure(&driver, TODO), ("rollout_timeout".to_owned(), why));
        })
        .await;
}

#[tokio::test]
async fn a_stage_keeps_its_copies_while_the_secrets_cannot_be_read_and_a_deployment_waits_for_them_saying_so() {
    let world = world(true).await;
    let with_tls = async || {
        let mut parts = sharing(&world).await;
        parts.settings.routing.ingress_tls_secret = Some("ingress-tls".into());
        parts
    };
    let tls = json!({ "metadata": { "name": "ingress-tls" }, "type": "kubernetes.io/tls", "data": { "tls.crt": "eA==", "tls.key": "eA==" } });
    let copy = || world.fake.object(&Resource::secrets(), Some(&shared()), EDGE_TLS_SECRET);
    let todo = version(&world, FIRST, "1.0.0");
    world.fake.put(&Resource::secrets(), Some(OWN), tls.clone());
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, with_tls().await).await;
            give(&driver, &context, [item(1, TODO, TODO_LABEL, &todo)]).await;
            until("it is healthy", || healthy(&driver, TODO, FIRST)).await;
        })
        .await;
    world.fake.remove(&Resource::secrets(), Some(OWN), "ingress-tls");
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, with_tls().await).await;
            let next = version(&world, SECOND, "1.1.0");
            give(&driver, &context, [item(2, TODO, TODO_LABEL, &next)]).await;
            until("the network check passed", || matches!(driver.gate(), super::driver::Gate::Passed(_))).await;
            driver.reconcile();
            sleep(Duration::from_millis(300)).await;
            assert!(ended(&driver, TODO, SECOND, DeploymentProgress::Applying));
            assert!(copy().is_some());
            let reports = || {
                let view = driver.environment(TODO).unwrap();
                (view.health, view.replicas.ready, view.serving.unwrap().deployment_id)
            };
            let runs = (EnvironmentHealth::Healthy, 1, FIRST.to_owned());
            assert_eq!(reports(), runs);
            pass_the_start_of(&next).await;
            until("it failed", || ended(&driver, TODO, SECOND, DeploymentProgress::Failed)).await;
            let (code, detail) = failure(&driver, TODO);
            assert_eq!(code, "rollout_timeout");
            assert!(detail.starts_with("the Secrets its namespace is given copies of are not read: Secret ingress-tls"), "{detail}");
            assert!(copy().is_some());
            assert_eq!(reports(), runs);

            // The read is tried again, and what waits for it goes on.
            world.fake.put(&Resource::secrets(), Some(OWN), tls.clone());
            driver.reconcile();
            give(&driver, &context, [item(3, TODO, TODO_LABEL, &version(&world, "dpl_cccccccccc", "1.2.0"))]).await;
            until("the next healthy", || healthy(&driver, TODO, "dpl_cccccccccc")).await;
        })
        .await;
}

const THIRD: &str = "dpl_cccccccccc";

/// What a stage's apps are given copies of, and an agent that is gone when this answers left them: the first asleep,
/// the second running. The Secret they are copied from is gone by then.
async fn left_by_an_agent(world: &World, loopback: Loopback) -> Deployment {
    let ((first, sleeps), (second, runs)) = (version_with_a_port(FIRST, "1.0.0"), version_with_a_port(SECOND, "2.0.0"));
    world.serves([sleeps, runs]);
    pods_come_up(world, loopback, |_| running(true));
    let tls = json!({ "metadata": { "name": "ingress-tls" }, "type": "kubernetes.io/tls", "data": { "tls.crt": "eA==", "tls.key": "eA==" } });
    world.fake.put(&Resource::secrets(), Some(OWN), tls);
    LocalSet::new()
        .run_until(async {
            let instances = instances(loopback, FIRST).await;
            let (driver, context) = agent_of(world, sharing_activated(world, loopback).await).await;
            give(&driver, &context, [sleeper(1, &first), item(1, BILLING, BILLING_LABEL, &second)]).await;
            until("both healthy", || healthy(&driver, TODO, FIRST) && healthy(&driver, BILLING, SECOND)).await;
            instances.idle.set(1000);
            until("the first sleeps", || is_asleep(&driver)).await;
        })
        .await;
    world.fake.remove(&Resource::secrets(), Some(OWN), "ingress-tls");
    first
}

async fn sharing_activated(world: &World, loopback: Loopback) -> Parts {
    let mut parts = activating(world, AGENT_IMAGE, "telo-agent-x2k8p", &loopback.agent()).await;
    (parts.settings.stage_namespaces, parts.settings.routing.ingress_tls_secret) = (true, Some("ingress-tls".into()));
    parts
}

fn sleeper(generation: u64, deployment: &Deployment) -> PresentEnvironment {
    PresentEnvironment { scale_to_zero: Some(true), ..item(generation, TODO, TODO_LABEL, deployment) }
}

fn is_asleep(driver: &Kubernetes) -> bool {
    driver.environment(TODO).is_some_and(|view| view.scaled_to_zero == Some(true))
}

#[tokio::test]
async fn an_agent_that_comes_again_without_the_secrets_starts_and_scales_what_is_in_a_stage_s_namespace() {
    let (world, loopback) = (world(true).await, Loopback(51));
    left_by_an_agent(&world, loopback).await;
    LocalSet::new()
        .run_until(async {
            let _instances = instances(loopback, FIRST).await;
            let (driver, context) = agent_of(&world, sharing_activated(&world, loopback).await).await;
            until("the first is seen asleep", || is_asleep(&driver)).await;
            let billing = || driver.environment(BILLING).unwrap_or_default();
            until("the second is seen healthy", || billing().health == EnvironmentHealth::Healthy).await;

            let slice = object(&world, &Resource::endpoint_slices(), &format!("app-{TODO_LABEL}-activator"));
            let address = slice["endpoints"][0]["addresses"][0].as_str().unwrap();
            let at = format!("{address}:{}", slice["ports"][0]["port"]).parse().unwrap();
            let answer = tokio::task::spawn_local(connect(at));
            until("the connection is answered", || answer.is_finished()).await;
            assert_eq!(answer.await.unwrap(), FIRST);

            let second = version_with_a_port(SECOND, "2.0.0").0;
            give(&driver, &context, [PresentEnvironment { replicas: 2, ..item(2, BILLING, BILLING_LABEL, &second) }]).await;
            until("two of the second", || billing().replicas.ready == 2).await;
        })
        .await;
}

#[tokio::test]
async fn a_deployment_into_a_sleeping_app_waits_for_the_secrets_no_longer_than_it_is_given_to_start() {
    let (world, loopback) = (world(true).await, Loopback(52));
    let first = left_by_an_agent(&world, loopback).await;
    let (next, closure) = version_with_a_port(THIRD, "1.1.0");
    world.serves([closure]);
    LocalSet::new()
        .run_until(async {
            let (driver, context) = agent_of(&world, sharing_activated(&world, loopback).await).await;
            give(&driver, &context, [sleeper(2, &next)]).await;
            until("the network check passed", || matches!(driver.gate(), super::driver::Gate::Passed(_))).await;
            sleep(Duration::from_millis(300)).await;
            assert!(ended(&driver, TODO, &next.id, DeploymentProgress::Applying));
            pass_the_start_of(&next).await;
            until("it failed", || ended(&driver, TODO, &next.id, DeploymentProgress::Failed)).await;
            let (code, detail) = failure(&driver, TODO);
            assert_eq!(code, "rollout_timeout");
            assert!(detail.starts_with("the Secrets its namespace is given copies of are not read: Secret ingress-tls"), "{detail}");
            assert_eq!(driver.environment(TODO).unwrap().serving.unwrap().deployment_id, first.id);
        })
        .await;
}
