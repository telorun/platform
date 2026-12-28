//! Seeding a need offering: the provisioner deployed once and registered once it is healthy, against a registry of the
//! test's own and a fake agent.

mod support;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};

use aws_lc_rs::digest::{digest, SHA256};
use serde_json::{json, Value};
use support::{enrolled_agent, free_port, released, state_dir, text, Client, Fake, Options, Running, Working};
use telo_agent_protocol::fake_agent::{FakeAgentOptions, Scripted};
use telo_agent_protocol::{ApplicationContract, Outcome, NEED_CLAIMS_FEATURE};
use telo_control_plane::error::Failure;
use telo_control_plane::host::Faults;
use telo_control_plane::model::seeded_offerings::{record_seed, SeedSource};
use telo_control_plane::seeding::tend;
use telo_control_plane::{in_read, in_write, values};
use telorun_http_transport::http::Method;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

const REPOSITORY: &str = "ghcr.io/telorun/provisioners/postgres";
const MANIFEST: &[u8] = b"kind: Telo.Application\nmetadata: { name: PostgresProvisioner }\n";
const MINUTE: i64 = 60_000;

thread_local! {
    /// What the seeding warned of, in the test of this thread.
    static WARNINGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Warnings(AtomicU64);

struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Warnings {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event() && *metadata.level() <= Level::WARN && metadata.target().ends_with("::seeding")
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.0.fetch_add(1, Ordering::Relaxed).max(1))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        // An error is a step that will be taken again, and not what a person is told.
        if *event.metadata().level() == Level::WARN {
            let mut message = Message(String::new());
            event.record(&mut message);
            WARNINGS.with_borrow_mut(|warnings| warnings.push(message.0));
        }
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

fn warnings() -> Vec<String> {
    WARNINGS.with_borrow(Clone::clone)
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", telo_control_plane::random::hex(digest(&SHA256, bytes).as_ref()))
}

fn source() -> String {
    let pin = telorun_deploy_protocol::encode_base64url(digest(&SHA256, MANIFEST).as_ref());
    format!("oci://{REPOSITORY}@0.2.0#sha256-{pin}")
}

/// A registry holding the provisioner, which fails whatever it is asked until it is opened.
struct Registry {
    server: Fake,
    open: Arc<AtomicBool>,
}

impl Registry {
    async fn start(open: bool) -> Self {
        static SUBSCRIBED: Once = Once::new();
        SUBSCRIBED.call_once(|| tracing::subscriber::set_global_default(Warnings(AtomicU64::new(1))).unwrap());
        let mut tar = vec![0; 512];
        tar[..9].copy_from_slice(b"telo.yaml");
        tar[124..135].copy_from_slice(format!("{:011o}", MANIFEST.len()).as_bytes());
        tar[156] = b'0';
        tar.extend_from_slice(MANIFEST);
        tar.resize(512 + MANIFEST.len().div_ceil(512) * 512 + 1024, 0);
        let manifest = json!({
            "schemaVersion": 2,
            "layers": [{ "mediaType": "application/vnd.telo.module.manifest.v1+tar", "digest": sha256(&tar), "size": tar.len() }],
        })
        .to_string()
        .into_bytes();
        let open = Arc::new(AtomicBool::new(open));
        let (answering, blob) = (Arc::clone(&open), format!("blobs/{}", sha256(&tar)));
        let server = Fake::start(move |_, target, _| {
            let found = target.strip_prefix("/v2/telorun/provisioners/postgres/");
            match found.filter(|_| answering.load(Ordering::SeqCst)) {
                Some(of) if of == "manifests/0.2.0" || of == format!("manifests/{}", sha256(&manifest)) => {
                    (200, vec![("content-type", "application/vnd.oci.image.manifest.v1+json".into())], manifest.clone())
                }
                Some(of) if of == blob => (200, vec![], tar.clone()),
                _ if answering.load(Ordering::SeqCst) => (404, vec![], vec![]),
                _ => (503, vec![], vec![]),
            }
        })
        .await;
        Self { server, open }
    }

    fn options(&self, state: &Path) -> Options {
        let origin = format!("http://127.0.0.1:{}", self.server.port);
        Options {
            state: Some(state.to_owned()),
            registry_stand_ins: vec![("ghcr.io".to_owned(), origin)],
            ..Options::default()
        }
    }

    /// With the offering `postgres` to seed.
    fn seeding(&self, state: &Path) -> Options {
        let mut options = self.options(state);
        options.variables.push(("TELO_CONTROL_PLANE_SEED_OFFERINGS", format!("postgres={}", source())));
        options
    }
}

/// How often the provisioner was asked for.
fn asked_for(registry: &Registry) -> usize {
    let asked = registry.server.asked.lock().unwrap();
    asked.iter().filter(|(_, target, _)| target.contains("/provisioners/")).count()
}

async fn started(options: Options) -> Running {
    Running::start(options).await.unwrap_or_else(|refusal| panic!("{refusal}"))
}

fn provisioner() -> ApplicationContract {
    let port = |name: &str, env: &str, protocol: &str| json!({ "name": name, "env": env, "protocol": protocol, "transport": "tcp", "exposure": "network" });
    let ports = [port("provisioner", "PROVISIONER_PORT", "telo.run/provisioner+http"), port("sql", "SQL_PORT", "postgresql")];
    support::contract(json!({ "ports": ports }), json!({ "needs": [] }))
}

/// A target whose agent works and makes need claims, every application it prepares the provisioner.
async fn machine(admin: &Client, name: &str) -> Working {
    let options = FakeAgentOptions { features: vec![NEED_CLAIMS_FEATURE.into()], ..FakeAgentOptions::default() };
    let agent = Working::start(enrolled_agent(admin, name, options).await);
    agent.set(|script| script.contract = provisioner());
    agent
}

async fn items(admin: &Client, path: &str) -> Vec<Value> {
    admin.get(path).await.ok()["items"].as_array().unwrap().clone()
}

async fn count(running: &Running, of: &str) -> i64 {
    let found: Result<i64, Failure> = in_read!(&running.host.store, tx => {
        tx.get(&format!("SELECT CAST(count(*) AS bigint) AS found FROM {of}"), values![]).await?.unwrap().take("found")
    });
    found.unwrap()
}

async fn seeded(running: &Running) {
    tend(&running.host, "test").await.unwrap();
}

/// Tends, as two replicas would, until something is so.
async fn tended<F: std::future::Future<Output = bool>>(running: &Running, what: &str, mut is_so: impl FnMut() -> F) {
    for _ in 0..400 {
        let (one, two) = tokio::join!(tend(&running.host, "one"), tend(&running.host, "two"));
        (one.unwrap(), two.unwrap());
        if is_so().await {
            return;
        }
        // The clock is moved only while nothing is deployed: a deployment has a patience of its own.
        if count(running, "seeded_offerings WHERE environment_id IS NULL AND asked_at IS NOT NULL AND done = 0").await > 0 {
            running.forward(MINUTE);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{what} never");
}

async fn offered(running: &Running, admin: &Client) -> Value {
    let found = || async { !items(admin, "need-offerings").await.is_empty() };
    tended(running, "the offering was made", found).await;
    items(admin, "need-offerings").await.remove(0)
}

/// Stops the control plane and starts it on the same store.
async fn restarted(running: Running, options: Options) -> Running {
    running.killed().await;
    started(options).await
}

/// The one app of a project, its one environment and that environment's deployments.
async fn provisioned(admin: &Client, project: &str) -> (Value, Value, Vec<Value>) {
    let apps = items(admin, &format!("projects/{project}/apps")).await;
    let app = apps.iter().find(|app| app["slug"] == "postgres").unwrap_or_else(|| panic!("{apps:?}")).clone();
    let found = admin.get(&format!("lookup?project={project}&app=postgres")).await.ok();
    let environment = found["environment"].clone();
    let deployments = items(admin, &format!("environments/{}/deployments", text(&environment, "id"))).await;
    (app, environment, deployments)
}

#[tokio::test]
async fn a_new_store_is_seeded_once_its_source_can_be_read_and_a_deleted_offering_stays_deleted() {
    let registry = Registry::start(false).await;
    let state = state_dir();
    let running = started(registry.seeding(state.path())).await;
    let admin = running.admin().await;
    released(&running.host.store, "0.150.0").await;
    released(&running.host.store, "0.151.0-rc.1").await;
    let _agent = machine(&admin, "eu-1").await;

    // Its source cannot be read: it is asked once a minute, and nothing is made meanwhile.
    seeded(&running).await;
    let asked = asked_for(&registry);
    registry.open.store(true, Ordering::SeqCst);
    seeded(&running).await;
    assert_eq!((asked_for(&registry), count(&running, "projects").await), (asked, 0));
    running.forward(MINUTE);
    let offering = offered(&running, &admin).await;

    let projects = items(&admin, "projects").await;
    let project = &projects[0];
    assert_eq!((projects.len(), &project["name"], &project["slug"]), (1, &json!("default"), &json!("default")));
    let stages = items(&admin, &format!("projects/{}/stages", text(project, "id"))).await;
    assert_eq!(
        (stages.len(), &stages[0]["name"], &stages[0]["slug"], &stages[0]["isDefault"], &stages[0]["protected"]),
        (1, &json!("Production"), &json!("production"), &json!(true), &json!(false))
    );
    let (app, environment, deployments) = provisioned(&admin, &text(project, "id")).await;
    assert_eq!((&app["name"], &app["source"]), (&json!("postgres"), &json!({ "type": "oci", "ref": REPOSITORY })));
    let pin = sha256(MANIFEST).replace(':', "-");
    assert_eq!(
        (deployments.len(), &deployments[0]["runtime"]["telo"], &deployments[0]["version"]["integrity"]),
        (1, &json!("0.150.0"), &json!(pin)),
        "{deployments:?}"
    );
    assert_eq!(
        (&offering["name"], &offering["environmentId"], &offering["allowedProjectIds"]),
        (&json!("postgres"), &environment["id"], &json!([project["id"]]))
    );
    let audited = items(&admin, "audit?limit=100").await;
    for action in ["project.created", "app.created", "deployment.created", "need_offering.created"] {
        let by: Vec<&Value> = audited.iter().filter(|entry| entry["action"] == action).collect();
        assert_eq!((by.len(), &by[0]["actor"]["type"]), (1, &json!("system")), "{action}");
    }

    // Deleted, it stays so: the setting is still there at the next start.
    assert_eq!(admin.delete(&format!("need-offerings/{}", text(&offering, "id"))).await.status, 204);
    let running = restarted(running, registry.seeding(state.path())).await;
    running.forward(MINUTE);
    seeded(&running).await;
    assert_eq!((count(&running, "need_offerings").await, count(&running, "apps").await), (0, 1));
    assert_eq!(warnings(), Vec::<String>::new());
}

#[tokio::test]
async fn a_source_its_registry_refuses_is_warned_of_once_and_corrected_by_the_setting() {
    let registry = Registry::start(true).await;
    let (state, port) = (state_dir(), free_port());
    let wrong = |registry: &Registry| {
        let mut options = Options { port: Some(port), ..registry.options(state.path()) };
        let source = source().replace("@0.2.0#", "@0.2.9#");
        options.variables.push(("TELO_CONTROL_PLANE_SEED_OFFERINGS", format!("postgres={source}")));
        options
    };
    let running = started(wrong(&registry)).await;
    let admin = running.admin().await;
    released(&running.host.store, "0.150.0").await;
    let _agent = machine(&admin, "eu-1").await;
    for _ in 0..3 {
        seeded(&running).await;
        running.forward(MINUTE);
    }
    let told = warnings();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with("The offering postgres waits: "), "{told:?}");
    assert!(told[0].ends_with(". Correct its source in TELO_CONTROL_PLANE_SEED_OFFERINGS"), "{told:?}");

    let running = restarted(running, Options { port: Some(port), ..registry.seeding(state.path()) }).await;
    let admin = running.admin().await;
    offered(&running, &admin).await;
    assert_eq!(warnings(), told);
}

#[tokio::test]
async fn a_project_made_before_the_agent_enrols_gets_its_stage_and_the_offering_with_the_record_s_variables() {
    let registry = Registry::start(true).await;
    let state = state_dir();
    let running = started(registry.options(state.path())).await;
    let admin = running.admin().await;
    released(&running.host.store, "0.150.0").await;
    let project = text(&admin.post("projects", json!({ "name": "acme" })).await.ok(), "id");
    let source_of_shop = json!({ "type": "workspace", "path": "apps/shop", "name": "Shop" });
    admin.post(&format!("projects/{project}/apps"), json!({ "name": "Shop", "source": source_of_shop })).await.ok();
    let variables: BTreeMap<String, String> = [("LISTEN_ADDRESS".into(), "127.0.0.1".into())].into();
    let seed = SeedSource::parse(&source()).unwrap();
    let recorded: Result<(), Failure> =
        in_write!(&running.host.store, tx => record_seed(&tx, "postgres", &seed, &variables).await);
    recorded.unwrap();
    // No target has enrolled: it waits.
    seeded(&running).await;
    assert_eq!((asked_for(&registry), count(&running, "stages").await), (0, 0));

    let _agent = machine(&admin, "eu-1").await;
    let offering = offered(&running, &admin).await;
    let stages = items(&admin, &format!("projects/{project}/stages")).await;
    assert_eq!((stages.len(), &stages[0]["slug"], &stages[0]["isDefault"]), (1, &json!("production"), &json!(true)));
    let (_, environment, deployments) = provisioned(&admin, &project).await;
    assert_eq!(offering["environmentId"], environment["id"]);
    let saved = items(&admin, &format!("environments/{}/variables", text(&environment, "id"))).await;
    assert_eq!((&saved[0]["name"], &saved[0]["value"]), (&json!("LISTEN_ADDRESS"), &json!("127.0.0.1")));
    let deployment = admin.get(&format!("deployments/{}", text(&deployments[0], "id"))).await.ok();
    assert_eq!(deployment["spec"]["variables"][0]["name"], json!("LISTEN_ADDRESS"), "{deployment}");
    // The app that was there has an environment in the new stage, and nothing of it is deployed.
    let shop = admin.get("lookup?project=acme&app=shop").await.ok();
    assert_eq!(shop["environment"]["latestDeploymentId"], Value::Null, "{shop}");
    assert_eq!(count(&running, "audit_entries WHERE action = 'stage.created'").await, 1);
}

#[tokio::test]
async fn a_kill_at_any_step_leaves_one_of_each_and_a_failed_provisioner_is_deployed_once_and_warned_of_once() {
    let registry = Registry::start(true).await;
    let (state, port) = (state_dir(), free_port());
    let stopped: Arc<Mutex<BTreeSet<&'static str>>> = Arc::default();
    let options = || {
        // A write stopped at a point leaves nothing, as one whose process was killed there.
        let seen = stopped.clone();
        let faults = Faults::stopping_where(move |at| at.starts_with("seeding.") && seen.lock().unwrap().insert(at));
        Options { faults, port: Some(port), ..registry.seeding(state.path()) }
    };
    let running = started(options()).await;
    let admin = running.admin().await;
    released(&running.host.store, "0.150.0").await;
    let agent = machine(&admin, "eu-1").await;
    let refusal = Outcome { code: "failed".into(), message: "no".into(), detail: None };
    agent.set(|script| script.deployments = Scripted::Fails(refusal));
    tended(&running, "the failure was told", || async { !warnings().is_empty() }).await;

    let project = text(&items(&admin, "projects").await[0], "id");
    let (_, environment, deployments) = provisioned(&admin, &project).await;
    let failed = text(&deployments[0], "id");
    let told = vec![format!(
        "The offering postgres waits: deployment {failed} of the app postgres failed. To deploy it again: \
         https://github.com/telorun/platform/blob/main/docs/need-offerings.md#deploying-a-seeded-provisioner-again"
    )];
    let running = restarted(running, options()).await;
    for _ in 0..3 {
        running.forward(MINUTE);
        seeded(&running).await;
    }
    let made = (count(&running, "projects").await, count(&running, "apps").await, count(&running, "deployments").await);
    assert_eq!((made, warnings()), ((1, 1, 1), told.clone()));

    // One healthy deployment is all it waits for, and it is warned of no further.
    let admin = running.admin().await;
    // The clock went on past an agent's silence: one asked for something is heard again before anything is deployed.
    let moved = running.host.store.now();
    admin.post(&format!("targets/{}/test", agent.target), json!({})).await.ok();
    let heard = || async { count(&running, &format!("agents WHERE last_seen_at >= {moved}")).await == 1 };
    tended(&running, "the agent was heard", heard).await;
    agent.set(|script| script.deployments = Scripted::Succeeds);
    let body = json!({ "version": { "type": "oci", "version": "0.2.0" }, "runtime": { "telo": "0.150.0" } });
    let path = format!("environments/{}/deployments", text(&environment, "id"));
    admin.json(Method::POST, &path, &[("idempotency-key", "deployed-again")], body).await.ok();
    let offering = offered(&running, &admin).await;
    assert_eq!(offering["environmentId"], environment["id"]);
    assert_eq!((count(&running, "need_offerings").await, count(&running, "apps").await, warnings()), (1, 1, told));
    let points = BTreeSet::from(["seeding.deployed", "seeding.ended", "seeding.offered", "seeding.told"]);
    assert_eq!(*stopped.lock().unwrap(), points);
}

#[tokio::test]
async fn a_deleted_app_ends_the_record() {
    let registry = Registry::start(true).await;
    let state = state_dir();
    let running = started(registry.seeding(state.path())).await;
    let admin = running.admin().await;
    released(&running.host.store, "0.150.0").await;
    let agent = machine(&admin, "eu-1").await;
    agent.set(|script| script.deployments = Scripted::Waits);
    tended(&running, "the provisioner was deployed", || async { count(&running, "apps").await == 1 }).await;
    let project = text(&items(&admin, "projects").await[0], "id");
    let (app, ..) = provisioned(&admin, &project).await;
    let path = format!("apps/{}?purge=true", text(&app, "id"));
    assert!(admin.delete(&path).await.status < 300);
    tended(&running, "the record ended", || async { count(&running, "seeded_offerings WHERE done = 1").await == 1 }).await;
    running.forward(MINUTE);
    seeded(&running).await;
    assert_eq!((count(&running, "apps").await, warnings()), (0, Vec::new()));
}

#[derive(Debug, Clone, Copy)]
enum Case {
    SeveralProjects,
    StagesDeleted,
    TargetRefusesTheProject,
    DefaultRefusesNewProjects,
    NoTargetTakesANewProject,
    NoTargetTakesTheProject,
    SeveralTargets,
    AppOfTheSlug,
    AppOfTheSource,
    NameTaken,
}

/// Brings a store to where `case` refuses, answering why it is told it does, and the agents that keep working.
async fn refusing(running: &Running, admin: &Client, case: Case) -> (String, Vec<Working>) {
    let project = || async { text(&admin.post("projects", json!({ "name": "acme" })).await.ok(), "id") };
    let app = |project: String, name: &'static str, source: Value| async move {
        admin.post(&format!("projects/{project}/apps"), json!({ "name": name, "source": source })).await.ok();
    };
    let restrict = |target: String| async move {
        let path = format!("targets/{target}");
        let version = format!("\"{}\"", admin.get(&path).await.ok()["version"]);
        let body = json!({ "allowedProjectIds": [] });
        admin.json(Method::PATCH, &path, &[("if-match", &version)], body).await.ok();
    };
    // A project made before any machine enrolled has no stage.
    let early = match case {
        Case::NoTargetTakesTheProject => Some(project().await),
        _ => None,
    };
    let agent = machine(admin, "eu-1").await;
    let target = agent.target.clone();
    let mut agents = vec![agent];
    let reason = match case {
        Case::SeveralProjects => {
            project().await;
            admin.post("projects", json!({ "name": "other" })).await.ok();
            "this control plane has several projects"
        }
        Case::StagesDeleted => {
            let stages = items(admin, &format!("projects/{}/stages", project().await)).await;
            let version = format!("\"{}\"", stages[0]["version"]);
            let path = format!("stages/{}", text(&stages[0], "id"));
            let deleted = admin.json(Method::DELETE, &path, &[("if-match", &version)], Value::Null).await;
            assert_eq!(deleted.status, 204, "{}", deleted.body);
            "the project acme has no default stage"
        }
        Case::TargetRefusesTheProject => {
            project().await;
            restrict(target).await;
            "the target eu-1 does not take the project acme"
        }
        Case::DefaultRefusesNewProjects => {
            let placement = json!({ "placement": { "kind": "target", "targetId": target } });
            admin.json(Method::PUT, "default-placement", &[], placement).await.ok();
            restrict(target).await;
            "the target eu-1 takes no new project"
        }
        Case::NoTargetTakesANewProject => {
            restrict(target).await;
            "no target takes a new project"
        }
        Case::NoTargetTakesTheProject => {
            assert!(early.is_some());
            restrict(target).await;
            "no target takes the project acme"
        }
        Case::SeveralTargets => {
            agents.push(machine(admin, "eu-2").await);
            "several targets take it and none is the default placement"
        }
        Case::AppOfTheSlug => {
            app(project().await, "Postgres", json!({ "type": "workspace", "path": "db", "name": "Postgres" })).await;
            "the project acme has an app postgres"
        }
        Case::AppOfTheSource => {
            app(project().await, "Database", json!({ "type": "oci", "ref": REPOSITORY })).await;
            "the project acme has an app of ghcr.io/telorun/provisioners/postgres"
        }
        Case::NameTaken => {
            let project = project().await;
            app(project.clone(), "Database", json!({ "type": "workspace", "path": "db", "name": "Database" })).await;
            let found = admin.get("lookup?project=acme&app=database").await.ok();
            let environment = text(&found["environment"], "id");
            let archive = support::archive("Database", b"database");
            admin.put_archive(&project, &archive.digest, archive.bytes).await.ok();
            let version = json!({ "type": "archive", "digest": archive.digest });
            let body = json!({ "version": version, "runtime": { "telo": "0.150.0" } });
            let path = format!("environments/{environment}/deployments");
            let made = admin.json(Method::POST, &path, &[("idempotency-key", "database-deployment")], body).await.ok();
            support::settled(admin, &text(&made, "id")).await;
            admin.post("need-offerings", json!({ "name": "postgres", "environmentId": environment })).await.ok();
            "there is a need offering postgres already"
        }
    };
    assert_eq!(count(running, "seeded_offerings WHERE done = 1").await, 0);
    (reason.to_owned(), agents)
}

#[tokio::test]
async fn each_reason_there_is_no_place_for_it_ends_the_record_with_one_warning() {
    let registry = Registry::start(false).await;
    use Case::*;
    for case in [
        SeveralProjects,
        StagesDeleted,
        TargetRefusesTheProject,
        DefaultRefusesNewProjects,
        NoTargetTakesANewProject,
        NoTargetTakesTheProject,
        SeveralTargets,
        AppOfTheSlug,
        AppOfTheSource,
        NameTaken,
    ] {
        registry.open.store(false, Ordering::SeqCst);
        WARNINGS.with_borrow_mut(Vec::clear);
        let state = state_dir();
        let running = started(registry.seeding(state.path())).await;
        let admin = running.admin().await;
        released(&running.host.store, "0.150.0").await;
        let (reason, agents) = refusing(&running, &admin, case).await;
        let before = (count(&running, "apps").await, count(&running, "stages").await);
        registry.open.store(true, Ordering::SeqCst);
        running.forward(MINUTE);
        let ended = || async { count(&running, "seeded_offerings WHERE done = 1").await == 1 };
        tended(&running, "the record ended", ended).await;
        let running = restarted(running, registry.seeding(state.path())).await;
        running.forward(MINUTE);
        seeded(&running).await;
        let expected = format!(
            "The offering postgres is not seeded: {reason}. To make it by hand: \
             https://github.com/telorun/platform/blob/main/docs/need-offerings.md#by-hand"
        );
        assert_eq!(warnings(), vec![expected], "{case:?}");
        assert_eq!((count(&running, "apps").await, count(&running, "stages").await), before, "{case:?}");
        drop(agents);
    }
}
