//! The routes an earlier agent made of the hosts its control plane is answered at, which the control plane's chart
//! makes now: `control-plane-…` of the agent's own namespace, labelled with this machine and the scope
//! `control-plane`. The agent makes none any more and removes each of those, but only once other route objects of the
//! namespace, whoever made them, lead every host of it to the Service it leads to, where it does (an Ingress at an
//! address of its own, an HTTPRoute on a Gateway of its own), and are programmed, so that no host is left unanswered
//! while its DNS still leads to the earlier one. One that is not superseded is kept and told of once per start, with
//! the command that removes it. Level-triggered and stateless: each look decides from what the cluster shows, so a
//! kill anywhere is the next look. It lists and deletes, and never reads, writes or watches one, which is all its
//! account may do there. No Node twin.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde_json::Value;
use tokio::time::Instant;

use super::api::{ApiError, Cluster, Resource};
use super::driver::Kubernetes;
use super::routing::{gateway_version, verdict, Layer, Verdict};
use super::{MACHINE_LABEL, SCOPE_LABEL};
use crate::bounds::{RECONCILE, ROUTE_PROGRAMMED_WITHIN};

/// The applier's scope an earlier agent kept them under, and what it named each after.
const SCOPE: &str = "control-plane";
const NAMED: &str = "control-plane-";

/// An earlier agent's route that stays: what it is, the hosts nothing else leads where it does, and where it is
/// reached: its addresses, or its Gateways.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeptRoute {
    pub resource: Resource,
    pub name: String,
    pub hosts: Vec<String>,
    pub through: Vec<String>,
}

impl KeptRoute {
    /// What its operator is told.
    fn said(&self, namespace: &str) -> String {
        let Self { resource, name, hosts, through } = self;
        let hosts = if hosts.is_empty() { "what it leads".to_owned() } else { hosts.join(", ") };
        if through.is_empty() {
            return format!(
                "{kind} {name} of {namespace}, which an earlier agent made, is kept: it is reached through no address or \
                 Gateway, so no other route of {namespace} supersedes it. Where {hosts} is to be answered elsewhere, lead \
                 its DNS there first, then remove it: kubectl delete {plural} {name} --namespace {namespace}",
                kind = resource.kind,
                plural = resource.plural,
            );
        }
        let through = format!(", through {}", through.join(" or "));
        format!(
            "{kind} {name} of {namespace}, which an earlier agent made, is kept: no other route of {namespace} that is \
             programmed leads {hosts} where it does{through}. It is removed once one does. Where {hosts} is to be \
             answered elsewhere, lead its DNS there first, then remove it: kubectl delete {plural} {name} --namespace \
             {namespace}",
            kind = resource.kind,
            plural = resource.plural,
        )
    }
}

/// What one look found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// How many of an earlier agent's routes there were; those this look removed are among them.
    pub found: usize,
    pub kept: Vec<KeptRoute>,
    /// Those superseded that could not be removed, each with why.
    pub failed: Vec<String>,
}

/// The hosts a route object names.
fn hosts(object: &Value) -> BTreeSet<String> {
    let rules = object["spec"]["rules"].as_array().into_iter().flatten();
    let named = object["spec"]["hostnames"].as_array().into_iter().flatten();
    rules.filter_map(|rule| rule["host"].as_str()).chain(named.filter_map(Value::as_str)).map(str::to_owned).collect()
}

/// The hosts whose every request, but what a longer path takes, a route object of `namespace` leads to one of its
/// Services, each with that Service.
fn leads(resource: &Resource, object: &Value, namespace: &str) -> BTreeMap<String, String> {
    let rules = object["spec"]["rules"].as_array().into_iter().flatten();
    if *resource == Resource::ingresses() {
        let whole = |rule: &Value| {
            let paths = rule["http"]["paths"].as_array().into_iter().flatten();
            let root = paths.into_iter().find(|path| path["path"].as_str() == Some("/") && path["pathType"] != "Exact")?;
            Some((rule["host"].as_str()?.to_owned(), root["backend"]["service"]["name"].as_str()?.to_owned()))
        };
        return rules.filter_map(whole).collect();
    }
    // No match is a match of every path; one that looks at more than the path is not of every request.
    let is_whole = |rule: &&Value| match rule["matches"].as_array().filter(|matches| !matches.is_empty()) {
        None => true,
        Some(matches) => matches.iter().filter_map(Value::as_object).any(|of| {
            let path = of.get("path");
            of.keys().all(|member| member == "path")
                && path.is_none_or(|path| path["value"] == "/" && path["type"].as_str().is_none_or(|kind| kind == "PathPrefix"))
        }),
    };
    let service = |rule: &Value| {
        let of_here = |backend: &&Value| {
            backend["kind"].as_str().is_none_or(|kind| kind == "Service")
                && backend["group"].as_str().is_none_or(str::is_empty)
                && backend["namespace"].as_str().is_none_or(|of| of == namespace)
        };
        let backends = rule["backendRefs"].as_array()?;
        let names: Option<BTreeSet<&str>> = backends.iter().map(|of| Some(of).filter(of_here)?["name"].as_str()).collect();
        let names = names.filter(|names| names.len() == 1)?;
        names.first().map(|name| (*name).to_owned())
    };
    let whole = rules.into_iter().find(is_whole).and_then(service);
    whole.map(|service| hosts(object).into_iter().map(|host| (host, service.clone())).collect()).unwrap_or_default()
}

/// Where a route object is reached: the addresses its status gives an Ingress, the Gateways an HTTPRoute attaches to.
fn through(resource: &Resource, object: &Value, namespace: &str) -> BTreeSet<String> {
    if *resource == Resource::ingresses() {
        let given = object["status"]["loadBalancer"]["ingress"].as_array().into_iter().flatten();
        let addresses = given.flat_map(|of| ["ip", "hostname"].into_iter().filter_map(|member| of[member].as_str()));
        return addresses.map(|address| format!("address {address}")).collect();
    }
    let parents = object["spec"]["parentRefs"].as_array().into_iter().flatten();
    let gateway = |parent: &Value| {
        let of = parent["namespace"].as_str().unwrap_or(namespace);
        Some(format!("Gateway {of}/{}", parent["name"].as_str()?))
    };
    parents.filter_map(gateway).collect()
}

/// Whether the layer a route object is of took it as it is now: an Ingress's controller, or every Gateway it names.
fn programmed(resource: &Resource, object: &Value, namespace: &str) -> bool {
    if !object["metadata"]["deletionTimestamp"].is_null() {
        return false;
    }
    if *resource == Resource::ingresses() {
        return verdict(&Layer::Ingress { class: None }, object) == Verdict::Programmed;
    }
    // What a Gateway said of an earlier generation says nothing of this one.
    let generation = object["metadata"]["generation"].as_u64();
    let said = object["status"]["parents"].as_array().into_iter().flatten();
    let conditions = said.filter_map(|parent| parent["conditions"].as_array()).flatten();
    let stale = conditions.filter_map(|condition| condition["observedGeneration"].as_u64()).any(|of| Some(of) < generation);
    let parents = object["spec"]["parentRefs"].as_array().map(Vec::as_slice).unwrap_or_default();
    let takes = |parent: &Value| {
        let layer = Layer::Gateway {
            version: resource.api_version.clone(),
            name: parent["name"].as_str().unwrap_or_default().to_owned(),
            namespace: parent["namespace"].as_str().unwrap_or(namespace).to_owned(),
        };
        verdict(&layer, object) == Verdict::Programmed
    };
    !stale && !parents.is_empty() && parents.iter().all(takes)
}

/// One host a programmed route leads: to which Service, and where it is reached.
struct Led {
    host: String,
    service: String,
    through: BTreeSet<String>,
}

/// The hosts of `old` that `led` does not lead where it leads them; every one where it leads them to no Service known.
fn unled(old: &BTreeMap<String, String>, hosts: &BTreeSet<String>, through: &BTreeSet<String>, led: &[Led]) -> Vec<String> {
    let is_led = |host: &String| {
        let there = |of: &Led| !through.is_disjoint(&of.through);
        old.get(host).is_some_and(|service| led.iter().any(|of| of.host == *host && of.service == *service && there(of)))
    };
    hosts.iter().filter(|host| !is_led(host)).cloned().collect()
}

/// Looks at the routes of `namespace` once, and removes an earlier agent's that others supersede.
pub async fn look(cluster: &Cluster, namespace: &str, machine: &str) -> Result<Look, String> {
    let gateway = gateway_version(cluster).await;
    let gateway = gateway.map_err(|error| format!("whether the cluster serves the Gateway API cannot be asked: {}", error.why()))?;
    let mut old = Vec::new();
    let mut led = Vec::new();
    for resource in [Some(Resource::ingresses()), gateway.as_deref().map(Resource::http_routes)].into_iter().flatten() {
        let listed = cluster.list(&resource, Some(namespace), "").await;
        let listed = match listed {
            Ok(listed) => listed,
            // The group is served without this kind of it.
            Err(error) if error.is_not_found() => continue,
            Err(error) => return Err(format!("the {} of {namespace} cannot be listed: {}", resource.plural, error.why())),
        };
        for object in listed.items {
            let (labels, name) = (&object["metadata"]["labels"], object["metadata"]["name"].as_str().unwrap_or_default());
            if labels[SCOPE_LABEL] == SCOPE && name.starts_with(NAMED) {
                // Another machine's is its own agent's to remove, and supersedes none: two agents would remove both.
                if labels[MACHINE_LABEL] == machine {
                    old.push((resource.clone(), name.to_owned(), object));
                }
            } else if programmed(&resource, &object, namespace) {
                let through = through(&resource, &object, namespace);
                let of = leads(&resource, &object, namespace).into_iter();
                led.extend(of.map(|(host, service)| Led { host, service, through: through.clone() }));
            }
        }
    }
    let mut looked = Look { found: old.len(), ..Look::default() };
    for (resource, name, object) in old {
        let named = hosts(&object);
        let through = through(&resource, &object, namespace);
        let unled = unled(&leads(&resource, &object, namespace), &named, &through, &led);
        if named.is_empty() || !unled.is_empty() {
            looked.kept.push(KeptRoute { resource, name, hosts: unled, through: through.into_iter().collect() });
            continue;
        }
        // As it was judged: one changed since is looked at again.
        let version = object["metadata"]["resourceVersion"].as_str();
        match cluster.delete(&resource, Some(namespace), &name, version).await {
            Ok(()) => tracing::info!(kind = resource.kind, name, "an earlier agent's route of the control plane is removed: the chart's leads its hosts"),
            Err(ApiError::Answered { status: 409, .. }) => {}
            Err(error) => looked.failed.push(format!("{} {name} of {namespace} cannot be removed: {}", resource.kind, error.why())),
        }
    }
    Ok(looked)
}

/// What is told of the looks of one start: each thing once.
#[derive(Default)]
struct Told(BTreeSet<String>);

impl Told {
    /// What is told for the first time of a look: each route kept, where whatever supersedes one had its time to be
    /// programmed, and each failure.
    fn news(&mut self, looked: &Result<Look, String>, namespace: &str, waited: bool) -> Vec<String> {
        let (kept, failed) = match looked {
            Ok(look) => (look.kept.as_slice(), look.failed.as_slice()),
            Err(why) => ([].as_slice(), std::slice::from_ref(why)),
        };
        let kept = kept.iter().filter(|_| waited).map(|route| (format!("{} {}", route.resource.kind, route.name), route.said(namespace)));
        let all = kept.chain(failed.iter().map(|why| (why.clone(), why.clone())));
        all.filter_map(|(of, said)| self.0.insert(of).then_some(said)).collect()
    }
}

impl Kubernetes {
    /// Looks every `RECONCILE` until none of an earlier agent's routes is left. Only the agent of its control plane's
    /// own target ever made any.
    pub(super) async fn remove_superseded_routes(self: Rc<Self>) {
        if self.config.control_plane.is_none() {
            return;
        }
        let (started, mut told) = (Instant::now(), Told::default());
        loop {
            let looked = look(&self.cluster, &self.own_namespace, &self.machine).await;
            for said in told.news(&looked, &self.own_namespace, started.elapsed() > ROUTE_PROGRAMMED_WITHIN) {
                tracing::warn!("{said}");
            }
            if looked.is_ok_and(|look| look.found == 0) {
                return;
            }
            tokio::time::sleep(RECONCILE).await;
        }
    }

    /// A teardown's one look: what is superseded goes, and what alone leads to the control plane, which goes on
    /// without this agent, stays and is told of.
    pub(super) async fn leave_superseded_routes(&self) {
        if self.config.control_plane.is_none() {
            return;
        }
        let looked = look(&self.cluster, &self.own_namespace, &self.machine).await;
        for said in Told::default().news(&looked, &self.own_namespace, true) {
            tracing::warn!("{said}");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::fake_cluster::FakeCluster;
    use super::*;

    const NAMESPACE: &str = "telo";
    const SERVICE: &str = "telo-control-plane";
    const HOST: &str = "telo.example.com";
    const STUDIO: &str = "studio.example.com";

    fn gateways() -> Resource {
        Resource::http_routes("v1")
    }

    fn metadata(name: &str, earlier: bool) -> Value {
        let labels = if earlier { json!({ MACHINE_LABEL: "m1", SCOPE_LABEL: SCOPE }) } else { json!({}) };
        json!({ "name": name, "labels": labels })
    }

    fn ingress(name: &str, earlier: bool, service: &str, hosts: &[&str]) -> Value {
        let rule = |host: &&str| {
            let backend = json!({ "service": { "name": service, "port": { "number": 80 } } });
            json!({ "host": host, "http": { "paths": [{ "path": "/", "pathType": "Prefix", "backend": backend }] } })
        };
        json!({
            "metadata": metadata(name, earlier), "spec": { "rules": hosts.iter().map(rule).collect::<Vec<_>>() },
            "status": { "loadBalancer": { "ingress": [{ "hostname": "lb.example.com" }] } },
        })
    }

    /// An HTTPRoute as the API server keeps it, accepted by its Gateway.
    fn http_route(name: &str, earlier: bool, service: &str, host: &str) -> Value {
        let parent = json!({ "group": "gateway.networking.k8s.io", "kind": "Gateway", "name": "public", "namespace": "gateways" });
        json!({
            "metadata": metadata(name, earlier),
            "spec": {
                "parentRefs": [parent], "hostnames": [host],
                "rules": [{
                    "matches": [{ "path": { "type": "PathPrefix", "value": "/" } }],
                    "backendRefs": [{ "group": "", "kind": "Service", "name": service, "port": 80, "weight": 1 }],
                }],
            },
            "status": { "parents": [{ "parentRef": parent, "conditions": [
                { "type": "Accepted", "status": "True", "observedGeneration": 1 },
                { "type": "ResolvedRefs", "status": "True", "observedGeneration": 1 },
            ] }] },
        })
    }

    async fn cluster(routes: &[(Resource, Value)]) -> FakeCluster {
        let fake = FakeCluster::start().await;
        fake.serve_group("gateway.networking.k8s.io", &["v1"]);
        for (resource, route) in routes {
            fake.put(resource, Some(NAMESPACE), route.clone());
        }
        fake
    }

    /// Whether `old`, an earlier agent's route, goes beside `other`.
    async fn goes_beside(old: (Resource, Value), other: (Resource, Value)) -> bool {
        let (resource, name) = (old.0.clone(), old.1["metadata"]["name"].as_str().unwrap().to_owned());
        let fake = cluster(&[old, other]).await;
        look(&fake.cluster(), NAMESPACE, "m1").await.unwrap();
        fake.object(&resource, Some(NAMESPACE), &name).is_none()
    }

    fn changed(mut object: Value, change: impl FnOnce(&mut Value)) -> Value {
        change(&mut object);
        object
    }

    #[tokio::test]
    async fn a_route_goes_only_beside_one_that_leads_its_host_to_its_service_and_is_programmed() {
        let (ingresses, chart) = (Resource::ingresses, || ingress("telo-control-plane", false, SERVICE, &[HOST]));
        let old = || (ingresses(), ingress("control-plane-routes-http", true, SERVICE, &[HOST]));
        assert!(goes_beside(old(), (ingresses(), chart())).await);
        for (what, other) in [
            ("no address yet", changed(chart(), |route| route["status"] = json!({}))),
            ("at another address", changed(chart(), |route| route["status"]["loadBalancer"]["ingress"] = json!([{ "ip": "192.0.2.9" }]))),
            ("another host", ingress("telo-control-plane", false, SERVICE, &["other.example.com"])),
            ("another Service", ingress("telo-control-plane", false, "other", &[HOST])),
            ("one path alone", changed(chart(), |route| route["spec"]["rules"][0]["http"]["paths"][0]["path"] = json!("/api"))),
            ("its exact root alone", changed(chart(), |route| route["spec"]["rules"][0]["http"]["paths"][0]["pathType"] = json!("Exact"))),
            ("being deleted", changed(chart(), |route| route["metadata"]["deletionTimestamp"] = json!("2027-01-01T00:00:00Z"))),
            ("an earlier agent's too", ingress("control-plane-routes-http-1", true, SERVICE, &[HOST])),
        ] {
            assert!(!goes_beside(old(), (ingresses(), other)).await, "{what}");
        }

        let chart = || http_route("telo-control-plane", false, SERVICE, HOST);
        let old_route = || (gateways(), http_route("control-plane-route-1", true, SERVICE, HOST));
        assert!(goes_beside(old_route(), (gateways(), chart())).await);
        // Neither layer supersedes the other: they are not reached at one place.
        assert!(!goes_beside(old(), (gateways(), chart())).await);
        assert!(!goes_beside(old_route(), (ingresses(), ingress("telo-control-plane", false, SERVICE, &[HOST]))).await);
        // One without an address may still be served: not every controller writes one.
        let unaddressed = changed(old().1, |route| route["status"] = json!({}));
        assert!(!goes_beside((ingresses(), unaddressed), (gateways(), chart())).await);
        for (what, other) in [
            ("not said anything of yet", changed(chart(), |route| route["status"] = json!({}))),
            ("not accepted", changed(chart(), |route| route["status"]["parents"][0]["conditions"][0]["status"] = json!("False"))),
            ("accepted before it was changed", changed(chart(), |route| route["status"]["parents"][0]["conditions"][0]["observedGeneration"] = json!(0))),
            ("accepted by one of its two Gateways", changed(chart(), |route| {
                let another = json!({ "name": "internal", "namespace": "gateways" });
                route["spec"]["parentRefs"].as_array_mut().unwrap().push(another);
            })),
            ("on another Gateway", changed(chart(), |route| {
                route["spec"]["parentRefs"][0]["name"] = json!("internal");
                route["status"]["parents"][0]["parentRef"]["name"] = json!("internal");
            })),
            ("another host", http_route("telo-control-plane", false, SERVICE, "other.example.com")),
            ("a Service of another namespace", changed(chart(), |route| route["spec"]["rules"][0]["backendRefs"][0]["namespace"] = json!("other"))),
            ("split with another Service", changed(chart(), |route| {
                route["spec"]["rules"][0]["backendRefs"].as_array_mut().unwrap().push(json!({ "name": "other", "port": 80 }));
            })),
            ("requests with a header alone", changed(chart(), |route| {
                route["spec"]["rules"][0]["matches"][0]["headers"] = json!([{ "name": "x-canary", "value": "1" }]);
            })),
        ] {
            assert!(!goes_beside(old_route(), (gateways(), other)).await, "{what}");
        }
    }

    #[tokio::test]
    async fn an_ingress_of_two_hosts_waits_for_both_and_goes_by_a_list_and_a_delete_alone() {
        let old = ingress("control-plane-routes-http-1", true, SERVICE, &[HOST]);
        let both = ingress("control-plane-routes-http", true, SERVICE, &[HOST, STUDIO]);
        let chart = ingress("telo-control-plane", false, SERVICE, &[HOST]);
        // Another machine's, which leads both hosts, stays and counts for nothing.
        let foreign = changed(both.clone(), |route| {
            route["metadata"] = json!({ "name": "control-plane-foreign", "labels": { MACHINE_LABEL: "m2", SCOPE_LABEL: SCOPE } });
        });
        let ingresses = Resource::ingresses();
        let fake = cluster(&[(ingresses.clone(), old), (ingresses.clone(), both), (ingresses.clone(), chart), (ingresses.clone(), foreign)]).await;
        let cluster = fake.cluster();
        let looked = look(&cluster, NAMESPACE, "m1").await.unwrap();
        let kept = KeptRoute { resource: ingresses.clone(), name: "control-plane-routes-http".into(), hosts: vec![STUDIO.into()], through: vec!["address lb.example.com".into()] };
        assert_eq!(looked, Look { found: 2, kept: vec![kept], failed: Vec::new() });
        assert!(fake.object(&ingresses, Some(NAMESPACE), "control-plane-routes-http-1").is_none());
        // The next look goes on from what the cluster shows, whoever looked before.
        fake.put(&ingresses, Some(NAMESPACE), ingress("telo-control-plane-studio", false, SERVICE, &[STUDIO]));
        assert_eq!(look(&cluster, NAMESPACE, "m1").await.unwrap(), Look { found: 1, ..Look::default() });
        assert_eq!(look(&cluster, NAMESPACE, "m1").await.unwrap(), Look::default());
        assert_eq!(fake.names(&ingresses, Some(NAMESPACE)), ["control-plane-foreign", "telo-control-plane", "telo-control-plane-studio"]);
        let names = |request: &String| request.starts_with("DELETE ") || request.ends_with("/ingresses") || request.ends_with("/httproutes");
        let asked = fake.requests().into_iter().filter(|request| !request.ends_with("/apis/gateway.networking.k8s.io"));
        assert_eq!(asked.filter(|request| !names(request)).collect::<Vec<_>>(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn one_that_changed_since_it_was_judged_is_left_to_the_next_look() {
        let old = ingress("control-plane-routes-http", true, SERVICE, &[HOST]);
        let fake = cluster(&[(Resource::ingresses(), old), (Resource::ingresses(), ingress("telo-control-plane", false, SERVICE, &[HOST]))]).await;
        let cluster = fake.cluster();
        let held = fake.hold_reads("httproutes");
        let (looked, ()) = tokio::join!(look(&cluster, NAMESPACE, "m1"), async {
            held.answered().await;
            fake.edit(&Resource::ingresses(), Some(NAMESPACE), "control-plane-routes-http", |route| {
                route["spec"]["rules"][0]["host"] = json!(STUDIO);
            });
            held.release();
        });
        assert_eq!(looked.unwrap(), Look { found: 1, ..Look::default() });
        assert!(fake.object(&Resource::ingresses(), Some(NAMESPACE), "control-plane-routes-http").is_some());
    }

    #[test]
    fn a_route_kept_is_told_of_once_once_what_supersedes_it_had_its_time_naming_it_and_the_command() {
        let of = |hosts: &[&str]| KeptRoute {
            resource: Resource::ingresses(),
            name: "control-plane-routes-http".into(),
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
            through: vec!["address lb.example.com".into()],
        };
        let looked = |hosts: &[&str]| Ok(Look { found: 1, kept: vec![of(hosts)], failed: Vec::new() });
        let mut told = Told::default();
        assert_eq!(told.news(&looked(&[HOST, STUDIO]), NAMESPACE, false), Vec::<String>::new());
        assert_eq!(
            told.news(&looked(&[HOST, STUDIO]), NAMESPACE, true),
            ["Ingress control-plane-routes-http of telo, which an earlier agent made, is kept: no other route of telo that \
              is programmed leads telo.example.com, studio.example.com where it does, through address lb.example.com. It \
              is removed once one does. Where telo.example.com, studio.example.com is to be answered elsewhere, lead its \
              DNS there first, then remove it: kubectl delete ingresses control-plane-routes-http --namespace telo"]
        );
        assert_eq!(told.news(&looked(&[STUDIO]), NAMESPACE, true), Vec::<String>::new());
        let failed = || Err("the ingresses of telo cannot be listed: refused".to_owned());
        assert_eq!((told.news(&failed(), NAMESPACE, false).len(), told.news(&failed(), NAMESPACE, true).len()), (1, 0));
    }
}
