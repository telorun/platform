//! Scale to zero: what a placement makes of it, what an environment serves of it, and how it follows what its agent
//! reports, against a fake agent that says it as an agent does.

mod support;

use std::sync::Arc;

use serde_json::{json, Value};
use support::{text, Client, Options, Running, Stepped};
use telo_agent_protocol::fake_agent::FakeAgentOptions;
use telo_agent_protocol::{ApplicationContract, MachineLimits, Outcome, SCALE_TO_ZERO_FEATURE};
use telo_control_plane::backups::{restore, write_backup};
use telo_control_plane::config::Config;
use telorun_deploy_protocol::OutcomeCode;
use telorun_http_transport::http::Method;
use telorun_http_transport::{Body, Deadlines, EgressPolicy, HttpClient};

const FEATURE: &str = SCALE_TO_ZERO_FEATURE;

fn declared(ports: Value) -> ApplicationContract {
    let inputs = json!({ "variables": [], "secrets": [], "ports": ports });
    support::contract(inputs, json!({ "needs": [], "applications": [] }))
}

/// An app that listens for connections.
fn listening() -> ApplicationContract {
    declared(json!([{ "name": "http", "env": "PORT", "default": 8080, "protocol": "http", "transport": "tcp", "exposure": "network" }]))
}

/// An app no connection could start: it declares no port open to the network.
fn silent() -> ApplicationContract {
    declared(json!([{ "name": "metrics", "env": "METRICS", "default": 9090, "protocol": "http", "transport": "tcp", "exposure": "local" }]))
}

fn required() -> Option<MachineLimits> {
    Some(serde_json::from_value(json!({ "scaleToZero": "required" })).unwrap())
}

fn agent(features: &[&str], limits: Option<MachineLimits>) -> FakeAgentOptions {
    let mut options = FakeAgentOptions::default();
    options.features = features.iter().map(|word| (*word).to_owned()).collect();
    options.facts.limits = limits;
    options
}

async fn started(options: Options) -> Running {
    Running::start(options).await.unwrap_or_else(|refusal| panic!("{refusal}"))
}

fn path(of: &Stepped) -> String {
    format!("environments/{}", of.of.environment)
}

async fn scaled(of: &Stepped, body: Value) -> support::Answered {
    of.admin.post(&format!("{}/scale", path(of)), body).await
}

/// What the environment serves of scale to zero.
async fn served(of: &Stepped) -> Value {
    let view = of.environment().await;
    json!({
        "limit": view["limits"]["scaleToZero"],
        "scaleToZero": view["scaleToZero"],
        "scaledToZero": view["scaledToZero"],
        "status": view["scaleStatus"],
        "code": view["scaleErrorCode"],
        "message": view["scaleErrorMessage"],
        "detail": view["scaleErrorDetail"],
        "ready": view["readyReplicas"],
    })
}

fn asleep(of: &Stepped, sleeping: bool) {
    let script = of.agent.script();
    let mut script = script.lock().unwrap();
    match sleeping {
        true => script.asleep.insert(of.of.environment.clone()),
        false => script.asleep.remove(&of.of.environment),
    };
}

fn failing(of: &Stepped, failure: Option<Outcome>) {
    let script = of.agent.script();
    let mut script = script.lock().unwrap();
    match failure {
        Some(outcome) => script.scaling.insert(of.of.environment.clone(), outcome),
        None => script.scaling.remove(&of.of.environment),
    };
}

fn ready(of: &Stepped, count: Option<u64>) {
    let script = of.agent.script();
    let mut script = script.lock().unwrap();
    match count {
        Some(count) => script.ready.insert(of.of.environment.clone(), count),
        None => script.ready.remove(&of.of.environment),
    };
}

fn outcome(code: &str, message: &str, detail: Option<&str>) -> Outcome {
    serde_json::from_value(json!({ "code": code, "message": message, "detail": detail })).unwrap()
}

#[tokio::test]
async fn a_placement_is_required_optional_or_unavailable_by_what_its_agent_says_and_refuses_what_it_cannot() {
    // (what the agent lists, what its configuration limits) and what is served, then what `scale` refuses.
    let cases = [
        (agent(&[], None), "unavailable", false, Some(true)),
        (agent(&[FEATURE], None), "optional", false, None),
        (agent(&[FEATURE], required()), "required", true, Some(false)),
        // An agent that withholds its feature still enforces its limit, and says it where it can.
        (agent(&[], required()), "required", true, Some(false)),
    ];
    for (options, limit, before, refused) in cases {
        let running = started(Options::default()).await;
        let mut of = Stepped::start(&running, options).await;
        of.agent.script().lock().unwrap().contract = listening();
        of.deploy("one").await;
        let view = of.environment().await;
        assert_eq!((&view["limits"]["scaleToZero"], &view["scaleToZero"]), (&json!(limit), &json!(before)));
        if let Some(asked) = refused {
            let answer = scaled(&of, json!({ "scaleToZero": asked })).await;
            let pointer = answer.body["errors"][0]["pointer"].clone();
            assert_eq!((answer.status, pointer), (422, json!("/body/scaleToZero")), "{}", answer.body);
        } else {
            // Chosen: in force at once, and still awake until it idles out.
            let view = scaled(&of, json!({ "scaleToZero": true })).await.ok();
            assert_eq!((&view["scaleToZero"], &view["scaledToZero"], &view["scaleStatus"]), (&json!(true), &json!(false), &json!("applied")));
        }
        // A stored false is served true under `required`, whatever was asked.
        assert_eq!(of.environment().await["scaleToZero"], json!(limit == "required" || refused.is_none()));
    }
}

#[tokio::test]
async fn the_agent_is_asked_only_what_is_true_and_only_if_it_lists_the_feature_and_is_told_again_when_that_changes() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], None)).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("one").await;
    assert_eq!(of.present().scale_to_zero, None);
    scaled(&of, json!({ "scaleToZero": true })).await.ok();
    of.catch_up().await;
    assert_eq!(of.present().scale_to_zero, Some(true));
    // Its features go away: the placement says it cannot, and the agent is no longer told.
    of.agent.changed(Vec::new(), |_| {});
    of.agent.report().await.unwrap();
    of.catch_up().await;
    let now = served(&of).await;
    assert_eq!((&now["limit"], &now["scaleToZero"], &now["scaledToZero"]), (&json!("unavailable"), &json!(false), &json!(false)));
    assert_eq!(of.present().scale_to_zero, None);
    // They come back: what was asked is in force again, and sent again.
    of.agent.changed(vec![FEATURE.to_owned()], |_| {});
    of.agent.report().await.unwrap();
    of.catch_up().await;
    assert_eq!((served(&of).await["scaleToZero"].clone(), of.present().scale_to_zero), (json!(true), Some(true)));
}

#[tokio::test]
async fn a_version_nothing_can_start_fails_into_a_new_environment_and_is_never_stopped_where_one_already_runs() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], None)).await;
    // Chosen, then a version with no port a connection reaches: refused where nothing runs yet.
    scaled(&of, json!({ "scaleToZero": true })).await.ok();
    of.agent.script().lock().unwrap().contract = silent();
    let failed = of.deploy("a").await;
    assert_eq!((text(&failed, "status"), failed["error"]["code"].clone()), ("failed".into(), json!("version_not_wakeable")));
    assert_eq!(failed["error"]["message"], "Nothing can start this app on demand: it declares no TCP port open to the network.");
    // A version that listens serves, and then the silent one is refused beside it.
    of.agent.script().lock().unwrap().contract = listening();
    let listens = of.deploy("b").await;
    assert_eq!(text(&listens, "status"), "healthy");
    of.agent.script().lock().unwrap().contract = silent();
    let refused = of.deploy("c").await;
    assert_eq!(refused["error"]["code"], "version_not_wakeable");
    assert_eq!(of.environment().await["currentDeploymentId"], listens["id"]);
    // Turning it off lets it in, then turning it on is refused over it.
    scaled(&of, json!({ "scaleToZero": false })).await.ok();
    let silent_one = of.deploy("d").await;
    assert_eq!(text(&silent_one, "status"), "healthy");
    let answer = scaled(&of, json!({ "scaleToZero": true })).await;
    assert_eq!(answer.refused(), (409, "version_not_wakeable"), "{}", answer.body);
    assert_eq!(of.environment().await["scaleToZero"], false);
}

#[tokio::test]
async fn a_version_running_when_the_limit_arrives_keeps_running_and_says_so_until_one_that_can_sleep_serves() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], None)).await;
    of.agent.script().lock().unwrap().contract = listening();
    let first = of.deploy("a").await;
    of.agent.script().lock().unwrap().contract = silent();
    scaled(&of, json!({ "scaleToZero": false })).await.ok();
    let second = of.deploy("b").await;
    assert_eq!(text(&second, "status"), "healthy");
    assert_eq!(served(&of).await["status"], "applied");
    // The limit arrives; the agent, which stops nothing that cannot wake, reports no scaling failure.
    of.agent.changed(vec![FEATURE.to_owned()], |facts| facts.limits = required());
    of.agent.report().await.unwrap();
    of.catch_up().await;
    let now = served(&of).await;
    assert_eq!(
        (&now["status"], &now["code"], &now["message"], &now["detail"], &now["scaledToZero"]),
        (
            &json!("failing"),
            &json!("version_not_wakeable"),
            &json!("Nothing can start this app on demand: it declares no TCP port open to the network."),
            &Value::Null,
            &json!(false)
        )
    );
    // Deployments go on whatever the trigger, and a rollback returns to one that can sleep.
    assert_eq!(text(&of.deploy("c").await, "status"), "healthy");
    let back = of.operate("rollback", json!({ "deploymentId": first["id"] })).await;
    assert_eq!(text(&of.settle(&back).await, "status"), "healthy");
    assert_eq!(served(&of).await["status"], "applied");
    // A failure its agent reports for a change of the count wins over the one the control plane computes.
    of.agent.script().lock().unwrap().contract = silent();
    assert_eq!(text(&of.deploy("d").await, "status"), "failed");
    let back = of.operate("rollback", json!({ "deploymentId": second["id"] })).await;
    assert_eq!(text(&of.settle(&back).await, "status"), "healthy");
    assert_eq!(served(&of).await["code"], "version_not_wakeable");
    failing(&of, Some(outcome("capacity_exceeded", "There is no room for this where the environment runs.", Some("memory"))));
    scaled(&of, json!({ "replicas": 2 })).await.ok();
    of.catch_up().await;
    let now = served(&of).await;
    assert_eq!((&now["status"], &now["code"], &now["detail"]), (&json!("failing"), &json!("capacity_exceeded"), &json!("memory")));
    failing(&of, None);
    // Lifting the limit clears it.
    of.agent.changed(vec![FEATURE.to_owned()], |facts| facts.limits = None);
    of.agent.report().await.unwrap();
    of.catch_up().await;
    let now = served(&of).await;
    assert_eq!((&now["status"], &now["code"], &now["scaleToZero"]), (&json!("applied"), &Value::Null, &json!(false)));
}

#[tokio::test]
async fn an_environment_at_zero_is_served_asleep_until_the_setting_goes_out_of_force() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], None)).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    scaled(&of, json!({ "scaleToZero": true })).await.ok();
    asleep(&of, true);
    of.catch_up().await;
    let now = served(&of).await;
    assert_eq!(
        (&now["scaleToZero"], &now["scaledToZero"], &now["status"], &now["ready"]),
        (&json!(true), &json!(true), &json!("applied"), &json!(0))
    );
    // A count changed at zero wakes nothing, and the status stands.
    let view = scaled(&of, json!({ "replicas": 2 })).await.ok();
    assert_eq!((&view["scaledToZero"], &view["scaleStatus"], &view["replicas"]), (&json!(true), &json!("applied"), &json!(2)));
    // Off at zero: awake and waiting for instances at once, before the agent says anything.
    let view = scaled(&of, json!({ "scaleToZero": false })).await.ok();
    assert_eq!((&view["scaleToZero"], &view["scaledToZero"], &view["scaleStatus"]), (&json!(false), &json!(false), &json!("pending")));
    of.catch_up().await;
    assert_eq!(served(&of).await["status"], "pending", "a report that still says it sleeps settles nothing");
    asleep(&of, false);
    of.catch_up().await;
    assert_eq!(served(&of).await["status"], "applied");
}

#[tokio::test]
async fn a_limit_that_lifts_at_zero_wakes_the_environment_and_a_suspended_one_is_never_asleep() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], required())).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    asleep(&of, true);
    of.catch_up().await;
    assert_eq!(served(&of).await["scaledToZero"], true);
    of.agent.changed(vec![FEATURE.to_owned()], |facts| facts.limits = None);
    of.agent.report().await.unwrap();
    let now = served(&of).await;
    assert_eq!((&now["limit"], &now["scaleToZero"], &now["scaledToZero"], &now["status"]), (&json!("optional"), &json!(false), &json!(false), &json!("pending")));
    // Back under the limit and asleep, then suspended: nothing sleeps that runs nothing.
    of.agent.changed(vec![FEATURE.to_owned()], |facts| facts.limits = required());
    of.agent.report().await.unwrap();
    assert_eq!(served(&of).await["scaledToZero"], true);
    of.operate("suspend", json!({})).await;
    assert_eq!(served(&of).await["scaledToZero"], false);
}

#[tokio::test]
async fn a_restored_environment_resumed_does_not_read_as_asleep() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], required())).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    asleep(&of, true);
    of.catch_up().await;
    assert_eq!(served(&of).await["scaledToZero"], true);
    of.admin.delete(&path(&of)).await.ok();
    of.admin.post(&format!("{}/restore", path(&of)), json!({})).await.ok();
    of.operate("resume", json!({})).await;
    assert_eq!(served(&of).await["scaledToZero"], false);
}

#[tokio::test]
async fn a_report_that_lifts_the_limit_and_says_asleep_is_judged_by_the_limit_it_says() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], None)).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    scaled(&of, json!({ "replicas": 2 })).await.ok();
    ready(&of, Some(1));
    of.catch_up().await;
    assert_eq!(served(&of).await["status"], "pending");
    of.agent.changed(vec![FEATURE.to_owned()], |facts| facts.limits = required());
    asleep(&of, true);
    of.agent.report().await.unwrap();
    let now = served(&of).await;
    assert_eq!((&now["scaledToZero"], &now["status"]), (&json!(true), &json!("applied")));
}

#[tokio::test]
async fn a_failed_start_is_told_with_its_message_and_detail_through_every_retry_until_one_succeeds() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], required())).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    asleep(&of, true);
    let message = "The app's instances keep exiting (exit code 1).";
    for detail in ["Error: connect ECONNREFUSED 10.0.3.7:5432", "Error: connect ETIMEDOUT 10.0.3.7:5432"] {
        failing(&of, Some(outcome("rollout_failed", message, Some(detail))));
        of.catch_up().await;
        let now = served(&of).await;
        assert_eq!(
            (&now["scaledToZero"], &now["status"], &now["code"], &now["message"], &now["detail"]),
            (&json!(true), &json!("failing"), &json!("rollout_failed"), &json!(message), &json!(detail))
        );
    }
    // A start that succeeds clears all three.
    failing(&of, None);
    asleep(&of, false);
    of.catch_up().await;
    let now = served(&of).await;
    assert_eq!(
        (&now["scaledToZero"], &now["status"], &now["code"], &now["message"], &now["detail"]),
        (&json!(false), &json!("applied"), &Value::Null, &Value::Null, &Value::Null)
    );
}

#[tokio::test]
async fn a_woken_environment_is_pending_until_every_replica_is_ready_after_a_clean_sleep_and_after_a_failed_start() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], required())).await;
    of.agent.script().lock().unwrap().contract = listening();
    scaled(&of, json!({ "replicas": 2 })).await.ok();
    of.deploy("a").await;
    for failed in [false, true] {
        asleep(&of, true);
        if failed {
            failing(&of, Some(outcome("rollout_failed", "The app's instances keep exiting.", Some("exit 1"))));
        }
        of.catch_up().await;
        assert_eq!(served(&of).await["status"], if failed { "failing" } else { "applied" });
        // One instance is ready: the failure of the start before is over, the wake is not.
        failing(&of, None);
        asleep(&of, false);
        ready(&of, Some(1));
        of.catch_up().await;
        let now = served(&of).await;
        assert_eq!(
            (&now["scaledToZero"], &now["status"], &now["code"], &now["message"], &now["ready"]),
            (&json!(false), &json!("pending"), &Value::Null, &Value::Null, &json!(1)),
            "after a start that failed: {failed}"
        );
        // A failure the same report carries still wins.
        failing(&of, Some(outcome("rollout_timeout", "No room.", None)));
        of.catch_up().await;
        assert_eq!(served(&of).await["status"], "failing");
        failing(&of, None);
        ready(&of, None);
        of.catch_up().await;
        assert_eq!(served(&of).await["status"], "applied");
    }
}

#[tokio::test]
async fn a_failure_stored_before_its_message_was_kept_is_told_by_its_codes_sentence() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], required())).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    asleep(&of, true);
    failing(&of, Some(outcome("rollout_failed", "The app's instances keep exiting.", None)));
    of.catch_up().await;
    let sql = "UPDATE environments SET scale_error_message = NULL WHERE id = ?";
    let id = of.of.environment.clone();
    let store = &running.host.store;
    let done: Result<_, telo_control_plane::error::Failure> =
        telo_control_plane::in_write!(store, tx => tx.run(sql, telo_control_plane::values![&id]).await);
    done.unwrap();
    let now = served(&of).await;
    assert_eq!(
        (&now["status"], &now["code"], &now["message"]),
        (&json!("failing"), &json!("rollout_failed"), &json!(OutcomeCode::RolloutFailed.info().example))
    );
}

#[tokio::test]
async fn output_is_answered_at_zero_and_is_nothing_where_suspended_or_nothing_is_deployed() {
    let running = started(Options::default()).await;
    let mut of = Stepped::start(&running, agent(&[FEATURE], required())).await;
    let logs = format!("{}/logs", path(&of));
    assert_eq!(of.admin.get(&logs).await.status, 204);
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    asleep(&of, true);
    of.catch_up().await;
    let request = of.admin.request(Method::GET, &logs).body(Body::empty()).unwrap();
    let http = HttpClient::tcp(None, EgressPolicy::open());
    let answer = http.send(request, Deadlines::default()).await.unwrap();
    assert_eq!(answer.status(), 200);
    drop(answer);
    of.operate("suspend", json!({})).await;
    assert_eq!(of.admin.get(&logs).await.status, 204);
}

fn config(state: &std::path::Path, address: &str) -> Config {
    Config::from_env(|name| match name {
        "TELO_CONTROL_PLANE_STATE_DIR" => Some(state.display().to_string()),
        "TELO_CONTROL_PLANE_PUBLIC_URL" => Some(address.to_owned()),
        _ => None,
    })
    .map_err(|error| error.0)
    .unwrap()
}

#[tokio::test]
async fn a_control_plane_restored_from_before_the_setting_was_turned_on_adopts_it_from_what_its_agent_holds() {
    let state = support::state_dir();
    let options = |port| Options { state: Some(state.path().to_owned()), port, ..Options::default() };
    let running = started(options(None)).await;
    let port: u16 = running.address.rsplit(':').next().unwrap().parse().unwrap();
    let mut of = Stepped::start(&running, agent(&[FEATURE], None)).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    let file = state.path().join("backup.sqlite");
    assert!(write_backup(&config(state.path(), &running.address), &file).await.unwrap_or_else(|refusal| panic!("{refusal}")));
    // After the backup: chosen, and asleep.
    scaled(&of, json!({ "scaleToZero": true })).await.ok();
    asleep(&of, true);
    of.catch_up().await;
    let admin: Client = of.admin.clone();
    let environment = path(&of);
    running.killed().await;
    restore(&config(state.path(), "http://localhost:1"), &file).await.unwrap_or_else(|refusal| panic!("{refusal}"));
    let running = started(options(Some(port))).await;
    of.host = Arc::downgrade(&running.host);
    assert_eq!(admin.get(&environment).await.ok()["scaleToZero"], false);
    of.agent.restarted().unwrap();
    of.agent.report().await.unwrap();
    of.catch_up().await;
    let view = admin.get(&environment).await.ok();
    assert_eq!((&view["scaleToZero"], &view["scaledToZero"]), (&json!(true), &json!(true)));
}

#[tokio::test]
async fn a_control_plane_restored_from_before_the_setting_was_turned_off_adopts_the_off_from_what_its_agent_holds() {
    let state = support::state_dir();
    let options = |port| Options { state: Some(state.path().to_owned()), port, ..Options::default() };
    let running = started(options(None)).await;
    let port: u16 = running.address.rsplit(':').next().unwrap().parse().unwrap();
    let mut of = Stepped::start(&running, agent(&[FEATURE], None)).await;
    of.agent.script().lock().unwrap().contract = listening();
    of.deploy("a").await;
    scaled(&of, json!({ "scaleToZero": true })).await.ok();
    of.catch_up().await;
    let file = state.path().join("backup.sqlite");
    assert!(write_backup(&config(state.path(), &running.address), &file).await.unwrap_or_else(|refusal| panic!("{refusal}")));
    // After the backup: turned off, which its agent holds.
    scaled(&of, json!({ "scaleToZero": false })).await.ok();
    of.catch_up().await;
    let admin: Client = of.admin.clone();
    let environment = path(&of);
    running.killed().await;
    restore(&config(state.path(), "http://localhost:1"), &file).await.unwrap_or_else(|refusal| panic!("{refusal}"));
    let running = started(options(Some(port))).await;
    of.host = Arc::downgrade(&running.host);
    assert_eq!(admin.get(&environment).await.ok()["scaleToZero"], true);
    of.agent.restarted().unwrap();
    of.agent.report().await.unwrap();
    of.catch_up().await;
    assert_eq!(admin.get(&environment).await.ok()["scaleToZero"], false);
}
