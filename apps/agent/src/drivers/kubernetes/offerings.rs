//! **Need offerings in a cluster**: an offering's environment is reached at its Service `app`, an entry for each port
//! open to the network but the provisioner's, by the claimants' namespaces alone (the policy `offering`), and the
//! agent calls the provisioner on a pod itself. A claimant's `egress` names the namespaces it claims from, and no
//! instance of a version is made before the offerings it claims from admit it. Where the offering sleeps, its
//! claimants alone reach the activator at that offering's ports: a policy per offering in the agent's own namespace,
//! `<release>-offering-<16 hex>`, there for as long as somebody claims from what scales to zero, asleep or not. No Node twin.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use telo_agent_protocol::{PresentEnvironment, RouteUse};
use telorun_deploy_protocol::OutcomeCode;
use telorun_provisioner_protocol::Address;

use super::api::Resource;
use super::closure_objects::agent_peer;
use super::driver::Kubernetes;
use super::environments::{failed, ClusterEnvironment, ClusterRun, Failure, PUT_IN_PLACE};
use super::objects::{policy, ServicePort, APP, WORKLOAD, WORKLOAD_LABEL};
use super::pods::ready;
use super::scale_to_zero::{address_of, lives, runs};
use super::{AGENT_ROLE, INSTALL_LABEL, ROLE_LABEL};
use crate::bounds::FETCH_WITHIN;
use crate::driver::{OfferingView, Offerings};
use crate::instants::left;
use crate::machine::claim_relay::offering_name;
use crate::machine::run::{port_of, Version, PROVISIONER_PORT_UNROUTED, PROVISIONER_PROTOCOL};
use crate::scale_to_zero::callers::Calling;

/// The port of the Service a claimed port is reached at, kept for the life of its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimedPort {
    pub port: u16,
    pub udp: bool,
}

/// A port of a version that claimants reach.
struct Claimable<'a> {
    name: &'a String,
    udp: bool,
    /// Where an instance listens.
    target: u16,
}

/// Who the activator listens for at a port: whoever its route leads there, claimants, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivatedPort {
    pub routed: bool,
    pub claimed: bool,
}

/// What admits `claimants`, namespaces of this install, to the agent's pod at the activator's `ports` of one offering.
/// It is the relay Service's, of the uid `owner`, and goes with it.
fn activator_policy(own_namespace: &str, install: &str, service: &str, owner: &str, name: &str, claimants: &[String], ports: &BTreeSet<u16>) -> Value {
    let from = claimants.iter().map(|claimant| {
        json!({ "namespaceSelector": { "matchLabels": { "kubernetes.io/metadata.name": claimant, INSTALL_LABEL: install } } })
    });
    let ports = ports.iter().map(|port| json!({ "protocol": "TCP", "port": port }));
    let mut admits = policy(
        own_namespace,
        &format!("{install}-{name}"),
        json!({
            "podSelector": { "matchLabels": { ROLE_LABEL: AGENT_ROLE, INSTALL_LABEL: install } },
            "policyTypes": ["Ingress"],
            "ingress": [{ "from": from.collect::<Vec<_>>(), "ports": ports.collect::<Vec<_>>() }],
        }),
    );
    admits["metadata"]["ownerReferences"] = json!([{ "apiVersion": "v1", "kind": "Service", "name": service, "uid": owner }]);
    admits
}

/// The namespaces, as the peers of a policy.
pub fn namespace_peers(namespaces: &[String]) -> Vec<Value> {
    let peer = |name: &String| json!({ "namespaceSelector": { "matchLabels": { "kubernetes.io/metadata.name": name } } });
    namespaces.iter().map(peer).collect()
}

impl ClusterRun {
    fn claimable<'a>(&'a self, version: &'a Version) -> Vec<Claimable<'a>> {
        let ports = self.network_ports.get(&version.deployment.id);
        let named = ports.into_iter().flat_map(|ports| {
            let tcp = ports.tcp.iter().map(|name| (name, false));
            tcp.chain(ports.udp.iter().map(|name| (name, true)))
        });
        named.filter_map(|(name, udp)| Some(Claimable { name, udp, target: port_of(&version.deployment, name)? })).collect()
    }

    /// The ports of what serves or is made to that a connection starts it by, by name, with who the activator listens
    /// for at each: none for a provisioner's, which the agent alone calls, on a pod.
    pub(super) fn activated(&self, environment: &PresentEnvironment, leads_claimants: bool) -> BTreeMap<String, ActivatedPort> {
        let mut activated = BTreeMap::new();
        for version in [&self.serving, &self.rolling].into_iter().flatten() {
            let Some(counted) = self.counters.get(&version.deployment.id) else { continue };
            let provisioners = self.provisioners(&version.deployment.id);
            let claimable = self.claimable(version);
            for name in counted.ports.keys().filter(|name| !provisioners.contains(*name)) {
                let routed = environment.routes.iter().any(|route| route.port == *name);
                let offered = leads_claimants && environment.need_offering_id.is_some();
                let claimed = offered && claimable.iter().any(|port| port.name == name && !port.udp);
                if routed || claimed {
                    activated.insert(name.clone(), ActivatedPort { routed, claimed });
                }
            }
        }
        activated
    }

    /// The ports of the Service that a port of `version` listened for by the activator is reached at.
    pub(super) fn served_at(&self, environment: &PresentEnvironment, version: &Version, name: &str) -> BTreeSet<u16> {
        let routed = environment.routes.iter().any(|route| route.port == name);
        let routed = routed.then(|| port_of(&version.deployment, name)).flatten();
        let claimable = || self.claimable(version).iter().any(|port| port.name == name && !port.udp);
        let claimed = self.claimed_ports.get(name).filter(|_| environment.need_offering_id.is_some() && claimable());
        routed.into_iter().chain(claimed.map(|claimed| claimed.port)).collect()
    }

    /// Whether claimants reach a port of what serves or is made to; so where what it declares is not known.
    pub(super) fn reached_by_claimants(&self, environment: &PresentEnvironment) -> bool {
        let reached = |version: &Version| {
            let ports = self.network_ports.get(&version.deployment.id);
            ports.is_none_or(|ports| !ports.tcp.is_empty() || !ports.udp.is_empty())
        };
        environment.need_offering_id.is_some() && [&self.serving, &self.rolling].into_iter().flatten().any(reached)
    }

    /// Gives each port claimants reach its port of the Service: the number it was first declared with, for as long as
    /// no other port has to be there. Whether any is another.
    pub(super) fn keep_claimed_ports(&mut self, environment: &PresentEnvironment) -> bool {
        if environment.need_offering_id.is_none() {
            return false;
        }
        let versions = || [&self.serving, &self.rolling].into_iter().flatten();
        // A routed port is at its own number, which its route names.
        let routed: BTreeSet<(&str, u16)> = versions()
            .flat_map(|version| {
                let port = |name| Some((name, port_of(&version.deployment, name)?));
                environment.routes.iter().filter_map(move |route| port(route.port.as_str()))
            })
            .collect();
        let mut claimed = self.claimed_ports.clone();
        for version in versions() {
            for Claimable { name, udp, target } in self.claimable(version) {
                let taken = |port: u16| {
                    let others = claimed.iter().any(|(other, at)| other != name && *at == ClaimedPort { port, udp });
                    others || (!udp && routed.iter().any(|(other, at)| *other != name.as_str() && *at == port))
                };
                let kept = claimed.get(name).filter(|at| at.udp == udp && !taken(at.port)).map(|at| at.port);
                let free = || (target..=u16::MAX).chain(1..target).find(|port| !taken(*port));
                if let Some(port) = kept.or_else(free) {
                    claimed.insert(name.clone(), ClaimedPort { port, udp });
                }
            }
        }
        let another = claimed != self.claimed_ports;
        self.claimed_ports = claimed;
        another
    }

    /// The Service's entries for claimants while `versions` run, each leading where the first of them listens.
    pub(super) fn claimed_entries(&self, environment: &PresentEnvironment, versions: &[&Version]) -> Vec<ServicePort> {
        let mut entries: BTreeMap<&String, ServicePort> = BTreeMap::new();
        for version in versions.iter().filter(|_| environment.need_offering_id.is_some()) {
            for Claimable { name, target, .. } in self.claimable(version) {
                if let Some(ClaimedPort { port, udp }) = self.claimed_ports.get(name).copied() {
                    entries.entry(name).or_insert(ServicePort { port, udp, target });
                }
            }
        }
        entries.into_values().collect()
    }

    /// The ports a provisioner is called on in a version, by their names.
    pub(super) fn provisioners(&self, deployment_id: &str) -> BTreeSet<String> {
        self.network_ports.get(deployment_id).map(|ports| ports.provisioners.clone()).unwrap_or_default()
    }

    /// Who reaches an offering's instances while `versions` run: the agent its provisioner's port, and the claimants'
    /// namespaces the others.
    pub(super) fn offering_policy(
        &self,
        namespace: &str,
        versions: &[&Version],
        agent: &super::closure_objects::AgentPlace,
        claimants: &[String],
    ) -> Value {
        let (mut called, mut claimed) = (BTreeSet::new(), BTreeSet::new());
        for version in versions {
            let provisioners = self.provisioners(&version.deployment.id);
            called.extend(provisioners.iter().filter_map(|name| port_of(&version.deployment, name)));
            claimed.extend(self.claimable(version).iter().map(|port| (port.target, port.udp)));
        }
        let mut ingress = Vec::new();
        if !called.is_empty() {
            let ports: Vec<Value> = called.iter().map(|port| json!({ "protocol": "TCP", "port": port })).collect();
            ingress.push(json!({ "from": [agent_peer(agent)], "ports": ports }));
        }
        if !claimed.is_empty() && !claimants.is_empty() {
            let protocol = |udp: bool| if udp { "UDP" } else { "TCP" };
            let ports: Vec<Value> = claimed.iter().map(|(port, udp)| json!({ "protocol": protocol(*udp), "port": port })).collect();
            ingress.push(json!({ "from": namespace_peers(claimants), "ports": ports }));
        }
        policy(
            namespace,
            "offering",
            json!({
                "podSelector": { "matchLabels": { WORKLOAD_LABEL: WORKLOAD } },
                "policyTypes": ["Ingress"],
                "ingress": ingress,
            }),
        )
    }
}

impl ClusterEnvironment {
    /// Whether it scales to zero. One with a port claimants reach does only where they are led to the activator: it is
    /// their connections that would start it.
    pub(super) fn scales(&self, environment: &PresentEnvironment, run: &ClusterRun) -> bool {
        self.driver.scales(environment) && (self.driver.leads_claimants() || !run.reached_by_claimants(environment))
    }

    /// Gives each port claimants reach its port of the Service, and the activator's where it scales to zero, in the
    /// record before anything has either.
    pub(super) async fn keep_offered_ports(&self, environment: &PresentEnvironment, run: &mut ClusterRun) -> Result<(), String> {
        let mut another = run.keep_claimed_ports(environment);
        if self.driver.leads_claimants() && self.driver.scales(environment) {
            let mut claimed = run.activated(environment, true);
            claimed.retain(|_, port| port.claimed);
            match self.driver.give_activator_ports(&self.id, run, &claimed, |_| true) {
                Ok(given) => another |= given,
                // It runs on, and its policy says the same of what claims from it.
                Err(why) => tracing::warn!(environment = self.id, why, "its claimants cannot be led to the activator"),
            }
        }
        match another {
            true => self.keep(run).await,
            false => Ok(()),
        }
    }

    /// Has its claimants, and nobody else, admitted to the agent's pod at the ports the activator holds their
    /// connections at, for as long as somebody claims from it and it scales to zero, or is still led there.
    pub(super) async fn admit_to_activator(&self, environment: &PresentEnvironment, run: &ClusterRun) -> Result<(), String> {
        let driver = &self.driver;
        let claimants: Vec<String> = match driver.scales(environment) || !driver.activator.listens(&self.id).is_empty() {
            true => driver.claimants_of(&self.id)?.into_values().collect(),
            false => Vec::new(),
        };
        let mut ports = BTreeSet::new();
        let activated = run.activated(environment, driver.leads_claimants());
        for name in activated.iter().filter(|(_, port)| port.claimed && !claimants.is_empty()).map(|(name, _)| name) {
            let port = run.activator_ports.get(name).ok_or_else(|| format!("the activator has no port for its port {name}"))?;
            ports.insert(*port);
        }
        self.admit_at(run, environment.need_offering_id.is_some(), &claimants, &ports).await
    }

    /// Admits nobody to the activator for it any more.
    pub(super) async fn admit_nobody(&self, run: &ClusterRun) -> Result<(), String> {
        self.admit_at(run, false, &[], &BTreeSet::new()).await
    }

    async fn admit_at(&self, run: &ClusterRun, offers: bool, claimants: &[String], ports: &BTreeSet<u16>) -> Result<(), String> {
        let driver = &self.driver;
        // One that never held an offering has none to take away.
        if !driver.leads_claimants() || !(offers || !run.claimed_ports.is_empty()) {
            return Ok(());
        }
        let (own, name, policies) = (driver.own_namespace.as_str(), offering_name(&self.id), Resource::network_policies());
        if !driver.applier.knows_given(own, &policies) {
            return Err(format!("the network policies of {own} are not known yet"));
        }
        let admitted = match claimants.is_empty() || ports.is_empty() {
            true => driver.applier.forget(&name).await,
            false => {
                let service = driver.settings.relay_service.as_deref().unwrap_or_default();
                let owner = driver.relay_uid().await?;
                let object = activator_policy(own, &driver.settings.install, service, &owner, &name, claimants, ports);
                driver.applier.want(&name, std::slice::from_ref(&policies), vec![(policies.clone(), object)]).await
            }
        };
        admitted.map(drop).map_err(|error| format!("its claimants are not admitted to the activator: {}", error.why()))
    }

    /// Notes the ports a version's contract lets a network reach.
    pub(super) async fn note_network_ports(&self, run: &mut ClusterRun, version: &Version) -> Result<(), String> {
        let declared = self.driver.declared(&version.deployment.closure).await?;
        run.network_ports.insert(version.deployment.id.clone(), declared.network_ports.clone());
        Ok(())
    }

    /// Refuses a version whose provisioner's port has a public address: reach is that port's only protection.
    pub(super) fn unrouted_provisioner(environment: &PresentEnvironment, run: &ClusterRun, version: &Version) -> Result<(), Failure> {
        let provisioners = run.provisioners(&version.deployment.id);
        let mut public = environment.routes.iter().filter(|route| route.r#use == RouteUse::Address);
        match public.any(|route| provisioners.contains(&route.port)) {
            true => {
                let message = "The addresses of this environment could not be routed.";
                Err(failed(OutcomeCode::RoutingUnavailable, message, PROVISIONER_PORT_UNROUTED))
            }
            false => Ok(()),
        }
    }

    /// Notes who its policies admit, as they were just applied, and has each that is new look again. One that would not
    /// reach it while it sleeps, for `why`, is not admitted yet.
    pub(super) fn admitted(&self, mut claimants: BTreeSet<String>, to_activator: Result<(), String>) {
        if let Err(why) = to_activator {
            tracing::warn!(environment = self.id, why, "whoever claims from it anew waits");
            let already = self.admits.borrow().clone().unwrap_or_default();
            claimants.retain(|claimant| already.contains(claimant));
        }
        let before = self.admits.replace(Some(claimants.clone())).unwrap_or_default();
        self.driver.wake(claimants.difference(&before));
    }

    /// Whether a version that rolls out has to wait for an offering its claims are of to admit it, and for how long at
    /// most. One that serves nothing has nothing to admit it to.
    pub(super) fn waits_to_be_admitted(&self, rolling: &Version) -> Result<Option<Duration>, Failure> {
        let claimed = self.driver.holdings()?.claimed_by_version(&rolling.deployment);
        let Some(offering) = claimed.iter().find(|id| **id != self.id && !self.driver.admits(id, &self.id)) else { return Ok(None) };
        // Who is admitted is known from this start on only, so the wait counts from no earlier.
        match left(rolling.since.max(self.began), FETCH_WITHIN) {
            Some(left) => Ok(Some(left)),
            None => {
                let detail = format!("the environment {offering}, whose offering it claims from, does not admit it yet");
                Err(failed(OutcomeCode::ApplyFailed, PUT_IN_PLACE, detail))
            }
        }
    }

    /// Whether its policies admit a claimant, or have nothing to admit it to.
    pub(super) fn admits(&self, claimant: &str) -> bool {
        let serves = self.view().map(|view| view.serving.is_some());
        serves == Some(false) || self.admits.borrow().as_ref().is_some_and(|admits| admits.contains(claimant))
    }

    /// How its offering stands, where the version that serves has a provisioner or its item names an offering.
    pub(super) fn offering(&self, environment: &PresentEnvironment, run: &ClusterRun) -> Option<OfferingView> {
        let serving = run.serving.as_ref()?;
        let provisioners = run.provisioners(&serving.deployment.id);
        if provisioners.is_empty() && environment.need_offering_id.is_none() {
            return None;
        }
        let mut ports = provisioners.iter().map(|name| port_of(&serving.deployment, name));
        let pods = self.pods();
        let mut ready = pods.iter().filter(|pod| lives(pod) && runs(pod, &serving.deployment) && ready(pod).is_some());
        let provisioner = match (ports.next().flatten(), ports.next()) {
            _ if environment.suspended => Err("The offering's environment is suspended.".to_owned()),
            (Some(port), None) => ready.find_map(address_of).map(|address| SocketAddr::new(address, port)).ok_or_else(|| {
                match run.asleep.as_ref().map(|asleep| &asleep.failure) {
                    Some(Some(failure)) => {
                        format!("The offering's environment is asleep, and could not be started: {}", failure.message)
                    }
                    Some(None) => "The offering's environment is asleep, and is started for this.".to_owned(),
                    None => "No instance of the offering's environment is ready.".to_owned(),
                }
            }),
            _ => Err(format!("The version that serves declares no single {PROVISIONER_PROTOCOL} port.")),
        };
        let host = format!("{APP}.{}.svc", self.driver.settings.app_namespace(run.label.as_deref()?));
        let at = |port: Claimable| {
            let claimed = run.claimed_ports.get(port.name)?;
            Some((port.name.clone(), Address { host: host.clone(), port: claimed.port }))
        };
        let known = environment.need_offering_id.is_some() && run.network_ports.contains_key(&serving.deployment.id);
        let addresses = known.then(|| run.claimable(serving).into_iter().map(at).collect::<Option<_>>()).flatten();
        Some(OfferingView { deployment_id: serving.deployment.id.clone(), addresses, provisioner })
    }
}

impl Kubernetes {
    /// Whether the claimants of an offering that sleeps are led to the activator: its chart lets the agent admit them.
    pub(super) fn leads_claimants(&self) -> bool {
        self.settings.claimant_port_range.is_some()
    }

    /// What a claimant reaches of the agent's pod, as an egress rule: the activator, which holds its connections where
    /// what it claims from sleeps. Which of its ports are open to whom is the policy of each offering's.
    pub(super) fn to_activator(&self) -> Option<Value> {
        let settings = &self.settings;
        let ranges = [settings.activator_port_range.as_ref()?, settings.claimant_port_range.as_ref()?];
        let ports = ranges.map(|range| json!({ "protocol": "TCP", "port": range.start(), "endPort": range.end() }));
        Some(json!({ "to": [agent_peer(&self.agent_place())], "ports": ports }))
    }

    /// The claimants of an environment's offering here, each with its namespace.
    pub(super) fn claimants_of(&self, id: &str) -> Result<BTreeMap<String, String>, String> {
        let claimants = self.holdings()?.claimants().remove(id).unwrap_or_default();
        Ok(claimants.into_iter().filter_map(|id| Some((id.clone(), self.namespace_of(&id)?))).collect())
    }

    /// The namespaces of the offerings an environment claims from here.
    pub(super) fn claimed_from(&self, id: &str) -> Result<Vec<String>, String> {
        let claimed = self.holdings()?.claimed_by(id);
        Ok(claimed.iter().filter_map(|id| self.namespace_of(id)).collect())
    }

    /// Takes how an offering's environment stands; `None` for one that is none, or is gone.
    pub(super) fn note_offered(&self, id: &str, view: Option<OfferingView>) {
        let before = match view.clone() {
            Some(view) => self.offered.borrow_mut().insert(id.to_owned(), view),
            None => self.offered.borrow_mut().remove(id),
        };
        let changed = self.offered_changed.borrow().clone();
        if let Some(changed) = changed.filter(|_| before != view) {
            changed(id);
        }
    }
}

impl Offerings for Kubernetes {
    fn watch(&self, changed: Rc<dyn Fn(&str)>) {
        *self.offered_changed.borrow_mut() = Some(changed);
    }

    fn offering(&self, environment_id: &str) -> Option<OfferingView> {
        self.offered.borrow().get(environment_id).cloned()
    }

    fn calling(&self, environment_id: &str) -> Calling {
        self.callers.begin(environment_id)
    }
}
