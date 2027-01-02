//! What an app in a namespace of its own (`<prefix>-app-<label>`) is in the cluster, held object by object to what
//! the release before stages had namespaces wrote of the same: an upgrade of the agent changes nothing of it. No Node
//! twin.

use serde_json::{json, Map, Value};
use telo_agent_protocol::{
    CopyRole, Deployment, Desired, DesiredEnvironment, DesiredVolume, PortProtocol, VolumeAccess, VolumeCopy, VolumeMount,
};
use tokio::task::LocalSet;

use super::api::Resource;
use super::driver_tests::{
    agent_of, closure_needing, deployment, healthy, running, take, until, volume, world, World, APPLICATIONS, ENVIRONMENT, OWN, VOLUME,
};
use super::offerings_tests::{
    access, allow, api_server_answers, claim, claimed, claimant_of, declared, deployed, environment, leading, port, rule,
    CLAIMANT, CLAIMANT_NAMESPACE, PROJECT,
};
use super::routing::Layer;
use super::scale_to_zero_tests::{instances, pods_come_up, sleeps, Loopback};
use super::MACHINE_LABEL;
use crate::driver::Offerings;
use crate::machine::run::PROVISIONER_PROTOCOL;

const FIRST: &str = "dpl_aaaaaaaaaa";
/// What the release before wrote, by the routing layer and `<namespace>/<kind>/<name>`; never written again.
const BEFORE: &str = include_str!("__fixtures__/own-namespace.json");

/// An object without what the server and the kubelet of the test say of it, and without what each run draws anew.
fn written(mut object: Value, drawn: &[(String, &str)]) -> Value {
    object.as_object_mut().unwrap().remove("status");
    for server_s in ["managedFields", "uid", "resourceVersion", "generation"] {
        object["metadata"].as_object_mut().unwrap().remove(server_s);
    }
    // The hash of an object that holds something drawn.
    object["metadata"]["annotations"].as_object_mut().map(|annotations| annotations.remove("deploy.telo.run/applied-hash"));
    if object["kind"] == "Service" {
        object["spec"].as_object_mut().unwrap().remove("clusterIP");
    }
    if object["metadata"]["ownerReferences"][0]["kind"] == "Job" {
        // A copy's Job is made once per step, with a token of its own.
        object["metadata"]["ownerReferences"][0]["uid"] = json!("<the Job's uid>");
        object["data"]["token"] = json!("<token>");
    }
    let mut text = object.to_string();
    for (said, drawn) in drawn {
        text = text.replace(said, drawn);
    }
    serde_json::from_str(&text).unwrap()
}

/// Every object of the agent's in the namespaces of the two apps, and what it wrote beside its relay.
fn objects(world: &World, drawn: &[(String, &str)], into: &mut Map<String, Value>) {
    let fake = &world.fake;
    let kinds = [
        Resource::secrets(), Resource::services(), Resource::deployments(), Resource::stateful_sets(), Resource::network_policies(),
        Resource::persistent_volume_claims(), Resource::ingresses(), Resource::http_routes("v1"), Resource::endpoint_slices(),
        Resource::service_accounts(), Resource::roles(), Resource::role_bindings(), Resource::jobs(),
    ];
    let mut keep = |namespace: Option<&str>, kind: &Resource, name: &str| {
        let object = fake.object(kind, namespace, name).unwrap();
        // Kubernetes' own slice carries the Service's labels.
        let kubernetes = object["metadata"]["labels"]["endpointslice.kubernetes.io/managed-by"] == "endpointslice-controller.k8s.io";
        if object["metadata"]["labels"][MACHINE_LABEL].is_string() && !kubernetes {
            into.insert(format!("{}/{}/{name}", namespace.unwrap_or_default(), kind.kind), written(object, drawn));
        }
    };
    for namespace in [APPLICATIONS, CLAIMANT_NAMESPACE] {
        keep(None, &Resource::namespaces(), namespace);
        kinds.iter().for_each(|kind| fake.names(kind, Some(namespace)).iter().for_each(|name| keep(Some(namespace), kind, name)));
    }
    let policies = Resource::network_policies();
    fake.names(&policies, Some(OWN)).iter().for_each(|name| keep(Some(OWN), &policies, name));
}

/// An offering that has namespace access, writes a volume alone, is routed and sleeps, and what claims from it, as
/// they are written from a first deployment to the sleep.
async fn told_of(layer: Option<Layer>, loopback: Loopback) -> Value {
    let world = world(true).await;
    api_server_answers(&world);
    pods_come_up(&world, loopback, |_| running(true));
    let ports = [declared("api", "tcp", Some(PROVISIONER_PROTOCOL)), declared("http", "tcp", None)];
    let (bytes, closure) = closure_needing("1.0.0", &json!({ "ports": ports }), &json!({ "needs": [access(json!([rule("queues")]))] }));
    world.serves([(bytes, closure.clone())]);
    let offered = Deployment {
        ports: vec![port("api", 8099, PortProtocol::Tcp), port("http", 8080, PortProtocol::Tcp)],
        mounts: vec![VolumeMount { volume_id: VOLUME.into(), at: "needs/data".into(), access: VolumeAccess::SingleWriter }],
        ..deployment(FIRST, &closure)
    };
    let claimant = claimant_of(&world);
    let item = |generation: u64, scales: bool, copy: Option<VolumeCopy>| -> Desired {
        let mut desired = claimed(generation, &offered, &claimant, claim());
        let routes = match &super::driver_tests::desired(1, None, false).deployments[0] {
            DesiredEnvironment::Present(item) => item.routes.clone(),
            DesiredEnvironment::Absent(_) => Vec::new(),
        };
        let item = environment(&mut desired);
        (item.routes, item.replicas, item.project_id) = (routes, 1, Some(PROJECT.into()));
        item.scale_to_zero = scales.then_some(true);
        let DesiredVolume::Present(volume) = volume(VolumeAccess::SingleWriter) else { unreachable!() };
        desired.volumes = vec![DesiredVolume::Present(telo_agent_protocol::PresentVolume { generation, copy, ..volume })];
        desired
    };
    let mut told = Map::new();
    LocalSet::new()
        .run_until(async {
            let offers = instances(loopback, FIRST).await;
            let mut parts = leading(&world, loopback).await;
            if let Some(layer) = layer {
                parts.layer = layer;
            }
            parts.settings.image.pull_secrets = vec!["agent-pull".into()];
            parts.settings.runtime_image.pull_secrets = vec!["runtime-pull".into()];
            for name in ["agent-pull", "runtime-pull"] {
                let secret = json!({ "metadata": { "name": name }, "type": "kubernetes.io/dockerconfigjson", "data": { ".dockerconfigjson": "e30=" } });
                world.fake.put(&Resource::secrets(), Some(OWN), secret);
            }
            let store = parts.store.read_base().to_owned();
            let relay = parts.relay.target_port;
            let (driver, context) = agent_of(&world, parts).await;
            allow(&driver, &context, &[PROJECT]);
            take(&driver, &context, &item(1, false, None)).await;
            until("both healthy", || healthy(&driver, FIRST) && deployed(&driver, CLAIMANT)).await;
            let drawn = || {
                let uid = world.fake.object(&Resource::services(), Some(OWN), super::driver_tests::RELAY).unwrap()["metadata"]["uid"].clone();
                vec![
                    (world.machine.clone(), "<machine>"),
                    (store.clone(), "<store>"),
                    (format!("\"port\":{relay}"), "\"port\":\"<relay>\""),
                    (format!(":{relay}"), ":<relay>"),
                    (uid.as_str().unwrap().to_owned(), "<relay's uid>"),
                ]
            };
            // A round of a copy while its instance mounts the volume.
            let round = VolumeCopy { id: "vcp_aaaaaaaaaa".into(), role: CopyRole::Send, round: 1, r#final: false };
            take(&driver, &context, &item(2, false, Some(round))).await;
            // Its token's Secret is made after it.
            until("the copy's Job and its Secret", || {
                let jobs = world.fake.names(&Resource::jobs(), Some(APPLICATIONS));
                jobs.iter().any(|job| world.fake.object(&Resource::secrets(), Some(APPLICATIONS), job).is_some())
            })
            .await;
            objects(&world, &drawn(), &mut told);
            take(&driver, &context, &item(3, true, None)).await;
            offers.idle.set(1000);
            until("it sleeps", || sleeps(&driver)).await;
            let mut asleep = Map::new();
            let slice = world.fake.object(&Resource::endpoint_slices(), Some(APPLICATIONS), "app-activator").unwrap();
            let held = slice["ports"][0]["port"].to_string();
            let mut drawn = drawn();
            drawn.push((format!("\"port\":{held}"), "\"port\":\"<held>\""));
            objects(&world, &drawn, &mut asleep);
            let of_sleep = |key: &String| key.contains("/EndpointSlice/") || key.contains("/StatefulSet/") || key.starts_with(OWN);
            told.extend(asleep.into_iter().filter(|(key, _)| of_sleep(key)).map(|(key, object)| (format!("asleep {key}"), object)));
            assert_eq!(driver.offering(ENVIRONMENT).unwrap().addresses.unwrap()["http"].host, format!("app.{APPLICATIONS}.svc"));
        })
        .await;
    Value::Object(told)
}

#[tokio::test]
async fn an_app_in_a_namespace_of_its_own_is_written_as_the_release_before_wrote_it() {
    let gateway = Layer::Gateway { version: "v1".into(), name: "public".into(), namespace: "gateway-system".into() };
    let told = [("ingress", told_of(None, Loopback(61)).await), ("gateway", told_of(Some(gateway), Loopback(62)).await)];
    let before: Value = serde_json::from_str(BEFORE).unwrap();
    for (layer, told) in told {
        let (told, before) = (told.as_object().unwrap(), before[layer].as_object().unwrap());
        assert_eq!(told.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>(), "{layer}");
        for (key, object) in told {
            assert_eq!(*object, before[key], "{layer}: {key}");
        }
    }
}
