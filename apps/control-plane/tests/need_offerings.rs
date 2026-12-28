//! Need offerings and claims: what supplies a need, what becomes of what was made for it, and what a restored store
//! takes back, against fake agents that call an invented provisioner as an agent does.

mod support;

use std::collections::BTreeSet;
use std::path::Path;
#[cfg(unix)]
use std::{collections::BTreeMap, io::Write, path::PathBuf, process::Command};
use std::sync::{Arc, Mutex};

#[cfg(unix)]
use aws_lc_rs::digest::{digest as digest_of, SHA256};
#[cfg(unix)]
use flate2::{write::GzEncoder, Compression};
use serde_json::{json, Value};
#[cfg(unix)]
use support::Fake;
use support::{enrolled_agent, eventually, postgres, text, Answered, Deploying, Options, Running, Stepped, Working};
use telo_agent_protocol::fake_agent::{FakeAgentOptions, NeedClaimValues, NeedOfferingAnswer, Script, Scripted};
use telo_agent_protocol::{
    ApplicationContract, DesiredEnvironment, DesiredNeedClaim, NeedType, Outcome, SuppliedNeed, NEED_CLAIMS_FEATURE,
};
use telo_control_plane::backups::{restore, write_backup};
use telo_control_plane::bounds::{DAY, NEED_CLAIM_WAIT};
use telo_control_plane::config::Config;
use telo_control_plane::error::Failure;
use telo_control_plane::host::Faults;
use telo_control_plane::maintenance::Maintenance;
use telo_control_plane::store::Value as Stored;
use telo_control_plane::{in_read, in_write, values};
use telorun_http_transport::http::Method;

const POSTGRES: &str = "oci://ghcr.io/telorun/postgres";

/// The same module as released telo writes it in a closure.
const WRITTEN: &str =
    "./../cache/manifests/oci/ghcr.io/telorun/postgres/sha256-a7e8f95879847f2093b5e5a75a882edd5d83e34b188c9fbae3420759f02ca593";

async fn started(options: Options) -> Running {
    Running::start(options).await.unwrap_or_else(|refusal| panic!("{refusal}"))
}

async fn maintained(running: &Running) {
    Maintenance::new(running.host.clone(), running.releases.clone()).unwrap().round().await.unwrap();
}

async fn run_sql(running: &Running, sql: &str, values: Vec<Stored>) {
    let done: Result<u64, Failure> = in_write!(&running.host.store, tx => tx.run(sql, values.clone()).await);
    assert!(done.unwrap() > 0, "{sql}");
}

async fn count(running: &Running, of: &str) -> i64 {
    let found: Result<i64, Failure> = in_read!(&running.host.store, tx => {
        tx.get(&format!("SELECT CAST(count(*) AS bigint) AS found FROM {of}"), values![]).await?.unwrap().take("found")
    });
    found.unwrap()
}

/// An agent that makes need claims.
fn makes_claims() -> FakeAgentOptions {
    FakeAgentOptions { features: vec![NEED_CLAIMS_FEATURE.into()], ..FakeAgentOptions::default() }
}

fn port(name: &str, env: &str, protocol: &str) -> Value {
    json!({ "name": name, "env": env, "protocol": protocol, "transport": "tcp", "exposure": "network" })
}

/// What a provisioner declares: the port it is called on, and one its claimants reach.
fn provisioner() -> ApplicationContract {
    let ports = [port("provisioner", "PROVISIONER_PORT", "telo.run/provisioner+http"), port("sql", "SQL_PORT", "postgresql")];
    support::contract(json!({ "ports": ports }), json!({ "needs": [] }))
}

/// A database, as `changed` says of what an app that needs one declares.
fn database(path: &str, changed: Value) -> Value {
    let env = format!("TELO_NEED_{}__URL", path.to_uppercase());
    let mut need = json!({
        "path": path, "type": { "module": WRITTEN, "name": "DatabaseAccess" }, "version": null, "features": [],
        "parameters": {}, "optional": false, "required": true,
        "fields": { "url": { "env": env, "required": true, "sensitive": true } },
    });
    for (name, value) in changed.as_object().unwrap() {
        need[name] = value.clone();
    }
    need
}

fn needing(needs: &[Value]) -> ApplicationContract {
    support::contract(json!({ "ports": [port("http", "PORT", "http")] }), json!({ "needs": needs }))
}

fn refusing(message: &str) -> Scripted {
    Scripted::Fails(Outcome { code: "refused".into(), message: message.into(), detail: None })
}

fn answers(features: &[&str], external: bool) -> NeedOfferingAnswer {
    NeedOfferingAnswer {
        need_type: NeedType { module: POSTGRES.into(), name: "DatabaseAccess".into() },
        version: "18.7.0".into(),
        features: features.iter().map(|feature| (*feature).into()).collect(),
        external,
    }
}

/// The shop, and an offering `postgres` on the environment of an app of its project.
struct Offered {
    of: Stepped,
    /// The provisioner's app and environment.
    app: String,
    environment: String,
    offering: String,
}

/// Makes an app of the shop's project, answering it and its environment.
async fn another_app(of: &Stepped, name: &str) -> (String, String) {
    let source = json!({ "type": "workspace", "path": format!("apps/{}", name.to_lowercase()), "name": name });
    app_of_source(of, name, source).await
}

async fn app_of_source(of: &Stepped, name: &str, source: Value) -> (String, String) {
    let slug = name.to_lowercase();
    let path = format!("projects/{}/apps", of.of.project);
    let app = of.admin.post(&path, json!({ "name": name, "source": source })).await.ok();
    let found = of.admin.get(&format!("lookup?project=acme&app={slug}")).await.ok();
    (text(&app, "id"), text(&found["environment"], "id"))
}

/// Deploys an app of the project's and takes it as far as it goes.
async fn deployed(of: &mut Stepped, environment: &str, name: &str, content: &str) -> Value {
    let archive = support::archive(name, content.as_bytes());
    of.admin.put_archive(&of.of.project, &archive.digest, archive.bytes).await.ok();
    let body = json!({ "version": { "type": "archive", "digest": archive.digest }, "runtime": { "telo": "0.150.0" } });
    let key = telo_control_plane::random::random_hex().unwrap();
    let path = format!("environments/{environment}/deployments");
    let made = of.admin.json(Method::POST, &path, &[("idempotency-key", &key)], body).await.ok();
    of.settle(&made).await
}

impl Offered {
    async fn start(running: &Running) -> Self {
        Self::with(running, makes_claims()).await
    }

    async fn with(running: &Running, options: FakeAgentOptions) -> Self {
        let mut of = Stepped::start(running, options).await;
        let (app, environment) = another_app(&of, "Postgres").await;
        of.agent.script().lock().unwrap().contract = provisioner();
        let healthy = deployed(&mut of, &environment, "Postgres", "provisioner").await;
        assert_eq!(text(&healthy, "status"), "healthy", "{healthy}");
        let mut offered = Self { of, app, environment, offering: String::new() };
        offered.offering = text(&offered.register("postgres").await.ok(), "id");
        offered.of.catch_up().await;
        offered.of.catch_up().await;
        offered.declares(&[database("db", json!({}))]);
        offered
    }

    async fn register(&self, name: &str) -> Answered {
        self.of.admin.post("need-offerings", json!({ "name": name, "environmentId": self.environment })).await
    }

    fn set(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.of.agent.script().lock().unwrap());
    }

    /// What the shop's next versions declare.
    fn declares(&self, needs: &[Value]) {
        self.set(|script| script.contract = needing(needs));
    }

    async fn view(&self) -> Value {
        self.of.admin.get(&format!("need-offerings/{}", self.offering)).await.ok()
    }

    async fn deploy(&mut self, content: &str) -> Value {
        self.of.deploy(content).await
    }

    fn path(&self, what: &str) -> String {
        format!("environments/{}/{what}", self.of.of.environment)
    }

    async fn claims(&self) -> Vec<Value> {
        self.of.admin.get(&self.path("need-claims")).await.ok()["items"].as_array().unwrap().clone()
    }

    /// The one claim attached to a need.
    async fn claim(&self, need: &str) -> Value {
        let claims = self.claims().await;
        let mut of_need = claims.iter().filter(|claim| claim["need"] == need);
        let claim = of_need.next().unwrap_or_else(|| panic!("no claim is attached to {need}: {claims:?}"));
        assert!(of_need.next().is_none());
        claim.clone()
    }

    async fn set_need(&self, need: &str, body: Value) -> Answered {
        self.of.admin.json(Method::PUT, &self.path(&format!("needs/{need}")), &[], body).await
    }

    /// What the shop's instances read of the database.
    fn url(&self) -> Option<String> {
        let inputs = self.of.agent.opened_inputs(&self.of.of.environment).unwrap()?;
        inputs.values.get("TELO_NEED_DB__URL").map(|input| input.value.to_string())
    }

    /// The items for the shop's claims, by id: whether each is wanted present, and its attempt.
    fn item(&self, claim: &Value) -> Option<DesiredNeedClaim> {
        self.of.agent.need_claim(claim["id"].as_str().unwrap()).cloned()
    }

    async fn delete(&self, path: &str) -> Answered {
        self.of.admin.delete(path).await
    }
}

fn status(deployment: &Value) -> (String, String, String) {
    let error = |member: &str| deployment["error"][member].as_str().unwrap_or_default().to_owned();
    (text(deployment, "status"), error("code"), error("detail"))
}

fn failed(code: &str, detail: &str) -> (String, String, String) {
    ("failed".into(), code.into(), detail.into())
}

fn healthy() -> (String, String, String) {
    ("healthy".into(), String::new(), String::new())
}

fn internal(claim: &Value) -> String {
    let id = text(claim, "id");
    format!("postgresql://{id}@offering.internal:5432/{id}")
}

fn given(url: &str, external: Option<&str>) -> NeedClaimValues {
    let set = |url: &str| [("url".to_owned(), url.to_owned())].into();
    NeedClaimValues { internal: set(url), external: external.map(set) }
}

#[tokio::test]
async fn an_offering_is_an_admins_to_register_open_and_delete_and_its_environment_stays_while_it_is_there() {
    let running = started(Options::default()).await;
    let of = Offered::start(&running).await;
    let admin = of.of.admin.clone();
    let shop = of.of.of.environment.clone();
    let view = of.view().await;
    assert_eq!(
        (&view["type"], &view["version"], &view["features"], &view["external"], &view["available"], &view["message"]),
        (&json!({ "module": POSTGRES, "name": "DatabaseAccess" }), &json!("18.7.0"), &json!([]), &json!(false), &json!(true), &Value::Null)
    );
    assert_eq!(admin.get("need-offerings").await.ok()["items"], json!([view]));
    let open = || async { admin.get(&format!("environments/{shop}")).await.ok()["needOfferings"].clone() };
    let shown = json!([{ "name": "postgres", "type": view["type"], "version": "18.7.0", "features": [] }]);
    assert_eq!(open().await, shown);

    // Another on the environment, another of its name, and one of an environment that is no provisioner's.
    let exists = of.register("second").await;
    assert_eq!((exists.refused(), &exists.body["needOfferingIds"]), ((409, "need_offering_exists"), &json!([of.offering])));
    let body = json!({ "name": "postgres", "environmentId": shop });
    let none = admin.post("need-offerings", body).await;
    assert_eq!((none.status, &none.body["errors"][0]["pointer"]), (422, &json!("/body/environmentId")));

    // Its environment is not deleted, nor its app, nor its target drained: purged or not.
    let (app, target) = (format!("apps/{}", of.app), format!("targets/{}", of.of.agent.target_id()));
    let environment = format!("environments/{}", of.environment);
    for path in [environment.clone(), format!("{environment}?purge=true"), app.clone(), format!("{app}?purge=true")] {
        assert_eq!(admin.delete(&path).await.refused(), (409, "need_offering_exists"), "{path}");
    }
    let drained = admin.json(Method::PUT, &format!("{target}/drain"), &[], json!({})).await;
    assert_eq!(drained.refused(), (409, "need_offering_exists"));

    // Closed, it is no environment's to choose.
    let path = format!("need-offerings/{}", of.offering);
    let closed = admin.json(Method::PATCH, &path, &[], json!({ "allowedProjectIds": [] })).await.ok();
    assert_eq!((&closed["allowedProjectIds"], &closed["available"]), (&json!([]), &json!(true)));
    assert_eq!(open().await, json!([]));
    let unknown = admin.json(Method::PATCH, &path, &[], json!({ "allowedProjectIds": ["prj_0000000000"] })).await;
    assert_eq!((unknown.status, &unknown.body["errors"][0]["pointer"]), (422, &json!("/body/allowedProjectIds/0")));

    // Deleted, its name and its environment are free again.
    assert_eq!(admin.delete(&path).await.status, 204);
    assert_eq!(admin.get(&path).await.refused(), (404, "not_found"));
    let audited = admin.get("audit?limit=100").await.ok();
    let actions: Vec<&str> =
        audited["items"].as_array().unwrap().iter().filter_map(|entry| entry["action"].as_str()).collect();
    for action in ["need_offering.created", "need_offering.updated", "need_offering.deleted"] {
        assert_eq!(actions.iter().filter(|known| **known == action).count(), 1, "{action}");
    }
    let again = text(&of.register("postgres").await.ok(), "id");
    let (_, other) = another_app(&of.of, "Other").await;
    let mut of = of;
    of.set(|script| script.contract = provisioner());
    assert_eq!(status(&deployed(&mut of.of, &other, "Other", "other").await), healthy());
    let taken = admin.post("need-offerings", json!({ "name": "postgres", "environmentId": other })).await;
    assert_eq!(taken.refused(), (409, "slug_taken"));
    assert_eq!(admin.delete(&format!("need-offerings/{again}")).await.status, 204);
}

#[tokio::test]
async fn an_offering_is_available_by_its_type_its_port_and_its_environment_and_a_failed_read_keeps_the_last_answer() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    let environment = of.environment.clone();
    let read = |view: &Value| (view["available"] == true, view["message"].as_str().unwrap_or_default().to_owned());

    of.set(|script| script.need_offerings = Err("connection refused".into()));
    of.of.catch_up().await;
    let view = of.view().await;
    assert_eq!((read(&view), &view["version"]), ((true, "connection refused".into()), &json!("18.7.0")));

    let other = NeedOfferingAnswer {
        need_type: NeedType { module: "oci://ghcr.io/telorun/mysql".into(), name: "MysqlAccess".into() },
        ..answers(&[], false)
    };
    of.set(|script| script.need_offerings = Ok(other));
    of.of.catch_up().await;
    let view = of.view().await;
    let why = format!(
        "offering postgres supplies {POSTGRES} DatabaseAccess; its environment now answers oci://ghcr.io/telorun/mysql \
         MysqlAccess"
    );
    assert_eq!((read(&view), &view["type"]["module"]), ((false, why), &json!(POSTGRES)));
    of.set(|script| script.need_offerings = Ok(answers(&[], false)));
    of.of.catch_up().await;
    assert!(read(&of.view().await).0);

    let admin = of.of.admin.clone();
    admin.post(&format!("environments/{environment}/suspend"), json!({})).await.ok();
    assert!(!read(&of.view().await).0);
    admin.post(&format!("environments/{environment}/resume"), json!({})).await.ok();
    assert!(read(&of.view().await).0);
    of.declares(&[]);
    assert_eq!(status(&deployed(&mut of.of, &environment, "Postgres", "without a port").await), healthy());
    assert!(!read(&of.view().await).0);
}

/// On both databases: the whole of a claim, from the deployment that asks for it to the provisioner that lets it go.
async fn a_claim_lives(options: Options) {
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    of.declares(&[database("db", json!({ "version": ">=15.0.0", "parameters": { "size": "1Gi" } })), database("logs", json!({ "optional": true, "required": false }))]);
    of.set(|script| script.need_claims = Scripted::Waits);
    let shop = support::archive("Shop", b"one");
    of.of.admin.put_archive(&of.of.of.project, &shop.digest, shop.bytes).await.ok();
    let body = json!({ "version": { "type": "archive", "digest": shop.digest }, "runtime": { "telo": "0.150.0" } });
    let made = of.of.operate("deployments", body).await;
    let path = format!("deployments/{}", text(&made, "id"));
    // It waits for the claim, which is attached at once; the optional need asks for none.
    while of.claims().await.is_empty() || of.claims().await[0]["state"] != "pending" {
        of.of.catch_up().await;
    }
    of.of.catch_up().await;
    let claims = of.claims().await;
    assert_eq!((claims.len(), &claims[0]["need"], &claims[0]["offering"]), (1, &json!("db"), &json!("postgres")));
    assert_eq!(of.of.admin.get(&path).await.ok()["status"], "preparing");
    let claim = claims[0].clone();
    let Some(DesiredNeedClaim::Present(item)) = of.item(&claim) else { panic!("no item") };
    assert_eq!((&item.offering_environment_id, &item.claimant_environment_id), (&of.environment, &of.of.of.environment));
    assert_eq!((item.need.path.as_str(), item.need.version.as_deref(), item.attempt), ("db", Some(">=15.0.0"), 0));
    assert_eq!(item.need.parameters["size"], "1Gi");

    of.set(|script| script.need_claims = Scripted::Succeeds);
    let one = of.of.settle(&made).await;
    assert_eq!(status(&one), healthy(), "{one}");
    assert_eq!(of.url(), Some(internal(&claim)));
    // What its item says of it, and what is said of its values: nothing.
    let items = &of.of.desired().deployments;
    let present = |id: &str| {
        items.iter().find_map(|item| match item {
            DesiredEnvironment::Present(present) if present.environment_id == id => Some(present.clone()),
            _ => None,
        })
    };
    let (ours, theirs) = (present(&of.of.of.environment).unwrap(), present(&of.environment).unwrap());
    assert_eq!((ours.project_id.as_ref(), ours.need_offering_id), (Some(&of.of.of.project), None));
    assert_eq!(theirs.need_offering_id.as_ref(), Some(&of.offering));
    let named = ours.deployment.unwrap().need_claim_ids.unwrap();
    assert_eq!(named.into_iter().collect::<Vec<_>>(), [("db".to_owned(), text(&claim, "id"))]);
    assert_eq!(one["spec"]["needs"], json!([]));
    assert_eq!(of.of.admin.get(&of.path("needs")).await.ok()["items"], json!([]));
    assert!(of.of.environment().await["configurationChanged"].is_null());

    // Values set by hand win; the claim they replaced is kept 30 days, and is deleted on request only then.
    let detached = of.delete(&of.path(&format!("need-claims/{}", text(&claim, "id")))).await;
    assert_eq!(detached.refused(), (409, "need_claim_attached"));
    of.set_need("db", json!({ "values": { "url": "postgres://by-hand" } })).await.ok();
    assert_eq!(of.claim("db").await["id"], claim["id"], "saving a value detaches nothing");
    assert_eq!(status(&of.deploy("two").await), healthy());
    assert_eq!(of.url().as_deref(), Some("postgres://by-hand"));
    let kept = &of.claims().await[0];
    assert_eq!((&kept["need"], &kept["detachedFrom"], kept["deletesAt"].is_string()), (&Value::Null, &json!("db"), true));

    // Taken back before then, and let go after.
    of.delete(&of.path("needs/db")).await;
    assert_eq!(status(&of.deploy("three").await), healthy());
    let back = of.claim("db").await;
    assert_eq!((&back["id"], &back["deletesAt"], of.url()), (&claim["id"], &Value::Null, Some(internal(&claim))));
    of.declares(&[]);
    assert_eq!(status(&of.deploy("four").await), healthy());
    maintained(&running).await;
    assert_eq!(of.claims().await.len(), 1);
    running.forward(31 * DAY);
    maintained(&running).await;
    of.of.catch_up().await;
    of.of.catch_up().await;
    assert!(of.claims().await.is_empty());
    assert_eq!(count(&running, "desired_items WHERE kind = 'need_claim' AND listed = 1").await, 0);
}

#[tokio::test]
async fn a_required_need_is_supplied_by_a_claim_that_is_kept_30_days_once_nothing_uses_it() {
    a_claim_lives(Options::default()).await;
}

#[tokio::test]
async fn a_claim_lives_on_postgresql_too() {
    let Some(database) = postgres().await else { return };
    a_claim_lives(Options::on(Some(database))).await;
}

#[tokio::test]
async fn a_claim_that_cannot_be_had_fails_the_deployment_and_is_asked_for_again_by_the_next() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    of.set(|script| script.need_claims = refusing("pgvector is not installed"));
    assert_eq!(status(&of.deploy("one").await), failed("need_claim_unavailable", "db: pgvector is not installed"));
    let claim = of.claim("db").await;
    assert_eq!((&claim["state"], &claim["message"]), (&json!("failing"), &json!("pgvector is not installed")));

    // Answered without a field the need requires, or with one it does not have.
    of.set(|script| {
        let values = NeedClaimValues { internal: [("host".to_owned(), "hidden".to_owned())].into(), external: None };
        script.need_claim_values.insert(text(&claim, "id"), values);
        script.need_claims = Scripted::Succeeds;
    });
    let (state, code, detail) = status(&of.deploy("two").await);
    assert_eq!((state.as_str(), code.as_str()), ("failed", "need_claim_unavailable"));
    assert!(detail.contains("url") && !detail.contains("hidden"), "{detail}");
    let failing = of.claim("db").await;
    assert_eq!((&failing["id"], &failing["state"]), (&claim["id"], &json!("failing")));
    let attempt = |of: &Offered| match of.item(&claim) {
        Some(DesiredNeedClaim::Present(item)) => item.attempt,
        other => panic!("{other:?}"),
    };
    assert_eq!(attempt(&of), 1);

    of.set(|script| script.need_claim_values.clear());
    assert_eq!(status(&of.deploy("three").await), healthy());
    assert_eq!((attempt(&of), of.url()), (2, Some(internal(&claim))));
    // Ready, it is not asked for again.
    assert_eq!(status(&of.deploy("four").await), healthy());
    assert_eq!(attempt(&of), 2);
}

#[tokio::test]
async fn a_claim_not_made_in_time_fails_its_deployment_and_goes_on_being_made() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    of.set(|script| script.need_claims = Scripted::Waits);
    let shop = support::archive("Shop", b"one");
    of.of.admin.put_archive(&of.of.of.project, &shop.digest, shop.bytes).await.ok();
    let body = json!({ "version": { "type": "archive", "digest": shop.digest }, "runtime": { "telo": "0.150.0" } });
    let made = of.of.operate("deployments", body).await;
    while of.claims().await.is_empty() {
        of.of.catch_up().await;
    }
    // As if the time had passed: the clock moved for its agent too would find that one gone.
    let sql = "UPDATE deployments SET claims_since = claims_since - ? WHERE id = ?";
    run_sql(&running, sql, values![NEED_CLAIM_WAIT + 1, text(&made, "id")]).await;
    let over = of.of.settle(&made).await;
    let detail = "db: offering postgres did not make it within 15 minutes";
    assert_eq!(status(&over), failed("need_claim_unavailable", detail));
    of.set(|script| script.need_claims = Scripted::Succeeds);
    of.of.catch_up().await;
    assert_eq!(of.claim("db").await["state"], "ready");
}

#[tokio::test]
async fn an_offering_named_for_a_need_supplies_it_alone_and_refusals_say_what_is_open() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    let at = |refused: &Answered| {
        let error = &refused.body["errors"][0];
        (refused.status, text(&refused.body, "code"), text(error, "pointer"), text(error, "message"))
    };
    let unprocessable = |pointer: &str, message: &str| (422, "validation_failed".to_owned(), pointer.to_owned(), message.to_owned());
    let unknown = of.set_need("db", json!({ "offering": "postgress" })).await;
    let message = "No offering postgress is open to this project; open are postgres.";
    assert_eq!(at(&unknown), unprocessable("/body/offering", message));
    let both = of.set_need("db", json!({ "values": { "url": "x" }, "offering": "postgres" })).await;
    assert_eq!(at(&both), unprocessable("/body", "names values and an offering; give one of them"));
    assert_eq!(of.set_need("db", json!({})).await.status, 422);

    // An optional need is supplied once an offering is named for it, and as its type is named where that is a file's.
    let local = json!({ "module": "./../modules/postgres", "name": "DatabaseAccess" });
    of.declares(&[database("db", json!({ "optional": true, "required": false, "type": local }))]);
    assert_eq!(status(&of.deploy("one").await), healthy());
    assert!(of.claims().await.is_empty());
    let set = of.set_need("db", json!({ "offering": "postgres" })).await.ok();
    assert_eq!((&set["offering"], &set["fields"]), (&json!("postgres"), &json!([])));
    assert_eq!(of.of.admin.get(&of.path("needs/db")).await.ok()["offering"], "postgres");
    assert_eq!(of.of.environment().await["configurationChanged"]["needs"], json!(["db"]));
    let two = of.deploy("two").await;
    assert_eq!((status(&two), &two["spec"]["needs"]), (healthy(), &json!([])));
    assert_eq!(of.url(), Some(internal(&of.claim("db").await)));
    assert!(of.of.environment().await["configurationChanged"].is_null());
    let audited = of.of.admin.get("audit?limit=100").await.ok();
    let entry = audited["items"].as_array().unwrap().iter().find(|entry| entry["action"] == "need.set").unwrap();
    assert_eq!(entry["metadata"]["offering"], "postgres");

    // What the offering cannot give is told as its own.
    of.declares(&[database("db", json!({ "features": ["pgvector"] }))]);
    let detail = "db: offering postgres carries no feature pgvector";
    assert_eq!(status(&of.deploy("three").await), failed("need_claim_unavailable", detail));
}

#[tokio::test]
async fn a_renamed_need_never_starts_empty_in_silence_and_a_replaced_claim_waits_for_its_successor() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let db = of.claim("db").await;
    of.declares(&[database("store", json!({}))]);
    let detail = "db is gone and store is new. Keep the name db to keep its data, or start empty with `telo deploy needs \
                  set shop store --offering postgres -s production`";
    let two = of.deploy("two").await;
    let (_, code, told) = status(&two);
    assert_eq!((code.as_str(), told.as_str()), ("claim_need_renamed", detail));
    of.set_need("store", json!({ "offering": "postgres" })).await.ok();
    assert_eq!(status(&of.deploy("three").await), healthy());
    let store = of.claim("store").await;
    assert_ne!(store["id"], db["id"]);

    // A rollback takes back what the version it repeats used, and detaches nothing of what serves.
    let rolled = of.of.operate("rollback", json!({})).await;
    assert_eq!(status(&of.of.settle(&rolled).await), healthy());
    assert_eq!((&of.claim("db").await["id"], &of.claim("store").await["id"]), (&db["id"], &store["id"]));
    assert_eq!(of.url(), Some(internal(&db)));

    // Another offering named: the new claim is detached while the version with it is not healthy, and then they swap.
    let (_, environment) = another_app(&of.of, "Second").await;
    of.set(|script| script.contract = provisioner());
    assert_eq!(status(&deployed(&mut of.of, &environment, "Second", "second").await), healthy());
    of.of.admin.post("need-offerings", json!({ "name": "second", "environmentId": environment })).await.ok();
    of.of.catch_up().await;
    of.of.catch_up().await;
    of.set_need("db", json!({ "offering": "second" })).await.ok();
    of.declares(&[database("db", json!({}))]);
    of.set(|script| script.deployments = refusing("it does not start"));
    assert_eq!(status(&of.deploy("four").await).0, "failed");
    assert_eq!(of.claim("db").await["id"], db["id"]);
    let waiting = of.claims().await.into_iter().find(|claim| claim["offering"] == "second").unwrap();
    assert_eq!((&waiting["need"], &waiting["detachedFrom"]), (&Value::Null, &json!("db")));
    of.set(|script| script.deployments = Scripted::Succeeds);
    assert_eq!(status(&of.deploy("five").await), healthy());
    assert_eq!((&of.claim("db").await["id"], of.url()), (&waiting["id"], Some(internal(&waiting))));
}

#[tokio::test]
async fn values_that_changed_are_rolled_out_once() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    let one = of.deploy("one").await;
    assert_eq!(status(&one), healthy());
    let claim = of.claim("db").await;
    let environment = of.environment.clone();
    let latest = |of: &Offered| {
        let (admin, path) = (of.of.admin.clone(), of.path("deployments"));
        async move { admin.get(&path).await.ok()["items"][0].clone() }
    };
    // Redeployed, the provisioner answers the same, and nothing follows.
    of.set(|script| script.contract = provisioner());
    assert_eq!(status(&deployed(&mut of.of, &environment, "Postgres", "again").await), healthy());
    of.of.catch_up().await;
    assert_eq!(latest(&of).await["id"], one["id"]);

    // Answered another password, the shop is deployed again with it, and once alone where that fails.
    for (nth, starts) in [(1, true), (2, false)] {
        let before = latest(&of).await;
        of.set(|script| {
            let url = format!("postgresql://changed-{nth}");
            script.need_claim_values.insert(text(&claim, "id"), given(&url, None));
            script.contract = provisioner();
        });
        let content = format!("changed {nth}");
        assert_eq!(status(&deployed(&mut of.of, &environment, "Postgres", &content).await), healthy());
        of.declares(&[database("db", json!({}))]);
        let deployments = if starts { Scripted::Succeeds } else { refusing("it does not start") };
        of.set(|script| script.deployments = deployments);
        let mut now = latest(&of).await;
        while now["id"] == before["id"] {
            of.of.catch_up().await;
            now = latest(&of).await;
        }
        let over = of.of.settle(&now).await;
        assert_eq!((&over["trigger"], status(&over).0 == "healthy"), (&json!("claims"), starts), "{over}");
        of.of.catch_up().await;
        assert_eq!(latest(&of).await["id"], now["id"]);
    }
    assert_eq!(of.url().as_deref(), Some("postgresql://changed-1"));
}

#[tokio::test]
async fn an_environment_elsewhere_reads_the_external_values_and_never_moves_out_of_reach() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    let admin = of.of.admin.clone();
    let elsewhere = Working::start(enrolled_agent(&admin, "elsewhere", makes_claims()).await);
    elsewhere.set(|script| script.contract = needing(&[database("db", json!({}))]));
    let stage = json!({ "name": "Staging", "placement": { "kind": "target", "targetId": elsewhere.target } });
    admin.post(&format!("projects/{}/stages", of.of.of.project), stage).await.ok();
    let made = admin.get("lookup?project=acme&app=shop&stage=staging").await.ok()["environment"].clone();
    let staging = text(&made, "id");
    assert_eq!(made["needOfferings"], json!([]), "what gives nothing to other targets is not offered there");
    let detail = "not set: db url; db: offering postgres is reached from its own target alone";
    assert_eq!(status(&deployed(&mut of.of, &staging, "Shop", "one").await), failed("inputs_missing", detail));

    // Its provisioner gives external values from now on.
    of.set(|script| {
        script.need_offerings = Ok(answers(&[], true));
        script.need_claims = Scripted::Waits;
    });
    of.of.catch_up().await;
    let shop = support::archive("Shop", b"two");
    admin.put_archive(&of.of.of.project, &shop.digest, shop.bytes).await.ok();
    let body = json!({ "version": { "type": "archive", "digest": shop.digest }, "runtime": { "telo": "0.150.0" } });
    let path = format!("environments/{staging}/deployments");
    let two = admin.json(Method::POST, &path, &[("idempotency-key", "two")], body).await.ok();
    let claims = format!("environments/{staging}/need-claims");
    while admin.get(&claims).await.ok()["items"].as_array().unwrap().is_empty() {
        of.of.catch_up().await;
    }
    let claim = text(&admin.get(&claims).await.ok()["items"][0], "id");
    of.set(|script| {
        script.need_claim_values.insert(claim.clone(), given("postgresql://inside", Some("postgresql://outside")));
        script.need_claims = Scripted::Succeeds;
    });
    // Its agent is the claimant's own; the claim is the offering's target's.
    assert_eq!(status(&of.of.settle(&two).await), healthy());
    let kinds = format!("desired_items WHERE kind = 'need_claim' AND target_id = '{}'", elsewhere.target);
    assert_eq!(count(&running, &kinds).await, 0);

    // With external values it moves to another target, its claim staying as it is.
    of.set(|script| script.contract = provisioner());
    assert_eq!(admin.delete(&format!("need-offerings/{}", of.offering)).await.refused(), (409, "need_claim_exists"));
    let third = Working::start(enrolled_agent(&admin, "third", makes_claims()).await);
    let drain = json!({ "toTargetId": third.target });
    admin.json(Method::PUT, &format!("targets/{}/drain", elsewhere.target), &[], drain).await.ok();
    let environment = || async { admin.get(&format!("environments/{staging}")).await.ok() };
    eventually("the drain moved it", || async { environment().await["placement"]["targetId"] == json!(third.target) }).await;
    assert_eq!(admin.get(&claims).await.ok()["items"][0]["id"], json!(claim));
    // Without them, the next move is refused where it stands.
    run_sql(&running, "UPDATE need_offerings SET external = 0 WHERE id = ?", values![&of.offering]).await;
    admin.json(Method::DELETE, &format!("targets/{}/drain", elsewhere.target), &[], json!({})).await;
    let drain = json!({ "toTargetId": elsewhere.target });
    admin.json(Method::PUT, &format!("targets/{}/drain", third.target), &[], drain).await.ok();
    let target = || async { admin.get(&format!("targets/{}", third.target)).await.ok() };
    eventually("the move was blocked", || async { target().await["drain"]["blocked"] == 1 }).await;
    let listed = admin.get(&format!("targets/{}/environments", third.target)).await.ok();
    let items = listed["items"].as_array().unwrap();
    let ours = items.iter().find(|item| item["environment"]["id"] == json!(staging)).unwrap();
    assert_eq!(ours["move"]["error"]["code"], "need_claim_unavailable", "{ours}");
    assert_eq!(environment().await["placement"]["targetId"], json!(third.target));

    // Suspended, it is bound beside its offering at once, and reads the internal values there with no deployment.
    admin.json(Method::DELETE, &format!("targets/{}/drain", third.target), &[], json!({})).await;
    admin.post(&format!("environments/{staging}/suspend"), json!({})).await.ok();
    let before = environment().await["currentDeploymentId"].clone();
    let drain = json!({ "toTargetId": of.of.agent.target_id() });
    admin.json(Method::PUT, &format!("targets/{}/drain", third.target), &[], drain).await.ok();
    while environment().await["placement"]["targetId"] != json!(of.of.agent.target_id()) {
        of.of.catch_up().await;
    }
    admin.post(&format!("environments/{staging}/resume"), json!({})).await.ok();
    of.of.catch_up().await;
    let inputs = of.of.agent.opened_inputs(&staging).unwrap().unwrap();
    assert_eq!(inputs.values["TELO_NEED_DB__URL"].value.to_string(), "postgresql://inside");
    assert_eq!(environment().await["currentDeploymentId"], before);
    assert_eq!(count(&running, "deployments WHERE trigger_name = 'claims'").await, 0);
}

#[tokio::test]
async fn deleting_an_environment_detaches_its_claims_and_destroying_it_deletes_them() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    let shop = format!("environments/{}", of.of.of.environment);
    let of_project = format!("projects/{}/need-claims", of.of.of.project);
    of.delete(&shop).await.ok();
    let listed = of.of.admin.get(&of_project).await.ok()["items"][0].clone();
    assert_eq!((&listed["need"], &listed["detachedFrom"], &listed["state"]), (&Value::Null, &json!("db"), &json!("ready")));
    of.of.admin.post(&format!("{shop}/restore"), json!({})).await.ok();
    assert_eq!(of.claim("db").await["deletesAt"], Value::Null);

    // Purged, its provisioner is asked until it says the claim is gone, and why it is not yet is told.
    of.set(|script| script.need_claim_deletions = refusing("the server is shutting down"));
    of.delete(&format!("{shop}?purge=true")).await.ok();
    of.of.catch_up().await;
    of.of.catch_up().await;
    let listed = of.of.admin.get(&of_project).await.ok()["items"][0].clone();
    assert_eq!((&listed["state"], &listed["message"]), (&json!("deleting"), &json!("the server is shutting down")));
    let held = of.delete(&format!("need-offerings/{}", of.offering)).await;
    let detail = format!("The offering holds need claims. {} is being deleted: the server is shutting down", text(&claim, "id"));
    assert_eq!((held.refused(), &held.body["needClaimIds"]), ((409, "need_claim_exists"), &json!([claim["id"]])));
    assert_eq!(held.body["detail"], json!(detail));
    let Some(DesiredNeedClaim::Absent(item)) = of.item(&claim) else { panic!("it is wanted") };
    assert_eq!(item.offering_environment_id, of.environment);

    // With no agent left to ask, it is gone at once.
    of.delete(&format!("targets/{}/agent", of.of.agent.target_id())).await;
    assert_eq!(of.of.admin.get(&of_project).await.ok()["items"], json!([]));
    assert_eq!(of.delete(&format!("need-offerings/{}", of.offering)).await.status, 204);
}

fn supplying(settings: Value) -> (FakeAgentOptions, Value) {
    let mut options = makes_claims();
    options.facts.driver.settings_schema = json!({
        "type": "object",
        "properties": { "access": { "type": "object", "properties": { "allowed": { "type": "array", "items": { "type": "string" } } } } },
    })
    .as_object()
    .cloned();
    options.facts.supplied_needs = Some(vec![SuppliedNeed {
        r#type: NeedType { module: "oci://ghcr.io/acme/cluster".into(), name: "ClusterAccess".into() },
        label: "cluster access".into(),
        projects_setting: "access.allowed".into(),
    }]);
    (options, settings)
}

#[tokio::test]
async fn a_need_the_driver_supplies_is_its_listed_projects_alone() {
    let running = started(Options::default()).await;
    let (options, _) = supplying(json!({}));
    let mut of = Offered::with(&running, options).await;
    let kind = json!({ "module": "oci://ghcr.io/acme/cluster", "name": "ClusterAccess" });
    let access = database("access", json!({ "type": kind }));
    of.declares(std::slice::from_ref(&access));
    let detail = "not set: access url; target machine does not allow cluster access for project acme";
    assert_eq!(status(&of.deploy("one").await), failed("inputs_missing", detail));
    let settings = json!({ "settings": { "access": { "allowed": [of.of.of.project] } } });
    let path = format!("targets/{}", of.of.agent.target_id());
    let version = of.of.admin.get(&path).await.ok()["version"].to_string();
    of.of.admin.json(Method::PATCH, &path, &[("if-match", &format!("\"{version}\""))], settings).await.ok();
    assert_eq!(status(&of.deploy("two").await), healthy());
    assert!(of.claims().await.is_empty());
}

#[tokio::test]
async fn a_need_no_claim_can_carry_and_an_address_of_the_provisioner_port_are_refused() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    of.declares(&[database("db", json!({ "parameters": { "seed": "x".repeat(65_536) } }))]);
    let (_, code, detail) = status(&of.deploy("one").await);
    assert_eq!(code, "need_claim_unavailable");
    assert!(detail.starts_with("db: ") && detail.contains("65536"), "{detail}");
    assert!(of.claims().await.is_empty());

    let url = json!({ "path": "site", "type": { "module": "Telo", "name": "PublicUrl" }, "parameters": { "port": "provisioner" }, "fields": { "url": { "env": "SITE" } } });
    of.set(|script| script.contract = support::contract(json!({ "ports": [port("provisioner", "PORT", "telo.run/provisioner+http")] }), json!({ "needs": [url] })));
    assert_eq!(status(&of.deploy("two").await).1, "routing_unavailable");
}

#[tokio::test]
async fn an_agent_that_makes_no_claims_is_sent_none_and_offers_nothing() {
    let running = started(Options::default()).await;
    let mut of = Offered::with(&running, FakeAgentOptions::default()).await;
    let view = of.view().await;
    assert_eq!((&view["available"], &view["type"]), (&json!(false), &Value::Null));
    assert_eq!(status(&of.deploy("one").await).1, "inputs_missing");
    of.declares(&[]);
    assert_eq!(status(&of.deploy("two").await), healthy());
    let told = |of: &Offered| {
        let desired = of.of.desired();
        let items = desired.deployments.iter().filter_map(|item| match item {
            DesiredEnvironment::Present(present) => Some((present.project_id.is_some(), present.need_offering_id.is_some())),
            DesiredEnvironment::Absent(_) => None,
        });
        items.collect::<BTreeSet<_>>()
    };
    assert_eq!(told(&of), BTreeSet::from([(false, false)]));
    // Updated to one that does, it is told, and what its provisioner answers makes the offering available.
    of.of.agent.changed(vec![NEED_CLAIMS_FEATURE.into()], |_| {});
    of.of.agent.report().await.unwrap();
    for _ in 0..3 {
        of.of.catch_up().await;
    }
    assert_eq!(told(&of), BTreeSet::from([(true, false), (true, true)]));
    assert_eq!(of.view().await["available"], true);
}

#[tokio::test]
async fn values_the_store_lost_are_asked_for_once_more() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    let lost = "UPDATE need_claims SET sealed_internal = NULL, internal_fingerprint = NULL WHERE id = ?";
    run_sql(&running, lost, values![text(&claim, "id")]).await;
    // Its agent says it is ready, and that its values were answered.
    of.of.agent.restarted().unwrap();
    for _ in 0..4 {
        of.of.catch_up().await;
    }
    assert_eq!(of.claim("db").await["state"], "ready");
    assert_eq!(count(&running, "need_claims WHERE sealed_internal IS NOT NULL").await, 1);
    let Some(DesiredNeedClaim::Present(item)) = of.item(&claim) else { panic!("no item") };
    assert_eq!(item.attempt, 1);
}

fn config(state: &Path, address: &str) -> Config {
    Options::default().config(address, state)
}

/// Restores the backup under the control plane the agent is driven against.
async fn restored(running: Running, of: &mut Offered, state: &Path, file: &Path) -> Running {
    let running = restored_unheard(running, of, state, file).await;
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    running
}

/// Restored, and its agent not yet heard from.
async fn restored_unheard(running: Running, of: &mut Offered, state: &Path, file: &Path) -> Running {
    let running = restored_under(running, of, state, file).await;
    of.of.agent.restarted().unwrap();
    running
}

/// Restored under an agent that goes on running, and still reports against the state it read before.
async fn restored_under(running: Running, of: &mut Offered, state: &Path, file: &Path) -> Running {
    let port: u16 = running.address.rsplit(':').next().unwrap().parse().unwrap();
    running.killed().await;
    restore(&config(state, "http://localhost:1"), file).await.unwrap_or_else(|refusal| panic!("{refusal}"));
    let running = started(Options { state: Some(state.to_owned()), port: Some(port), ..Options::default() }).await;
    of.of.host = Arc::downgrade(&running.host);
    running
}

async fn backed_up(running: &Running, state: &Path, name: &str) -> std::path::PathBuf {
    let file = state.join(name);
    write_backup(&config(state, &running.address), &file).await.unwrap_or_else(|refusal| panic!("{refusal}"));
    file
}

#[tokio::test]
async fn a_restored_control_plane_takes_its_claims_back_with_their_values() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    let hand = database("queue", json!({}));
    of.declares(std::slice::from_ref(&hand));
    of.set_need("queue", json!({ "values": { "url": "postgres://by-hand" } })).await.ok();
    assert_eq!(status(&of.deploy("one").await), healthy());
    let before = backed_up(&running, state.path(), "before.sqlite").await;
    // Older than the claim: it comes back under its id, attached, and what was set by hand stays that.
    of.declares(&[hand, database("db", json!({}))]);
    let two = of.deploy("two").await;
    assert_eq!(status(&two), healthy());
    let claim = of.claim("db").await;
    let running = restored(running, &mut of, state.path(), &before).await;
    let back = of.claim("db").await;
    assert_eq!((&back["id"], &back["state"], &back["deletesAt"]), (&claim["id"], &json!("ready"), &Value::Null));
    let environment = of.of.environment().await;
    assert_eq!((&environment["currentDeploymentId"], &environment["configurationChanged"]), (&two["id"], &Value::Null));
    assert_eq!(of.url(), Some(internal(&claim)), "its instances read what they read before");
    // The closure the store never had was asked back and taken.
    let closure = format!("closures WHERE closure_key = (SELECT closure_key FROM deployments WHERE id = '{}')", text(&two, "id"));
    assert_eq!(count(&running, &closure).await, 1);
    let needs = of.of.admin.get(&of.path("needs")).await.ok();
    let needs: Vec<&Value> = needs["items"].as_array().unwrap().iter().map(|need| &need["need"]).collect();
    assert_eq!(needs, [&json!("queue")]);
    assert_eq!(status(&of.deploy("three").await), healthy());
    assert_eq!(of.url(), Some(internal(&claim)));

    // Older than its deletion: it is never asked for again under its id.
    let held = backed_up(&running, state.path(), "held.sqlite").await;
    of.set_need("db", json!({ "values": { "url": "postgres://by-hand" } })).await.ok();
    assert_eq!(status(&of.deploy("four").await), healthy());
    of.set(|script| script.need_claim_deletions = Scripted::Waits);
    let path = of.path(&format!("need-claims/{}", text(&claim, "id")));
    assert_eq!(of.delete(&path).await.status, 202);
    of.of.catch_up().await;
    let running = restored(running, &mut of, state.path(), &held).await;
    assert_eq!(of.claims().await[0]["state"], "deleting");
    assert!(matches!(of.item(&claim), Some(DesiredNeedClaim::Absent(_))));
    of.set(|script| script.need_claim_deletions = Scripted::Succeeds);
    for _ in 0..3 {
        of.of.catch_up().await;
    }
    assert!(of.claims().await.is_empty());
    assert_eq!(of.url().as_deref(), Some("postgres://by-hand"));
    drop(running);
}

#[tokio::test]
async fn a_restored_store_that_holds_the_closure_takes_the_deployment_it_lost_with_its_claim() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    let before = backed_up(&running, state.path(), "before.sqlite").await;
    let one = of.deploy("one").await;
    assert_eq!(status(&one), healthy());
    let claim = of.claim("db").await;
    let read: Result<Vec<String>, Failure> = in_read!(&running.host.store, tx => {
        let sql = "SELECT c.closure_key, c.digest, c.application_json, c.inputs_json, c.needs_json FROM closures c \
                   JOIN deployments d ON d.closure_key = c.closure_key WHERE d.id = ?";
        let mut row = tx.get(sql, values![text(&one, "id")]).await?.unwrap();
        ["closure_key", "digest", "application_json", "inputs_json", "needs_json"]
            .into_iter()
            .map(|column| row.take::<String>(column))
            .collect()
    });
    let running = restored_unheard(running, &mut of, state.path(), &before).await;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let mut closure: Vec<Stored> = read.unwrap().into_iter().map(Stored::from).collect();
    closure.push(now.into());
    let held = "INSERT INTO closures (closure_key, digest, blob_key, bytes, unpacked_bytes, files, telo, kernel, \
                platform_json, entry, application_json, inputs_json, needs_json, warnings_json, stored_at) \
                VALUES (?, ?, '', 1, 1, 1, '0.150.0', 'node', '{}', 'app/telo.yaml', ?, ?, ?, '[]', ?)";
    run_sql(&running, held, closure).await;
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    assert_eq!(of.of.environment().await["currentDeploymentId"], one["id"]);
    let back = of.claim("db").await;
    assert_eq!((&back["id"], &back["state"], &back["deletesAt"]), (&claim["id"], &json!("ready"), &Value::Null));
    drop(running);
}

#[tokio::test]
async fn a_claim_of_an_offering_a_restored_store_does_not_know_is_a_check_until_it_is_registered_again() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(of.delete(&format!("need-offerings/{}", of.offering)).await.status, 204);
    let before = backed_up(&running, state.path(), "before.sqlite").await;
    of.offering = text(&of.register("postgres").await.ok(), "id");
    of.of.catch_up().await;
    of.of.catch_up().await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    let running = restored(running, &mut of, state.path(), &before).await;
    assert!(of.claims().await.is_empty());
    let target = of.of.admin.get(&format!("targets/{}", of.of.agent.target_id())).await.ok();
    let codes: Vec<&str> = target["checks"].as_array().unwrap().iter().map(|check| check["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["orphaned_need_claim"]);
    assert!(matches!(of.item(&claim), Some(DesiredNeedClaim::Present(_))), "nothing of it is deleted");
    of.register("postgres").await.ok();
    for _ in 0..4 {
        of.of.catch_up().await;
    }
    let back = of.claim("db").await;
    assert_eq!((&back["id"], &back["state"]), (&claim["id"], &json!("ready")));
    let target = of.of.admin.get(&format!("targets/{}", of.of.agent.target_id())).await.ok();
    assert_eq!(target["checks"], Value::Null);
    drop(running);
}

#[tokio::test]
async fn a_replacement_claim_that_served_after_the_backup_stays_the_need_s() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let mut running = started(options).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let (_, environment) = another_app(&of.of, "Second").await;
    of.set(|script| script.contract = provisioner());
    assert_eq!(status(&deployed(&mut of.of, &environment, "Second", "second").await), healthy());
    of.of.admin.post("need-offerings", json!({ "name": "second", "environmentId": environment })).await.ok();
    of.of.catch_up().await;
    of.of.catch_up().await;
    of.declares(&[database("db", json!({}))]);
    // The backup is taken with the claim of the other offering asked for, then with not even that.
    for (name, offering, claimed) in [("waiting", "second", true), ("unresolved", "postgres", false)] {
        of.set_need("db", json!({ "offering": offering })).await.ok();
        of.set(|script| script.need_claims = Scripted::Waits);
        let shop = support::archive("Shop", name.as_bytes());
        let project = of.of.of.project.clone();
        of.of.admin.put_archive(&project, &shop.digest, shop.bytes).await.ok();
        let body = json!({ "version": { "type": "archive", "digest": shop.digest }, "runtime": { "telo": "0.150.0" } });
        let made = of.of.admin.json(Method::POST, &of.path("deployments"), &[("idempotency-key", name)], body).await.ok();
        let before = of.claims().await.len();
        if claimed {
            while of.claims().await.len() == before {
                of.of.catch_up().await;
            }
        }
        let file = backed_up(&running, state.path(), &format!("{name}.sqlite")).await;
        of.set(|script| script.need_claims = Scripted::Succeeds);
        assert_eq!(status(&of.of.settle(&made).await), healthy(), "{name}");
        let claim = of.claim("db").await;
        running = restored(running, &mut of, state.path(), &file).await;
        let back = of.claim("db").await;
        assert_eq!((&back["id"], &back["deletesAt"]), (&claim["id"], &Value::Null), "{name}");
        assert_eq!(of.of.environment().await["currentDeploymentId"], made["id"], "{name}");
        assert_eq!(count(&running, "deployments WHERE trigger_name = 'claims'").await, 0, "{name}");
    }
    drop(running);
}

/// A backup in which the claim of `db` is detached and past its time.
async fn backed_up_detached(running: &Running, of: &mut Offered, state: &Path, name: &str) -> std::path::PathBuf {
    of.set_need("db", json!({ "values": { "url": "postgres://by-hand" } })).await.ok();
    assert_eq!(status(&of.deploy(name).await), healthy());
    run_sql(running, "UPDATE need_claims SET deletes_at = 0 WHERE need IS NULL", values![]).await;
    backed_up(running, state, &format!("{name}.sqlite")).await
}

/// The claim is taken back and serves, which such a backup does not know.
async fn taken_back(of: &mut Offered, name: &str) {
    of.of.admin.delete(&of.path("needs/db")).await;
    assert_eq!(status(&of.deploy(name).await), healthy());
}

/// Whatever is due is deleted, and the claim is still one that is kept.
async fn kept(running: &Running, of: &Offered, claim: &Value, when: &str) {
    maintained(running).await;
    let claims = of.claims().await;
    assert!(claims.iter().any(|one| one["id"] == claim["id"] && one["state"] == "ready"), "{when}: {claims:?}");
}

const NOT_HEARD: &str = "The environment's machine has not yet said what it runs since the restore. Where that \
                         machine is gone for good, revoke its target's agent.";

#[tokio::test]
async fn no_claim_is_deleted_before_its_machine_has_said_what_it_runs_since_a_restore() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    let path = of.path(&format!("need-claims/{}", text(&claim, "id")));

    let before = backed_up_detached(&running, &mut of, state.path(), "unheard").await;
    taken_back(&mut of, "unheard taken back").await;
    let running = restored_unheard(running, &mut of, state.path(), &before).await;
    kept(&running, &of, &claim, "not heard from").await;
    let refused = of.delete(&path).await;
    assert_eq!((refused.refused(), &refused.body["detail"]), ((409, "need_claim_attached"), &json!(NOT_HEARD)));
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    maintained(&running).await;
    assert_eq!(of.claim("db").await["id"], claim["id"]);

    // Something nobody here knows is on its way when the whole of what the machine holds is heard.
    let before = backed_up_detached(&running, &mut of, state.path(), "rolling").await;
    taken_back(&mut of, "rolling taken back").await;
    of.set(|script| script.deployments = Scripted::Waits);
    let shop = support::archive("Shop", b"on its way");
    of.of.admin.put_archive(&of.of.of.project, &shop.digest, shop.bytes).await.ok();
    let body = json!({ "version": { "type": "archive", "digest": shop.digest }, "runtime": { "telo": "0.150.0" } });
    of.of.admin.json(Method::POST, &of.path("deployments"), &[("idempotency-key", "on-its-way")], body).await.ok();
    for _ in 0..8 {
        of.of.catch_up().await;
    }
    let running = restored(running, &mut of, state.path(), &before).await;
    kept(&running, &of, &claim, "a deployment on its way").await;
    of.set(|script| script.deployments = Scripted::Succeeds);
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    assert_eq!(of.claim("db").await["id"], claim["id"]);

    // The machine says all it holds before it read the restored state.
    let before = backed_up_detached(&running, &mut of, state.path(), "stale").await;
    taken_back(&mut of, "stale taken back").await;
    let running = restored_under(running, &mut of, state.path(), &before).await;
    for _ in 0..4 {
        of.of.agent.report().await.unwrap();
    }
    kept(&running, &of, &claim, "a pass made against the state before").await;
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    assert_eq!(of.claim("db").await["id"], claim["id"]);

    // And where nothing changed since the backup, such a pass does not leave the claim kept for good.
    let before = backed_up_detached(&running, &mut of, state.path(), "unchanged").await;
    let running = restored_under(running, &mut of, state.path(), &before).await;
    for _ in 0..4 {
        of.of.agent.report().await.unwrap();
    }
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    maintained(&running).await;
    for _ in 0..3 {
        of.of.catch_up().await;
    }
    assert_eq!(count(&running, "need_claims").await, 0);

    // A deleted environment's machine says nothing of it: its claim is deleted once the machine was heard out.
    of.of.admin.delete(&of.path("needs/db")).await;
    assert_eq!(status(&of.deploy("again").await), healthy());
    of.delete(&format!("environments/{}", of.of.of.environment)).await.ok();
    of.of.catch_up().await;
    of.of.catch_up().await;
    run_sql(&running, "UPDATE need_claims SET deletes_at = 0 WHERE need IS NULL", values![]).await;
    let deleted = backed_up(&running, state.path(), "deleted.sqlite").await;
    let running = restored(running, &mut of, state.path(), &deleted).await;
    maintained(&running).await;
    for _ in 0..3 {
        of.of.catch_up().await;
    }
    assert_eq!(count(&running, "need_claims").await, 0);
    drop(running);
}

/// Deletes the app of an environment, its machine told.
async fn app_deleted(of: &mut Offered, app: &str) {
    of.of.admin.delete(&format!("apps/{app}")).await.ok();
    of.of.catch_up().await;
    of.of.catch_up().await;
}

/// The app is brought back and its environment resumed, which such a backup does not know.
async fn app_restored(of: &mut Offered, app: &str, environment: &str) {
    of.of.admin.post(&format!("apps/{app}/restore"), json!({})).await.ok();
    of.of.admin.post(&format!("environments/{environment}/resume"), json!({})).await.ok();
    of.of.catch_up().await;
}

async fn app_of(of: &Offered, environment: &str) -> String {
    text(&of.of.admin.get(&format!("environments/{environment}")).await.ok(), "appId")
}

/// Whether an environment is still there, deleted or not, and nothing told its machine to destroy it.
async fn standing(running: &Running, of: &Offered, environment: &str) -> bool {
    let purged = of.of.desired().deployments.iter().any(|item| {
        matches!(item, DesiredEnvironment::Absent(absent) if absent.environment_id == environment && absent.purge)
    });
    count(running, &format!("environments WHERE id = '{environment}'")).await == 1 && !purged
}

async fn checks(of: &Offered) -> Vec<String> {
    let target = of.of.admin.get(&format!("targets/{}", of.of.agent.target_id())).await.ok();
    target["checks"].as_array().into_iter().flatten().map(|check| text(check, "code")).collect()
}

/// On both databases: nothing was restored, so no machine is waited for.
async fn a_deleted_app_goes_after_30_days(options: Options) {
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let environment = of.of.of.environment.clone();
    let app = app_of(&of, &environment).await;
    app_deleted(&mut of, &app).await;
    running.forward(31 * DAY);
    maintained(&running).await;
    of.of.catch_up().await;
    of.of.catch_up().await;
    assert_eq!(count(&running, &format!("environments WHERE id = '{environment}'")).await, 0);
    assert_eq!(count(&running, "need_claims").await, 0);
}

#[tokio::test]
async fn a_deleted_app_and_its_claim_go_after_30_days() {
    a_deleted_app_goes_after_30_days(Options::default()).await;
}

#[tokio::test]
async fn a_deleted_app_and_its_claim_go_after_30_days_on_postgresql_too() {
    let Some(database) = postgres().await else { return };
    a_deleted_app_goes_after_30_days(Options::on(Some(database))).await;
}

#[tokio::test]
async fn an_app_s_end_leaves_the_claim_its_machine_still_uses_to_a_purge() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    let environment = of.of.of.environment.clone();
    let app = app_of(&of, &environment).await;
    app_deleted(&mut of, &app).await;
    let file = backed_up(&running, state.path(), "deleted.sqlite").await;
    app_restored(&mut of, &app, &environment).await;
    assert_eq!(status(&of.deploy("two").await), healthy());
    let running = restored(running, &mut of, state.path(), &file).await;
    running.forward(31 * DAY);
    maintained(&running).await;
    of.of.catch_up().await;
    assert!(standing(&running, &of, &environment).await);
    assert_eq!(count(&running, "need_claims WHERE state = 'ready'").await, 1);
    let left = format!("need_claims WHERE state = 'ready' AND id = '{}'", text(&claim, "id"));
    assert_eq!(count(&running, &left).await, 1);
    assert_eq!(checks(&of).await, ["orphaned_environment"]);

    of.delete(&format!("apps/{app}?purge=true")).await.ok();
    of.of.catch_up().await;
    of.of.catch_up().await;
    assert_eq!(count(&running, "environments WHERE deleted_at IS NOT NULL").await, 0);
    assert_eq!(count(&running, "need_claims").await, 0);
    drop(running);
}

#[tokio::test]
async fn an_environment_past_its_time_in_the_backup_is_not_destroyed_before_its_machine_is_heard() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    let environment = of.of.of.environment.clone();
    let path = format!("environments/{environment}");
    of.delete(&path).await.ok();
    of.of.catch_up().await;
    of.of.catch_up().await;
    let file = backed_up(&running, state.path(), "deleted.sqlite").await;
    of.of.admin.post(&format!("{path}/restore"), json!({})).await.ok();
    of.of.admin.post(&format!("{path}/resume"), json!({})).await.ok();
    assert_eq!(status(&of.deploy("two").await), healthy());
    let running = restored_unheard(running, &mut of, state.path(), &file).await;
    running.forward(31 * DAY);
    maintained(&running).await;
    assert!(standing(&running, &of, &environment).await);
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    maintained(&running).await;
    assert_eq!(of.of.environment().await["deletedAt"], Value::Null);
    assert_eq!(of.claim("db").await["id"], claim["id"]);
    drop(running);
}

#[tokio::test]
async fn a_provisioner_s_environment_is_not_destroyed_while_others_claims_may_be_on_it() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    // Deleted while it held no offering, then brought back and made one again.
    assert_eq!(of.delete(&format!("need-offerings/{}", of.offering)).await.status, 204);
    let (app, environment) = (of.app.clone(), of.environment.clone());
    app_deleted(&mut of, &app).await;
    let file = backed_up(&running, state.path(), "deleted.sqlite").await;
    app_restored(&mut of, &app, &environment).await;
    of.set(|script| script.contract = provisioner());
    assert_eq!(status(&deployed(&mut of.of, &environment, "Postgres", "back").await), healthy());
    of.offering = text(&of.register("postgres").await.ok(), "id");
    of.of.catch_up().await;
    of.of.catch_up().await;
    of.declares(&[database("db", json!({}))]);
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;

    let running = restored_unheard(running, &mut of, state.path(), &file).await;
    running.forward(31 * DAY);
    maintained(&running).await;
    assert!(standing(&running, &of, &environment).await, "before its machine is heard");
    for _ in 0..6 {
        of.of.catch_up().await;
    }
    maintained(&running).await;
    of.of.catch_up().await;
    assert!(standing(&running, &of, &environment).await, "once its machine told of the claim");
    assert!(matches!(of.item(&claim), Some(DesiredNeedClaim::Present(_))));
    let mut told = checks(&of).await;
    told.sort();
    assert_eq!(told, ["orphaned_environment", "orphaned_need_claim"]);
    drop(running);
}

#[tokio::test]
async fn an_admin_who_revoked_a_lost_machine_s_agent_can_delete_its_claim() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    let before = backed_up_detached(&running, &mut of, state.path(), "lost").await;
    let running = restored_unheard(running, &mut of, state.path(), &before).await;
    of.delete(&format!("targets/{}/agent", of.of.agent.target_id())).await;
    kept(&running, &of, &claim, "with no agent, by its time").await;
    let path = of.path(&format!("need-claims/{}", text(&claim, "id")));
    assert_eq!(of.delete(&path).await.status, 202);
    assert!(of.claims().await.iter().all(|one| one["state"] == "deleting"));
    drop(running);
}

#[tokio::test]
async fn a_restore_from_before_the_agent_made_claims_takes_none_for_values_set_by_hand() {
    let state = support::state_dir();
    let options = Options { state: Some(state.path().to_owned()), ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;
    of.of.agent.changed(Vec::new(), |_| {});
    of.of.agent.report().await.unwrap();
    of.of.catch_up().await;
    let before = backed_up(&running, state.path(), "before.sqlite").await;
    of.of.agent.changed(vec![NEED_CLAIMS_FEATURE.into()], |_| {});
    for _ in 0..3 {
        of.of.catch_up().await;
    }
    let two = of.deploy("one").await;
    assert_eq!(status(&two), healthy());
    let claim = of.claim("db").await;
    let running = restored(running, &mut of, state.path(), &before).await;
    let back = of.claim("db").await;
    assert_eq!((&back["id"], &back["deletesAt"]), (&claim["id"], &Value::Null));
    assert_eq!(of.of.admin.get(&of.path("needs")).await.ok()["items"], json!([]));
    assert_eq!(of.of.environment().await["currentDeploymentId"], two["id"]);
    assert_eq!(of.url(), Some(internal(&claim)));
    assert_eq!(count(&running, "targets WHERE resend_wanted = 1").await, 0);
    drop(running);
}

#[tokio::test]
async fn an_environment_is_supplied_nothing_by_the_offering_it_runs() {
    let running = started(Options::default()).await;
    let of = Offered::start(&running).await;
    let path = format!("environments/{}", of.environment);
    assert_eq!(of.of.admin.get(&path).await.ok()["needOfferings"], json!([]));
    let body = json!({ "offering": "postgres" });
    let refused = of.of.admin.json(Method::PUT, &format!("{path}/needs/db"), &[], body).await;
    assert_eq!(refused.refused(), (422, "validation_failed"));
    let error = &refused.body["errors"][0];
    let message = "Offering postgres is this environment's own; open are none.";
    assert_eq!((&error["pointer"], &error["message"]), (&json!("/body/offering"), &json!(message)));
}

#[tokio::test]
async fn an_environment_on_an_agent_that_makes_no_claims_takes_none_and_keeps_the_one_it_has() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    of.set(|script| script.need_offerings = Ok(answers(&[], true)));
    let environment = of.environment.clone();
    of.set(|script| script.contract = provisioner());
    assert_eq!(status(&deployed(&mut of.of, &environment, "Postgres", "external").await), healthy());
    of.of.catch_up().await;
    of.declares(&[database("db", json!({}))]);
    let admin = of.of.admin.clone();
    let elsewhere = Working::start(enrolled_agent(&admin, "elsewhere", FakeAgentOptions::default()).await);
    elsewhere.set(|script| script.contract = needing(&[database("db", json!({}))]));
    let stage = json!({ "name": "Staging", "placement": { "kind": "target", "targetId": elsewhere.target } });
    admin.post(&format!("projects/{}/stages", of.of.of.project), stage).await.ok();
    let made = admin.get("lookup?project=acme&app=shop&stage=staging").await.ok()["environment"].clone();
    let staging = text(&made, "id");
    assert_eq!(made["needOfferings"], json!([]));
    let detail = "not set: db url; db: target elsewhere's agent makes no need claims: update it";
    assert_eq!(status(&deployed(&mut of.of, &staging, "Shop", "one").await), failed("inputs_missing", detail));


    // One that holds a claim keeps it when its agent goes back to an older one.
    assert_eq!(status(&of.deploy("one").await), healthy());
    of.of.agent.changed(Vec::new(), |_| {});
    of.of.agent.report().await.unwrap();
    of.of.catch_up().await;
    assert_eq!(status(&of.deploy("two").await), healthy());
}

#[tokio::test]
async fn an_agent_that_regains_claims_is_sent_the_items_it_missed() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let claim = of.claim("db").await;
    of.set_need("db", json!({ "values": { "url": "postgres://by-hand" } })).await.ok();
    assert_eq!(status(&of.deploy("two").await), healthy());
    of.of.agent.changed(Vec::new(), |_| {});
    of.of.agent.report().await.unwrap();
    of.of.catch_up().await;
    assert_eq!(of.delete(&of.path(&format!("need-claims/{}", text(&claim, "id")))).await.status, 202);
    // It reads past the item it is not sent.
    of.of.catch_up().await;
    of.of.catch_up().await;
    of.of.agent.changed(vec![NEED_CLAIMS_FEATURE.into()], |_| {});
    for _ in 0..3 {
        of.of.catch_up().await;
    }
    assert!(of.claims().await.is_empty());
}

#[tokio::test]
async fn an_environment_whose_claims_cannot_be_rolled_out_stops_no_other() {
    let running = started(Options::default()).await;
    let mut of = Offered::start(&running).await;
    assert_eq!(status(&of.deploy("one").await), healthy());
    let (_, other) = another_app(&of.of, "Orders").await;
    of.set(|script| script.contract = needing(&[database("db", json!({}))]));
    assert_eq!(status(&deployed(&mut of.of, &other, "Orders", "one").await), healthy());
    let mut environments = [of.of.of.environment.clone(), other];
    environments.sort();
    let [broken, sound] = environments;
    // The first looked at cannot be read; the second was given other values than its claim gives.
    let unreadable = "UPDATE deployments SET need_claims_json = 'unreadable' WHERE environment_id = ?";
    run_sql(&running, unreadable, values![&broken]).await;
    let other_values = "UPDATE deployments SET need_claims_json = replace(need_claims_json, '\"fingerprint\":\"', \
                        '\"fingerprint\":\"other') WHERE environment_id = ?";
    run_sql(&running, other_values, values![&sound]).await;
    run_sql(&running, "UPDATE environments SET claims_changed = 1", values![]).await;
    let rolled = format!("deployments WHERE trigger_name = 'claims' AND environment_id = '{sound}'");
    eventually("the other was rolled out", || async { count(&running, &rolled).await == 1 }).await;
}

#[tokio::test]
async fn a_report_holding_a_nul_is_taken_without_it() {
    let Some(server) = postgres().await else { return };
    let running = started(Options::on(Some(server))).await;
    let mut of = Offered::start(&running).await;
    of.set(|script| script.need_claims = refusing("the server\0 is full"));
    let (_, code, detail) = status(&of.deploy("one").await);
    assert_eq!((code.as_str(), detail.as_str()), ("need_claim_unavailable", "db: the server is full"));
    of.set(|script| {
        let mut answer = answers(&["pg\0vector"], false);
        answer.version = "17.0.0".into();
        script.need_offerings = Ok(answer);
    });
    let environment = of.environment.clone();
    of.set(|script| script.contract = provisioner());
    assert_eq!(status(&deployed(&mut of.of, &environment, "Postgres", "again").await), healthy());
    of.of.catch_up().await;
    let view = of.view().await;
    assert_eq!(view["message"], "its provisioner's answer holds a NUL character");
    assert_ne!((&view["version"], &view["features"]), (&json!("17.0.0"), &json!(["pgvector"])));
    of.declares(&[database("db", json!({}))]);
    of.set(|script| script.deployments = refusing("it\0 stopped"));
    assert_eq!(status(&of.deploy("two").await).0, "failed");
}

#[tokio::test]
async fn each_effect_undone_as_it_is_made_is_made_once_by_the_next_step() {
    // A write stopped at a point leaves nothing, as one whose process was killed there.
    let stopped: Arc<Mutex<BTreeSet<&'static str>>> = Arc::default();
    let seen = stopped.clone();
    let faults = Faults::stopping_where(move |at| at.starts_with("claims.") && seen.lock().unwrap().insert(at));
    let running = started(Options { faults, ..Options::default() }).await;
    let of = Deploying::with(&running, makes_claims()).await;
    let source = json!({ "type": "workspace", "path": "apps/postgres", "name": "Postgres" });
    let apps = format!("projects/{}/apps", of.of.project);
    of.admin.post(&apps, json!({ "name": "Postgres", "source": source })).await.ok();
    let provisioners = text(&of.admin.get("lookup?project=acme&app=postgres").await.ok()["environment"], "id");
    let provisions = |content: &'static str| {
        let of = &of;
        let environment = provisioners.clone();
        async move {
            of.agent.set(|script| script.contract = provisioner());
            let archive = support::archive("Postgres", content.as_bytes());
            of.admin.put_archive(&of.of.project, &archive.digest, archive.bytes).await.ok();
            let version = json!({ "type": "archive", "digest": archive.digest });
            let body = json!({ "version": version, "runtime": { "telo": "0.150.0" } });
            let made = of.operation(&environment, "deployments", body).await;
            assert_eq!(status(&of.settled(&made).await), healthy());
            of.agent.set(|script| script.contract = needing(&[database("db", json!({}))]));
        }
    };
    provisions("one").await;
    let body = json!({ "name": "postgres", "environmentId": provisioners });
    let offering = format!("need-offerings/{}", text(&of.admin.post("need-offerings", body).await.ok(), "id"));
    eventually("it answered", || async { of.admin.get(&offering).await.ok()["available"] == true }).await;
    assert_eq!(status(&of.settled(&of.deploy("one").await).await), healthy());
    let claims = format!("projects/{}/need-claims", of.of.project);
    let claim = text(&of.admin.get(&claims).await.ok()["items"][0], "id");

    of.agent.set(|script| drop(script.need_claim_values.insert(claim.clone(), given("postgresql://changed", None))));
    provisions("two").await;
    let deployments = format!("environments/{}/deployments", of.of.environment);
    let rolled = || async {
        let listed = of.admin.get(&deployments).await.ok();
        listed["items"][0]["trigger"] == "claims" && listed["items"][0]["status"] == "healthy"
    };
    eventually("its changed values were rolled out", rolled).await;
    assert_eq!(count(&running, "deployments WHERE trigger_name = 'claims'").await, 1);
    assert_eq!(count(&running, "need_claims").await, 1);

    of.admin.delete(&format!("environments/{}?purge=true", of.of.environment)).await.ok();
    // The fake agent says it again with whatever it is told next.
    eventually("it was gone once", || async { stopped.lock().unwrap().contains("claims.deleted") }).await;
    of.admin.post(&format!("targets/{}/test", of.agent.target), json!({})).await.ok();
    eventually("the claim was deleted", || async { of.admin.get(&claims).await.ok()["items"] == json!([]) }).await;
    let expected = BTreeSet::from(["claims.made", "claims.values", "claims.rolled_out", "claims.deleted"]);
    assert_eq!(*stopped.lock().unwrap(), expected);
}

/// The pinned CLI, where it is built and there is a Node to run it, and that Node's native ABI.
#[cfg(unix)]
fn pinned_cli() -> Option<(PathBuf, String)> {
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../telo/cli/nodejs");
    if !package.join("dist/cli.js").exists() {
        support::skip("@telorun/cli is not built (pnpm install)");
        return None;
    }
    let Ok(node) = Command::new("node").args(["-p", "process.versions.modules"]).output() else {
        support::skip("there is no node");
        return None;
    };
    Some((package.join("bin/telo.mjs"), format!("node-{}", String::from_utf8_lossy(&node.stdout).trim())))
}

/// A registry of the test's own: each artifact one layer holding its `telo.yaml`.
#[cfg(unix)]
#[derive(Default)]
struct Artifacts(BTreeMap<String, Vec<u8>>);

#[cfg(unix)]
impl Artifacts {
    /// Publishes a `telo.yaml` at `repository`, answering the artifact's digest and the pin of the file.
    fn publish(&mut self, repository: &str, version: &str, manifest: &str) -> (String, String) {
        let mut tar = vec![0; 512];
        tar[..9].copy_from_slice(b"telo.yaml");
        tar[100..108].copy_from_slice(b"0000644\0");
        tar[124..136].copy_from_slice(format!("{:011o}\0", manifest.len()).as_bytes());
        tar[148..156].copy_from_slice(b"        ");
        tar[156] = b'0';
        tar[257..265].copy_from_slice(b"ustar\x0000");
        let sum: u32 = tar.iter().map(|byte| u32::from(*byte)).sum();
        tar[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend_from_slice(manifest.as_bytes());
        tar.resize(512 + manifest.len().div_ceil(512) * 512 + 1024, 0);
        let mut layer = GzEncoder::new(Vec::new(), Compression::default());
        layer.write_all(&tar).unwrap();
        let layer = layer.finish().unwrap();
        let described = json!({
            "schemaVersion": 2,
            "layers": [{ "mediaType": "application/vnd.telo.module.manifest.v1+tar", "digest": sha256(&layer), "size": layer.len() }],
        })
        .to_string()
        .into_bytes();
        let digest = sha256(&described);
        self.0.insert(format!("/v2/{repository}/blobs/{}", sha256(&layer)), layer);
        for reference in [version, &digest] {
            self.0.insert(format!("/v2/{repository}/manifests/{reference}"), described.clone());
        }
        let pin = telorun_deploy_protocol::encode_base64url(digest_of(&SHA256, manifest.as_bytes()).as_ref());
        (digest, format!("sha256-{pin}"))
    }

    async fn serve(self) -> Fake {
        // A mirror is told which registry it stands for, as a query.
        Fake::start(move |_, target, _| match self.0.get(target.split('?').next().unwrap_or(target)) {
            Some(bytes) if target.contains("/manifests/") => {
                (200, vec![("content-type", "application/vnd.oci.image.manifest.v1+json".into())], bytes.clone())
            }
            Some(bytes) => (200, vec![], bytes.clone()),
            None => (404, vec![], vec![]),
        })
        .await
    }
}

#[cfg(unix)]
fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", telo_control_plane::random::hex(digest_of(&SHA256, bytes).as_ref()))
}

/// What `telo deploy prepare` writes in `closure.json` of `entry`, run as an agent runs it.
#[cfg(unix)]
async fn prepared((cli, abi): &(PathBuf, String), mirror: u16, root: &Path, entry: &str) -> Value {
    let mirror = format!("http://127.0.0.1:{mirror}");
    let given = match entry.starts_with("oci://") {
        true => entry.to_owned(),
        false => root.join(entry).display().to_string(),
    };
    let mut command = Command::new("node");
    command.arg(cli).args(["deploy", "prepare", "--contract", "1", "--platform", "linux/amd64/glibc"]);
    command.args(["--abi", abi, "--entry", &given, "--output"]).arg(root);
    command.env("TELO_CACHE_DIR", root.join("cache")).env("TELO_OCI_MIRRORS", format!("*={mirror}"));
    command.env("TELO_SOURCE_MIRROR", format!("{mirror}/sources"));
    let output = tokio::task::spawn_blocking(move || command.output().unwrap()).await.unwrap();
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    assert!(output.status.success(), "{}\n{}", said(&output.stdout), said(&output.stderr));
    serde_json::from_slice(&std::fs::read(root.join("closure.json")).unwrap()).unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn a_need_type_the_pinned_cli_writes_as_its_path_in_the_closure_is_claimed_and_shown_as_published() {
    let Some(cli) = pinned_cli() else { return };
    let mut artifacts = Artifacts::default();
    let library = concat!(
        "kind: Telo.Library\nmetadata: { name: Postgres, version: 1.0.0 }\nexports: { kinds: [DatabaseAccess] }\n",
        "---\nkind: Telo.NeedType\nmetadata: { name: DatabaseAccess }\nversion: semver\n",
        "fields: { url: { title: URL, type: string, x-telo-sensitive: true } }\nrequired: [url]\n",
    );
    let (_, pin) = artifacts.publish("telorun/postgres", "1.0.0", library);
    let shop = format!(
        "kind: Telo.Application\nmetadata: {{ name: Shop, version: 1.0.0 }}\n\
         imports:\n  Postgres: oci://ghcr.io/telorun/postgres@1.0.0#{pin}\n\
         needs:\n  db: {{ kind: Postgres.DatabaseAccess }}\ntargets:\n  - !ref address\n\
         ---\nkind: Telo.Value\nmetadata: {{ name: address }}\nvalue: !cel \"resources.db.url\"\n"
    );
    let (digest, pin) = artifacts.publish("acme/shop", "1.0.0", &shop);
    let registry = artifacts.serve().await;
    let origin = format!("http://127.0.0.1:{}", registry.port);
    let options = Options { registry_stand_ins: vec![("ghcr.io".to_owned(), origin)], ..Options::default() };
    let running = started(options).await;
    let mut of = Offered::start(&running).await;

    let published = format!("oci://ghcr.io/acme/shop@{digest}#{pin}");
    for (name, entry) in [("Local", "app/telo.yaml"), ("Nested", "app/a/b/telo.yaml"), ("Published", &published)] {
        let root = support::state_dir();
        let archived = !entry.starts_with("oci://");
        if archived {
            let manifest = root.path().join(entry);
            std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
            std::fs::write(manifest, &shop).unwrap();
        }
        let closure = prepared(&cli, registry.port, root.path(), entry).await;
        let object = |member: &str| closure[member].as_object().unwrap().clone();
        of.set(|script| {
            script.contract.entry = entry.to_owned();
            (script.contract.inputs, script.contract.needs) = (object("inputs"), object("needs"));
        });
        let (_, environment) = if archived {
            another_app(&of.of, name).await
        } else {
            app_of_source(&of.of, name, json!({ "type": "oci", "ref": "ghcr.io/acme/shop" })).await
        };
        let version = if archived {
            let archive = support::archive_at(name, entry, shop.as_bytes());
            of.of.admin.put_archive(&of.of.of.project, &archive.digest, archive.bytes).await.ok();
            json!({ "type": "archive", "digest": archive.digest })
        } else {
            json!({ "type": "oci", "ref": "ghcr.io/acme/shop", "version": "1.0.0" })
        };
        let body = json!({ "version": version, "runtime": { "telo": "0.150.0" } });
        let key = telo_control_plane::random::random_hex().unwrap();
        let path = format!("environments/{environment}/deployments");
        let made = of.of.admin.json(Method::POST, &path, &[("idempotency-key", &key)], body).await.ok();
        let done = of.of.settle(&made).await;

        assert_eq!(status(&done), healthy(), "{entry}");
        assert_eq!(done["spec"]["needsReport"]["needs"][0]["type"]["module"], POSTGRES, "{entry}");
        let claims = of.of.admin.get(&format!("environments/{environment}/need-claims")).await.ok();
        assert_eq!((&claims["items"][0]["need"], &claims["items"][0]["state"]), (&json!("db"), &json!("ready")), "{entry}");
        // The control plane asked for the entry the CLI was given, which is what the report's paths are relative to.
        let sent = of.of.desired().deployments.iter().find_map(|item| match item {
            DesiredEnvironment::Present(one) if one.environment_id == environment => {
                one.deployment.as_ref().map(|deployment| deployment.entry.clone())
            }
            _ => None,
        });
        assert_eq!(sent.as_deref(), closure["entry"].as_str());
    }
}
