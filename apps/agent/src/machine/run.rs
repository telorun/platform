//! What the machine did of one environment: the record a restarted agent goes on from. It is written before
//! what it says is done, so a kill leaves at most something the record knows of. No Node twin.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use aws_lc_rs::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use telo_agent_protocol::{
    ApplicationPort, Deployment, InstanceExit, ObservedDeployment, PresentEnvironment, Runtime, VolumeAccess,
};
use telorun_provisioner_protocol::Address;

use super::claim_relay::RelayPin;
use super::edge::{EdgeRoute, Upstreams};
use super::health::Asked;
use super::packet_filter::{Claimed, Service};
use super::ports::LOOPBACK;
use super::subnets::Subnet;
use crate::bounds::{HEALTH_PORT, ROUTE_HOLD};
use crate::scale_to_zero::activator::Leads as ActivatorLeads;
use crate::scale_to_zero::{Asleep, Waking};

/// A deployment, and since when it is what it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub deployment: Deployment,
    /// Milliseconds since the epoch.
    pub since: i64,
}

/// A desktop app: its root declares a `Telo.DesktopHost` need. It runs one instance, stopped before the next
/// starts, and the port its windows show is the desktop host's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Desktop {
    /// The root's port the need names (`suppliedBy: host`): never routed, and given no number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
}

/// What a contract's needs report says of a desktop app: its root's `Telo.DesktopHost` need, and the port that
/// names; `None` for an app that opens no windows.
pub fn desktop(report: &serde_json::Map<String, serde_json::Value>) -> Option<Desktop> {
    let needs = report.get("needs")?.as_array()?;
    let desktop = |need: &&serde_json::Value| {
        need.pointer("/type/module").and_then(|of| of.as_str()) == Some("Telo")
            && need.pointer("/type/name").and_then(|of| of.as_str()) == Some("DesktopHost")
    };
    let need = needs.iter().find(desktop)?;
    let port = need.pointer("/parameters/port").and_then(|port| port.as_str()).map(str::to_owned);
    Some(Desktop { port })
}

/// What the port a provisioner is called on speaks, as a manifest's `ports:` name it.
pub const PROVISIONER_PROTOCOL: &str = "telo.run/provisioner+http";

/// What a version's contract says of the ports a network may reach.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NetworkPorts {
    /// Those a provisioner is called on, by the agent alone: never routed, and given no address.
    pub provisioners: BTreeSet<String>,
    /// The others, which claimants of an offering reach.
    pub tcp: BTreeSet<String>,
    pub udp: BTreeSet<String>,
}

/// Reads them off a contract's `inputs`.
pub fn network_ports(inputs: &serde_json::Map<String, serde_json::Value>) -> NetworkPorts {
    let mut ports = NetworkPorts::default();
    for port in inputs.get("ports").and_then(serde_json::Value::as_array).into_iter().flatten() {
        let says = |member: &str| port.get(member).and_then(serde_json::Value::as_str);
        let Some(name) = says("name") else { continue };
        let of = match (says("protocol"), says("exposure"), says("transport")) {
            (Some(PROVISIONER_PROTOCOL), ..) => &mut ports.provisioners,
            (_, Some("network"), Some("udp")) => &mut ports.udp,
            (_, Some("network"), _) => &mut ports.tcp,
            _ => continue,
        };
        of.insert(name.to_owned());
    }
    ports
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceRun {
    /// Random; its label as well.
    pub id: String,
    pub deployment_id: String,
    /// Its address in the environment's range.
    pub slot: u8,
    pub run: u64,
    pub started_at: Option<i64>,
    /// When it last became healthy; `None` before the first time.
    pub ready_at: Option<i64>,
    pub last_exit: Option<InstanceExit>,
    /// It takes no new connection any more.
    pub leaves: bool,
    /// Since when none was: it ends once it is drained.
    pub draining: Option<i64>,
    /// Ends by itself in a row, and when it is started again after the last.
    pub ends: u32,
    pub restart_at: Option<i64>,
    /// The uid it is made as, chosen before it exists and let go of once it does, so a kill repeats the choice.
    #[serde(default)]
    pub user: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    pub subnet: Option<Subnet>,
    /// The port each routed port is asked at, for the life of its name: what is told of it stays the same where
    /// another version has it at another.
    pub service_ports: BTreeMap<String, u16>,
    pub serving: Option<Version>,
    /// What is being made to serve.
    pub rolling: Option<Version>,
    /// What was made to serve last, or is, and how that went.
    pub last: Option<ObservedDeployment>,
    pub instances: Vec<InstanceRun>,
    /// Versions of which instances are still there, to be gone.
    pub leaving: Vec<Version>,
    /// How many instances there is room for.
    pub admitted: u32,
    /// Since when none of its instances listens, where none does: from the end of the last that did, or from
    /// just before it is stopped, until its address has led to one that listens for the edge's retry window.
    /// Requests for it are held meanwhile, for its hold at most.
    pub unanswered_since: Option<i64>,
    /// What its routes last put in force were ([`fingerprint`]): believed by a restarted agent until it put a
    /// table in force itself.
    pub routed: Option<String>,
    /// Since when its requests are held for a final round of a volume it receives: from when its item named one
    /// until its address has led to an instance that listens for the edge's retry window, whatever its item says
    /// meanwhile.
    pub receiving: Option<i64>,
    /// The volumes being given whole to the environment's user, in the record before the first is touched: one a
    /// kill left half given is given again, whoever it looks to belong to.
    pub reowning: Vec<String>,
    /// On a machine whose workloads share its loopback, the ports each version's instance in a slot listens on
    /// (by [`ports_key`]), for as long as an instance of that version has that slot: given by the machine's one
    /// allocator, and given up for others when another program holds one.
    pub ports: BTreeMap<String, InstancePorts>,
    /// Of an environment that writes alone on such a machine, the ports its last instance to end had: the next one
    /// takes the same, by name, whichever version it is of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lasting_ports: Option<InstancePorts>,
    /// The deployment of a desktop app whose instance ended by itself with status 0 (its user closed it): nothing
    /// of it is started again, and it is reported `finished`, until another deployment is wanted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished: Option<String>,
    /// Of each version that is a desktop app, what its contract's needs report says of that, by deployment id:
    /// known once its closure is had, before any instance of it is made.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub desktops: BTreeMap<String, Desktop>,
    /// Of each version, the ports its contract lets a network reach, by deployment id: known once its closure is
    /// had, before any instance of it is made.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub network_ports: BTreeMap<String, NetworkPorts>,
    /// That it is asleep: written once its last instance stopped for want of connections, cleared once one is
    /// ready, or a deployment is healthy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asleep: Option<Asleep>,
    /// That its instances are being started with nothing ready, since it stopped sleeping without a connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waking: Option<Waking>,
    /// Where the activator listens for each wakeable port, on loopback, for the life of the port's name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub activator_ports: BTreeMap<String, u16>,
    /// The relay claimants of its offering reach it by, where the driver has one: from before that is there until it
    /// is gone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim_relay: Option<RelayPin>,
    /// The slots of its range that are relays' and no instance's, by the offering's environment each relay is of: its
    /// own, and those of what it claims from. Given up once that relay left its network.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub relay_slots: BTreeMap<String, u8>,
}

/// The loopback ports of one version's instance in one slot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstancePorts {
    pub health: u16,
    /// By the name of each port the version declares.
    pub ports: BTreeMap<String, u16>,
}

/// What [`Run::ports`] keeps one version's slot under.
pub fn ports_key(deployment_id: &str, slot: u8) -> String {
    format!("{deployment_id}/{slot}")
}

/// Who holds, among an environment's, the loopback ports of a version that writes alone: not one version's slot,
/// since they outlast it.
pub const LASTING_PORTS: &str = "lasting";

/// Why a route to the port a desktop app's windows show is not answered.
pub const WINDOW_PORT_UNROUTED: &str = "The port a desktop app's windows show is its own, and is never routed.";
/// Why a route to a provisioner's port is not.
pub const PROVISIONER_PORT_UNROUTED: &str = "The port a provisioner is called on is the agent's alone, and is never routed.";

/// Where a route leads: to the service address, or, where the machine has none, to the instances themselves, of
/// which `up` says whether one runs and answers for its health.
#[derive(Clone, Copy)]
pub enum Leads<'a> {
    Service,
    Instances(&'a dyn Fn(&str) -> bool),
}

/// When a request held reached an instance `window` ago: what lets go of it.
pub fn released(reached: Option<i64>, window: Duration) -> Option<i64> {
    let window = i64::try_from(window.as_millis()).unwrap_or(i64::MAX);
    reached.map(|reached| reached.saturating_add(window))
}

/// Whether a deployment's instances write alone: one at a time, always at the same address.
pub fn alone(deployment: &Deployment) -> bool {
    deployment.mounts.iter().any(|mount| mount.access == VolumeAccess::SingleWriter)
}

/// How many instances a deployment is wanted in.
pub fn replicas(environment: &PresentEnvironment, deployment: &Deployment) -> u32 {
    match alone(deployment) {
        true => 1,
        false => environment.replicas,
    }
}

/// What a list of routes is, to tell whether it is the one in force.
pub fn fingerprint(routes: &[EdgeRoute]) -> String {
    let made = digest(&SHA256, format!("{routes:?}").as_bytes());
    made.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where an instance answers for its health: a port its application has not itself.
pub fn health_port(ports: &[ApplicationPort]) -> u16 {
    (HEALTH_PORT..u16::MAX).find(|port| ports.iter().all(|of| of.port != *port)).unwrap_or(HEALTH_PORT)
}

/// The first telo version whose root kernel reads `TELO_HOST_HEALTH_LISTEN` as a host-less `:<port>`.
pub const HOST_LESS_HEALTH_LISTEN_FROM: (u64, u64, u64) = (0, 144, 0);

/// The `TELO_HOST_HEALTH_LISTEN` of an instance listening on every address of its pod: `:<port>` for a runtime
/// that reads it (a `+unreleased` build always does), `0.0.0.0:<port>` for an older one (or one whose version is not
/// `major.minor.patch`).
pub fn pod_health_listen(runtime: &Runtime, port: u16) -> String {
    let mut parts = runtime.telo.split(|c: char| !c.is_ascii_digit()).map(|part| part.parse::<u64>());
    let version = match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch))) => Some((major, minor, patch)),
        _ => None,
    };
    // A runtime that is this tree's own build is the newest there is, whatever the version it reports.
    let unreleased = runtime.telo.ends_with("+unreleased");
    match version {
        Some(version) if unreleased || version >= HOST_LESS_HEALTH_LISTEN_FROM => format!(":{port}"),
        _ => format!("0.0.0.0:{port}"),
    }
}

pub fn port_of(deployment: &Deployment, name: &str) -> Option<u16> {
    deployment.ports.iter().find(|port| port.name == name).map(|port| port.port)
}

/// What is asked of an instance to know whether it is healthy.
pub fn asked(deployment: &Deployment, address: Ipv4Addr) -> Asked {
    let main = deployment.main_port.as_ref().and_then(|name| port_of(deployment, name));
    Asked {
        ready: SocketAddr::new(address.into(), health_port(&deployment.ports)),
        main: main.map(|port| SocketAddr::new(address.into(), port)),
    }
}

impl Run {
    /// Notes whether a version is a desktop app, and forgets what is noted of versions there are no more.
    pub fn note_desktop(&mut self, deployment_id: &str, desktop: Option<Desktop>) {
        match desktop {
            Some(desktop) => drop(self.desktops.insert(deployment_id.to_owned(), desktop)),
            None => drop(self.desktops.remove(deployment_id)),
        }
        let there = self.versions();
        self.desktops.retain(|id, _| there.contains(id));
    }

    /// Notes the ports a version's contract lets a network reach, and forgets those of versions there are no more.
    pub fn note_network_ports(&mut self, deployment_id: &str, ports: NetworkPorts) {
        self.network_ports.insert(deployment_id.to_owned(), ports);
        let there = self.versions();
        self.network_ports.retain(|id, _| there.contains(id));
    }

    /// The deployments of the versions something may run of.
    fn versions(&self) -> BTreeSet<String> {
        self.wanted().chain(&self.leaving).map(|version| version.deployment.id.clone()).collect()
    }

    /// What a wanted version of which nothing is noted yet is made of.
    pub fn unnoted(&self) -> Option<&Deployment> {
        let serving = self.serving.as_ref().map(|version| &version.deployment);
        serving.filter(|deployment| !self.network_ports.contains_key(&deployment.id))
    }

    /// Whether a provisioner is called at `port` in a version that serves or is made to.
    pub fn provisioner_port(&self, port: &str) -> bool {
        let noted = self.wanted().filter_map(|version| self.network_ports.get(&version.deployment.id));
        noted.into_iter().any(|ports| ports.provisioners.contains(port))
    }

    /// Whether claimants could reach something of a version that serves or is made to: a TCP port open to the network
    /// that no provisioner is called on, or one whose ports are not noted yet.
    pub fn may_be_claimed(&self) -> bool {
        let may = |version: &Version| {
            self.network_ports.get(&version.deployment.id).is_none_or(|ports| !ports.tcp.is_empty())
        };
        self.wanted().any(may)
    }

    /// Whether claimants of the environment's offering reach `port`, and by which transport.
    fn claimed(&self, environment: &PresentEnvironment, port: &str) -> Option<bool> {
        environment.need_offering_id.as_ref()?;
        if self.provisioner_port(port) {
            return None;
        }
        let noted = || self.wanted().filter_map(|version| self.network_ports.get(&version.deployment.id));
        if noted().any(|ports| ports.tcp.contains(port)) {
            return Some(false);
        }
        noted().any(|ports| ports.udp.contains(port)).then_some(true)
    }

    /// Whether `port` has an address for claimants alone: no request waits for it at the edge.
    fn claimed_alone(&self, environment: &PresentEnvironment, port: &str) -> bool {
        environment.need_offering_id.is_some() && environment.routes.iter().all(|route| route.port != port)
    }

    /// The names of the ports of the version that serves which claimants reach; `None` before one serves.
    pub fn claimable(&self) -> Option<impl Iterator<Item = &String>> {
        let ports = self.network_ports.get(&self.serving.as_ref()?.deployment.id)?;
        Some(ports.tcp.iter().chain(&ports.udp))
    }

    /// The addresses of those at the environment's service address; `None` while one has none.
    pub fn service_addresses(&self) -> Option<BTreeMap<String, Address>> {
        let host = self.subnet?.service().to_string();
        self.claimable()?.map(|name| self.address_at(&host, name)).collect()
    }

    /// The addresses at `host` of the ports a relay forwards, which are the TCP ones alone.
    pub fn relayed_addresses(&self, host: &str) -> Option<BTreeMap<String, Address>> {
        let ports = self.network_ports.get(&self.serving.as_ref()?.deployment.id)?;
        ports.tcp.iter().map(|name| self.address_at(host, name)).collect()
    }

    fn address_at(&self, host: &str, name: &str) -> Option<(String, Address)> {
        Some((name.to_owned(), Address { host: host.to_owned(), port: *self.service_ports.get(name)? }))
    }

    /// The same on a machine whose workloads share its loopback: at the port of an instance of what serves, or what
    /// the last one of an environment that writes alone had, which the next takes.
    pub fn loopback_addresses(&self) -> Option<BTreeMap<String, Address>> {
        let serving = self.serving.as_ref()?;
        let of_it = self.instances.iter().filter(|instance| instance.deployment_id == serving.deployment.id);
        let slots = of_it.map(|instance| &instance.slot).collect::<BTreeSet<_>>();
        let of_instance = slots.into_iter().find_map(|slot| self.ports.get(&ports_key(&serving.deployment.id, *slot)));
        let ports = of_instance.or(self.lasting_ports.as_ref());
        let at = |name: &String| {
            Some((name.clone(), Address { host: LOOPBACK.to_string(), port: *ports?.ports.get(name)? }))
        };
        self.claimable()?.map(at).collect()
    }

    /// Where an instance that takes requests is called for what the version that serves provides, `up` saying whether
    /// one runs and answers for its health: `Ok(None)` while none is, and why it is never called otherwise.
    pub fn provisioner(&self, up: impl Fn(&str) -> bool) -> Result<Option<SocketAddrV4>, String> {
        let Some(serving) = &self.serving else { return Ok(None) };
        let ports = self.network_ports.get(&serving.deployment.id);
        let mut provisioners = ports.into_iter().flat_map(|ports| &ports.provisioners);
        let (Some(port), None) = (provisioners.next(), provisioners.next()) else {
            return Err(format!("The version that serves declares no single {PROVISIONER_PROTOCOL} port."));
        };
        let of_it = self.instances.iter().filter(|instance| instance.deployment_id == serving.deployment.id);
        let mut ready = of_it.filter(|instance| self.listens(instance) && up(&instance.id));
        Ok(ready.find_map(|instance| self.endpoint(serving, instance.slot, port)))
    }

    /// Whether a version is a desktop app.
    pub fn desktop(&self, version: &Version) -> Option<&Desktop> {
        self.desktops.get(&version.deployment.id)
    }

    /// Whether a version's instances run one at a time, always in slot 0: one writes alone, or it is a desktop app.
    pub fn alone(&self, version: &Version) -> bool {
        alone(&version.deployment) || self.desktop(version).is_some()
    }

    /// How many instances a version is wanted in.
    pub fn replicas(&self, version: &Version, environment: &PresentEnvironment) -> u32 {
        if self.alone(version) { 1 } else { environment.replicas }
    }

    /// Whether `port` is the one a version's windows show.
    pub fn shows(&self, version: &Version, port: &str) -> bool {
        self.desktop(version).and_then(|desktop| desktop.port.as_deref()) == Some(port)
    }

    /// The versions something may run of.
    pub fn version(&self, deployment_id: &str) -> Option<&Version> {
        let running = [&self.serving, &self.rolling].into_iter().flatten();
        running.chain(&self.leaving).find(|version| version.deployment.id == deployment_id)
    }

    /// The version being made to serve is given up: what is there of it is to be gone.
    pub fn give_up(&mut self) {
        let Some(rolling) = self.rolling.take() else { return };
        self.leaving.push(rolling);
        if let Some(waking) = &mut self.waking {
            // What serves is started from here on.
            *waking = Waking { since: crate::instants::now(), failure: None };
        }
    }

    /// The version being made to serve serves, and the one before it is to be gone.
    pub fn switch(&mut self, at: i64) {
        self.leaving.extend(self.serving.take());
        self.serving = self.rolling.take().map(|version| Version { since: at, ..version });
        let serving = self.serving.as_ref().map(|version| version.deployment.id.clone());
        for instance in &mut self.instances {
            if Some(&instance.deployment_id) != serving.as_ref() {
                instance.leaves = true;
            }
        }
    }

    pub fn instance(&mut self, id: &str) -> Option<&mut InstanceRun> {
        self.instances.iter_mut().find(|instance| instance.id == id)
    }

    /// A slot nobody has, of `slots`.
    pub fn free_slot(&self, slots: Option<u8>) -> Option<u8> {
        (0..slots?).find(|slot| self.is_free(*slot))
    }

    fn is_free(&self, slot: u8) -> bool {
        self.instances.iter().all(|instance| instance.slot != slot) && !self.relay_slots.values().any(|of| *of == slot)
    }

    /// Reserves a slot of `slots` for the relay of an offering's environment, where it has none: the last that is
    /// free, never the one a version that writes alone has for life. Whether it was reserved now; `None` where there
    /// is none left.
    pub fn reserve_relay_slot(&mut self, offering_environment_id: &str, slots: u8) -> Option<bool> {
        if self.relay_slots.contains_key(offering_environment_id) {
            return Some(false);
        }
        let slot = (1..slots).rev().find(|slot| self.is_free(*slot))?;
        self.relay_slots.insert(offering_environment_id.to_owned(), slot);
        Some(true)
    }

    /// Where the relay of an offering's environment is in its range.
    pub fn relay_address(&self, offering_environment_id: &str) -> Option<Ipv4Addr> {
        self.subnet?.slot(*self.relay_slots.get(offering_environment_id)?)
    }

    /// Where an instance of `version` in `slot` takes `port`: its address in the range, or its own loopback port.
    fn endpoint(&self, version: &Version, slot: u8, port: &str) -> Option<SocketAddrV4> {
        match self.subnet {
            Some(subnet) => Some(SocketAddrV4::new(subnet.slot(slot)?, port_of(&version.deployment, port)?)),
            None => {
                let ports = self.ports.get(&ports_key(&version.deployment.id, slot))?;
                Some(SocketAddrV4::new(LOOPBACK, *ports.ports.get(port)?))
            }
        }
    }

    /// What is asked of an instance to know whether it is healthy, at its address or its loopback ports.
    pub fn asked(&self, deployment: &Deployment, slot: u8) -> Option<Asked> {
        match self.subnet {
            Some(subnet) => Some(asked(deployment, subnet.slot(slot)?)),
            None => {
                let ports = self.ports.get(&ports_key(&deployment.id, slot))?;
                let main = deployment.main_port.as_ref().and_then(|name| ports.ports.get(name));
                Some(Asked {
                    ready: SocketAddr::new(LOOPBACK.into(), ports.health),
                    main: main.map(|port| SocketAddr::new(LOOPBACK.into(), *port)),
                })
            }
        }
    }

    /// Who holds what [`Run::ports`] keeps under `key`, among the environment's.
    pub fn port_holder<'a>(&self, key: &'a str) -> &'a str {
        let version = key.split_once('/').and_then(|(deployment_id, _)| self.version(deployment_id));
        match version.is_some_and(|version| alone(&version.deployment)) {
            true => LASTING_PORTS,
            false => key,
        }
    }

    /// Forgets the ports kept from one version to the next once no version there is writes alone; whether it did.
    pub fn forget_lasting_ports(&mut self) -> bool {
        let mut versions = [&self.serving, &self.rolling].into_iter().flatten().chain(&self.leaving);
        !versions.any(|version| alone(&version.deployment)) && self.lasting_ports.take().is_some()
    }

    /// Gives up the loopback ports of slots no instance of their version has any more; those given up, by their
    /// keys. What a version that writes alone had is kept for the next instance.
    pub fn prune_ports(&mut self) -> Vec<String> {
        let held: BTreeSet<String> =
            self.instances.iter().map(|instance| ports_key(&instance.deployment_id, instance.slot)).collect();
        let gone: Vec<String> = self.ports.keys().filter(|key| !held.contains(*key)).cloned().collect();
        for key in &gone {
            let lasting = self.port_holder(key) == LASTING_PORTS;
            let had = self.ports.remove(key);
            if lasting && had.is_some() {
                self.lasting_ports = had;
            }
        }
        gone
    }

    /// The versions whose instances answer: what serves, and what is made to once an instance of it is ready.
    fn answering(&self) -> impl Iterator<Item = &Version> {
        let ready = |version: &&Version| {
            let of =
                |instance: &InstanceRun| instance.deployment_id == version.deployment.id && instance.ready_at.is_some();
            self.instances.iter().any(of)
        };
        self.serving.iter().chain(self.rolling.iter().filter(ready))
    }

    /// Whether an instance of a deployment became healthy.
    pub fn ready(&self, deployment_id: &str) -> bool {
        self.instances.iter().any(|instance| instance.deployment_id == deployment_id && instance.ready_at.is_some())
    }

    /// What serves and what is made to, ready or not.
    fn wanted(&self) -> impl Iterator<Item = &Version> {
        self.serving.iter().chain(self.rolling.iter())
    }

    /// Whether an instance takes requests: healthy since it was started last, and staying.
    fn listens(&self, instance: &InstanceRun) -> bool {
        instance.ready_at.is_some()
            && !instance.leaves
            && instance.restart_at.is_none()
            && instance.started_at <= instance.ready_at
            && self.answering().any(|version| version.deployment.id == instance.deployment_id)
    }

    /// When a request held for it since `since` first reaches an instance: once every routed port's address leads,
    /// in force, to an instance that listens and became healthy at `since` or later — for each port the soonest
    /// such instance, at the later of when its endpoint was led to (`led_since`, by service port and endpoint) and
    /// when it became healthy. `None` while a port leads to none.
    pub fn reached(&self, since: i64, led_since: impl Fn(u16, SocketAddrV4) -> Option<i64>) -> Option<i64> {
        let served = |name: &str| {
            self.unrouted(name).is_none() && self.answering().any(|version| port_of(&version.deployment, name).is_some())
        };
        let mut reached = None;
        for (name, port) in self.service_ports.iter().filter(|(name, _)| served(name)) {
            let soonest = self.instances.iter().filter(|instance| self.listens(instance)).filter_map(|instance| {
                let ready_at = instance.ready_at.filter(|ready_at| *ready_at >= since)?;
                let version = self.answering().find(|version| version.deployment.id == instance.deployment_id)?;
                let endpoint = self.endpoint(version, instance.slot, name)?;
                Some(led_since(*port, endpoint)?.max(ready_at))
            });
            let soonest = soonest.min()?;
            reached = Some(reached.map_or(soonest, |reached: i64| reached.max(soonest)));
        }
        reached
    }

    /// Notes that none of its instances listens since `at`, where none does and it served, or that a request held
    /// since then reached one `window` ago at `now` (`reached`, [`Self::reached`] of `unanswered_since`), or that
    /// one listens and its `hold` passed; whether that is another than before.
    pub fn note_unanswered(
        &mut self,
        at: i64,
        now: i64,
        reached: Option<i64>,
        window: Duration,
        hold: Duration,
    ) -> bool {
        let hold = i64::try_from(hold.as_millis()).unwrap_or(i64::MAX);
        let listens = self.instances.iter().any(|instance| self.listens(instance));
        let since = match self.unanswered_since {
            Some(_) if released(reached, window).is_some_and(|released| released <= now) => None,
            Some(since) if listens && since.saturating_add(hold) <= now => None,
            Some(since) => Some(since),
            None if self.serving.is_some() && !listens => Some(at),
            None => None,
        };
        let other = since != self.unanswered_since;
        self.unanswered_since = since;
        other
    }

    /// Until when requests for it may be held, in milliseconds since the epoch, where they may be at `now`: none of
    /// its instances listened since `unanswered_since`, or its address led to one less than `window` ago
    /// (`reached`, [`Self::reached`] of `unanswered_since`), and its hold has not passed since. One that is
    /// suspended, or never served, holds none.
    pub fn holding_until(
        &self,
        environment: &PresentEnvironment,
        now: i64,
        reached: Option<i64>,
        window: Duration,
    ) -> Option<i64> {
        let routed = self.service_ports.keys().any(|port| !self.claimed_alone(environment, port));
        if environment.suspended || self.finished.is_some() || self.serving.is_none() || !routed {
            return None;
        }
        let since = self.unanswered_since?;
        let hold = i64::try_from(self.hold(environment).as_millis()).unwrap_or(i64::MAX);
        let until = since.saturating_add(hold);
        let until = released(reached, window).map_or(until, |released| released.min(until));
        Some(until).filter(|until| *until > now)
    }

    /// Notes that its requests are held for a final round from `now`, where `named` (its item names one to receive)
    /// and no instance was reached, or that a request held for it reached one `window` ago (`reached`,
    /// [`Self::reached`] since 0); whether that is another than before.
    pub fn note_receiving(&mut self, named: bool, now: i64, reached: Option<i64>, window: Duration) -> bool {
        let released = released(reached, window).is_some_and(|released| released <= now);
        let receiving = match self.receiving {
            Some(_) if released => None,
            Some(since) => Some(since),
            None if named && !released => Some(now),
            None => None,
        };
        let other = receiving != self.receiving;
        self.receiving = receiving;
        other
    }

    /// Whether requests for it are held at `now` for a final round it receives: its item names one (`named`), or
    /// named one since [`Self::receiving`], and its address did not lead to an instance `window` ago (`reached`,
    /// [`Self::reached`] since 0). One that is suspended holds none.
    pub fn holding_received(
        &self,
        environment: &PresentEnvironment,
        named: bool,
        now: i64,
        reached: Option<i64>,
        window: Duration,
    ) -> bool {
        let waiting = named || self.receiving.is_some();
        !environment.suspended && waiting && released(reached, window).is_none_or(|released| released > now)
    }

    /// How long a request waits for an instance that takes it.
    pub fn hold(&self, environment: &PresentEnvironment) -> Duration {
        match self.wanted().next() {
            Some(version) if self.alone(version) => Duration::from_secs(environment.hold_seconds),
            _ => ROUTE_HOLD,
        }
    }

    /// Gives each routed port that has none the one it is asked at, and in an environment that holds an offering
    /// each one its claimants reach; whether there was any.
    pub fn name_ports(&mut self, environment: &PresentEnvironment) -> bool {
        let noted = self.wanted().filter_map(|version| self.network_ports.get(&version.deployment.id));
        let claimed = noted.flat_map(|ports| ports.tcp.iter().chain(&ports.udp));
        // Where there is no service address they are reached at the instances' own.
        let claimed = claimed.filter(|_| environment.need_offering_id.is_some() && self.subnet.is_some());
        let names: Vec<String> = environment.routes.iter().map(|route| &route.port).chain(claimed).cloned().collect();
        let mut named = false;
        for name in names {
            if self.service_ports.contains_key(&name) || self.window_port(&name) || self.provisioner_port(&name) {
                continue;
            }
            let Some(port) = self.wanted().find_map(|of| port_of(&of.deployment, &name)) else { continue };
            let free = |port: &u16| !self.service_ports.values().any(|taken| taken == port);
            let Some(port) = (port..=u16::MAX).chain(1..port).find(free) else { continue };
            self.service_ports.insert(name, port);
            named = true;
        }
        named
    }

    /// The environment's one address, and where each port of it leads: `None` before anything is asked there.
    /// `up` is whether an instance runs and answers for its health.
    pub fn service(&self, environment: &PresentEnvironment, up: impl Fn(&str) -> bool) -> Option<Service> {
        self.service_to(environment, false, |name| {
            if environment.suspended { Vec::new() } else { self.endpoints(name, &up) }
        })
    }

    /// The same address while the activator holds its connections: each port leads to where that listens for it
    /// on the machine's loopback, by name, and one it does not hold leads nowhere. For claimants it listens at the
    /// machine's own address in the environment's range, at the same port.
    pub fn service_held(
        &self,
        environment: &PresentEnvironment,
        activator: &BTreeMap<String, SocketAddr>,
    ) -> Option<Service> {
        self.service_to(environment, true, |name| match activator.get(name) {
            Some(SocketAddr::V4(at)) => vec![*at],
            _ => Vec::new(),
        })
    }

    /// The same address where these instances take its connections, healthy for long enough or not.
    pub fn service_by(&self, environment: &PresentEnvironment, instances: &BTreeSet<String>) -> Option<Service> {
        self.service_to(environment, false, |name| {
            let taking = self.instances.iter().filter(|instance| instances.contains(&instance.id));
            let at = taking.filter_map(|instance| self.endpoint(self.version(&instance.deployment_id)?, instance.slot, name));
            let mut at: Vec<_> = at.collect();
            at.sort_unstable();
            at
        })
    }

    fn service_to(
        &self,
        environment: &PresentEnvironment,
        held: bool,
        to: impl Fn(&str) -> Vec<SocketAddrV4>,
    ) -> Option<Service> {
        let subnet = self.subnet.filter(|_| !self.service_ports.is_empty())?;
        let (mut ports, mut claimed) = (BTreeMap::new(), BTreeMap::new());
        for (name, port) in &self.service_ports {
            // What became a provisioner's is the agent's alone, which calls it at the instances.
            let leads = if self.provisioner_port(name) { Vec::new() } else { to(name) };
            if let Some(udp) = self.claimed(environment, name) {
                let activator = self.activator_for_claimants(name).filter(|_| !udp);
                let to = match held {
                    true => activator.filter(|_| !leads.is_empty()).into_iter().collect(),
                    false => leads.clone(),
                };
                claimed.insert(*port, Claimed { udp, to, activator });
            }
            ports.insert(*port, leads);
        }
        Some(Service { address: subnet.service(), ports, claimed, claimants: BTreeSet::new() })
    }

    /// Where the activator listens for claimants at a port, once it has one: at the machine's own address in the
    /// environment's range, by the number it has on loopback.
    fn activator_for_claimants(&self, port: &str) -> Option<SocketAddrV4> {
        Some(SocketAddrV4::new(self.subnet?.gateway(), *self.activator_ports.get(port)?))
    }

    /// Where it does at each of `ports` that claimants reach by TCP, by name.
    pub fn held_for_claimants<'a>(
        &self,
        environment: &PresentEnvironment,
        ports: impl Iterator<Item = &'a String>,
    ) -> BTreeMap<String, SocketAddr> {
        let claimed = ports.filter(|name| self.claimed(environment, name) == Some(false));
        let at = claimed.filter_map(|name| Some((name.clone(), SocketAddr::V4(self.activator_for_claimants(name)?))));
        at.collect()
    }

    /// The same, by the port of the service address that leads there.
    pub fn gate(&self, environment: &PresentEnvironment, port: u16) -> Option<SocketAddrV4> {
        let (name, _) = self.service_ports.iter().find(|(_, of)| **of == port)?;
        self.claimed(environment, name).filter(|udp| !udp).and_then(|_| self.activator_for_claimants(name))
    }

    /// Where a service leads, by the names of its ports: where the activator carries what it held.
    pub fn leads_of(&self, service: Option<&Service>) -> ActivatorLeads {
        let to = |port: &u16| service.and_then(|service| service.ports.get(port)).cloned().unwrap_or_default();
        let named = self.service_ports.iter().map(|(name, port)| {
            (name.clone(), to(port).into_iter().map(SocketAddr::V4).collect())
        });
        named.collect()
    }

    /// Whether an instance takes connections as its item asks: healthy, and staying.
    pub fn answered_by(&self, up: impl Fn(&str) -> bool) -> bool {
        self.instances.iter().any(|instance| self.listens(instance) && up(&instance.id))
    }

    /// Those that are ready and stay, or slot 0 of a version that writes alone. One that ended leaves at once where
    /// another is left, and comes back once it is healthy; the last of all stays, and is reached as soon as it
    /// listens again.
    fn endpoints(&self, port: &str, up: &dyn Fn(&str) -> bool) -> Vec<SocketAddrV4> {
        let at = |version: &Version, slot: u8| self.endpoint(version, slot, port);
        // Whoever writes alone is there, whether or not it listens yet: what serves, else what is made to, so that a
        // request held for a first version reaches it as soon as it listens.
        let first = self.answering().next().or_else(|| self.wanted().next());
        if let Some(version) = first.filter(|version| self.alone(version)) {
            return at(version, 0).into_iter().collect();
        }
        let stays = self.instances.iter().filter(|instance| instance.ready_at.is_some() && !instance.leaves);
        let stays = stays.filter_map(|instance| {
            let mut versions = self.answering();
            let version = versions.find(|version| version.deployment.id == instance.deployment_id)?;
            let answers = instance.restart_at.is_none() && instance.started_at <= instance.ready_at && up(&instance.id);
            Some((at(version, instance.slot)?, answers))
        });
        let mut stays: Vec<_> = stays.collect();
        stays.sort_unstable();
        let any = stays.iter().any(|(_, answers)| *answers);
        stays.into_iter().filter(|(_, answers)| *answers || !any).map(|(endpoint, _)| endpoint).collect()
    }

    /// Where a route to a port leads, which no rollout changes: the service address from the first load of a
    /// version that has the port, whether or not anything answers there yet. Where the machine has no service
    /// address, the endpoints that take requests, or, while none does, every instance of the first version that
    /// has the port, so that a request held for it reaches one as soon as it listens.
    fn upstreams(&self, environment: &PresentEnvironment, port: &str, leads: Leads<'_>) -> Upstreams {
        if environment.suspended || self.finished.is_some() {
            return Upstreams::Suspended;
        }
        let has = |version: &Version| port_of(&version.deployment, port).is_some();
        if let Leads::Instances(up) = leads {
            let Some(first) = self.wanted().find(|version| has(version)) else { return Upstreams::None };
            let mut endpoints = self.endpoints(port, up);
            if endpoints.is_empty() {
                let of_first = self.instances.iter().filter(|instance| instance.deployment_id == first.deployment.id);
                endpoints = of_first.filter_map(|instance| self.endpoint(first, instance.slot, port)).collect();
                endpoints.sort_unstable();
            }
            let endpoints = endpoints.into_iter().map(SocketAddr::V4).collect();
            return Upstreams::Instances { endpoints, hold: self.hold(environment) };
        }
        let (Some(subnet), Some(asked)) = (self.subnet, self.service_ports.get(port)) else { return Upstreams::None };
        if !self.wanted().any(has) {
            return Upstreams::None;
        }
        Upstreams::Service { address: SocketAddr::new(subnet.service().into(), *asked), hold: self.hold(environment) }
    }

    /// Whether `port` is the one a desktop app's windows show, which nothing routes.
    pub fn window_port(&self, port: &str) -> bool {
        self.wanted().any(|version| self.shows(version, port))
    }

    /// Why nothing routes `port`; `None` for one that is.
    pub fn unrouted(&self, port: &str) -> Option<&'static str> {
        if self.window_port(port) {
            return Some(WINDOW_PORT_UNROUTED);
        }
        self.provisioner_port(port).then_some(PROVISIONER_PORT_UNROUTED)
    }

    /// Its routes but those to a port nothing routes ([`Self::unrouted`]).
    pub fn routes(&self, environment: &PresentEnvironment, leads: Leads<'_>) -> Vec<EdgeRoute> {
        let routed = environment.routes.iter().filter(|route| self.unrouted(&route.port).is_none());
        let routes = routed.map(|route| EdgeRoute {
            environment_id: environment.environment_id.clone(),
            need: route.need.clone(),
            port: route.port.clone(),
            at: route.at.clone(),
            r#use: route.r#use.clone(),
            certificate: route.certificate.clone(),
            upstreams: self.upstreams(environment, &route.port, leads),
            forwarded_from: route.forwarded_from.clone(),
            certificate_attempt: route.certificate_attempt,
        });
        routes.collect()
    }
}

#[cfg(test)]
mod tests {
    use telo_agent_protocol::{
        ClosurePlatform, ClosureReference, DeployedApplication, EnvironmentNames, HostValues, ImageArtifact,
        PortProtocol, Resources, Runtime, RuntimeArtifact, Timeouts, Trigger, VolumeMount,
    };

    use super::*;

    const CLOSURE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const HOLD: i64 = 45_000;

    #[test]
    fn a_pod_listens_host_less_only_for_a_runtime_that_reads_it() {
        let runtime = |telo: &str| Runtime { telo: telo.into(), kernel: "node".into(), artifacts: Vec::new() };
        assert_eq!(pod_health_listen(&runtime("0.143.1"), 9180), "0.0.0.0:9180");
        assert_eq!(pod_health_listen(&runtime("0.144.0"), 9180), ":9180");
        assert_eq!(pod_health_listen(&runtime("0.144.0+unreleased"), 9180), ":9180");
        assert_eq!(pod_health_listen(&runtime("0.143.1+unreleased"), 9180), ":9180");
        assert_eq!(pod_health_listen(&runtime("1.0.0"), 9180), ":9180");
        assert_eq!(pod_health_listen(&runtime("latest"), 9180), "0.0.0.0:9180");
    }

    fn deployment(alone: bool) -> Deployment {
        Deployment {
            id: "dpl_aaaaaaaaaaaaaaaaaaaaaa".into(),
            trigger: Trigger::Deploy,
            application: DeployedApplication { name: "Shop".into(), version: None },
            closure: ClosureReference { key: CLOSURE.into(), digest: CLOSURE.into(), bytes: 1, missing: false },
            version: telo_agent_protocol::PreparedVersion::Archive(telo_agent_protocol::ArchiveVersion {
                digest: CLOSURE.into(),
            }),
            provenance: None,
            origin: None,
            platform: ClosurePlatform {
                os: "linux".into(),
                arch: "amd64".into(),
                libc: Some("gnu".into()),
                abi: "node-24".into(),
            },
            runtime: Runtime {
                telo: "0.150.0".into(),
                kernel: "node".into(),
                artifacts: vec![RuntimeArtifact::Image(ImageArtifact {
                    reference: "a/b:c".into(),
                    digest: CLOSURE.into(),
                })],
            },
            entry: "app/telo.yaml".into(),
            ports: vec![ApplicationPort { name: "http".into(), port: 8080, protocol: PortProtocol::Tcp }],
            main_port: Some("http".into()),
            environment: Vec::new(),
            inputs: None,
            need_claim_ids: None,
            host_values: HostValues { public_url_template: None, public_url_secondary_template: None },
            mounts: match alone {
                true => vec![VolumeMount {
                    volume_id: "vol_aaaaaaaaaaaaaaaaaaaaaa".into(),
                    at: "needs/data".into(),
                    access: VolumeAccess::SingleWriter,
                }],
                false => Vec::new(),
            },
            resources: Resources { cpu_millicores: 1000, memory_mib: 512 },
            timeouts: Timeouts { start_seconds: 2, drain_seconds: 0, stop_seconds: 1 },
        }
    }

    fn environment(suspended: bool) -> PresentEnvironment {
        PresentEnvironment {
            environment_id: "env_aaaaaaaaaaaaaaaaaaaaaa".into(),
            generation: 1,
            names: EnvironmentNames {
                project: "acme".into(),
                stage: "production".into(),
                app: "shop".into(),
                label: "shop-production-a1b2c3".into(),
            },
            deployment: None,
            retained: Vec::new(),
            replicas: 1,
            suspended,
            project_id: None,
            stage_id: None,
            need_offering_id: None,
            scale_to_zero: None,
            routes: Vec::new(),
            hold_seconds: 45,
        }
    }

    fn instance(id: &str, started_at: i64, ready_at: Option<i64>) -> InstanceRun {
        InstanceRun {
            id: id.into(),
            deployment_id: "dpl_aaaaaaaaaaaaaaaaaaaaaa".into(),
            slot: 0,
            run: 0,
            started_at: Some(started_at),
            ready_at,
            last_exit: None,
            leaves: false,
            draining: None,
            ends: 0,
            restart_at: None,
            user: None,
        }
    }

    const WINDOW: Duration = Duration::from_millis(1100);

    fn subnet() -> Subnet {
        "10.231.45.0/27".parse().unwrap()
    }

    /// What serves, in one instance that listens since 500.
    fn serving(alone: bool) -> Run {
        Run {
            subnet: Some(subnet()),
            service_ports: [("http".to_owned(), 8080)].into(),
            serving: Some(Version { deployment: deployment(alone), since: 0 }),
            instances: vec![instance("old", 400, Some(500))],
            ..Run::default()
        }
    }

    /// Every endpoint led to since `at`.
    fn led_since(at: i64) -> impl Fn(u16, SocketAddrV4) -> Option<i64> + Copy {
        move |_, _| Some(at)
    }

    /// Notes and judges at `now` as a machine does, every endpoint led to since `led`.
    fn noted(run: &mut Run, at: i64, now: i64, led: i64) -> (bool, Option<i64>) {
        let present = environment(false);
        let reached = run.unanswered_since.and_then(|since| run.reached(since, led_since(led)));
        let other = run.note_unanswered(at, now, reached, WINDOW, run.hold(&present));
        let reached = run.unanswered_since.and_then(|since| run.reached(since, led_since(led)));
        (other, run.holding_until(&present, now, reached, WINDOW))
    }

    #[test]
    fn a_desktop_app_runs_alone_and_its_window_port_is_neither_routed_nor_waited_for() {
        let report = serde_json::json!({ "needs": [
            { "path": "data", "type": { "module": "Telo", "name": "DurableDirectory" }, "parameters": {} },
            { "path": "window", "type": { "module": "Telo", "name": "DesktopHost" }, "parameters": { "identifier": "run.telo.notes", "port": "ui" } },
        ] });
        let desktop = desktop(report.as_object().unwrap());
        assert_eq!(desktop, Some(Desktop { port: Some("ui".into()) }));
        let plain = serde_json::json!({ "needs": [{ "path": "data", "type": { "module": "Telo", "name": "DurableDirectory" } }] });
        assert_eq!(super::desktop(plain.as_object().unwrap()), None);
        let mut deployment = deployment(false);
        deployment.ports.push(ApplicationPort { name: "ui".into(), port: 7000, protocol: PortProtocol::Tcp });
        let version = Version { deployment, since: 0 };
        let mut run = Run { serving: Some(version.clone()), ..Run::default() };
        run.note_desktop(&version.deployment.id, desktop);
        let present = PresentEnvironment { replicas: 3, ..environment(false) };
        assert!(run.alone(&version) && run.replicas(&version, &present) == 1);
        let route = |port: &str| telo_agent_protocol::Route {
            need: port.into(),
            at: telo_agent_protocol::RouteAddress::Host(telo_agent_protocol::HostAddress { host: format!("{port}.localhost") }),
            port: port.into(),
            r#use: telo_agent_protocol::RouteUse::Address,
            certificate: telo_agent_protocol::CertificatePolicy::Acme,
            forwarded_from: Vec::new(),
            certificate_attempt: 0,
        };
        let present = PresentEnvironment { routes: vec![route("http"), route("ui")], ..present };
        run.name_ports(&present);
        assert_eq!(run.service_ports.keys().collect::<Vec<_>>(), ["http"]);
        let routes = run.routes(&present, Leads::Instances(&|_| true));
        assert_eq!(routes.iter().map(|route| route.port.as_str()).collect::<Vec<_>>(), ["http"]);
    }

    /// A version of a provisioner called on `api`, whose claimants reach `http`, `feed` by UDP, and not `debug`.
    fn providing(alone: bool) -> Run {
        let port = |name: &str, transport: &str, exposure: &str, protocol: Option<&str>| {
            serde_json::json!({ "name": name, "transport": transport, "exposure": exposure, "protocol": protocol })
        };
        let inputs = serde_json::json!({ "ports": [
            port("http", "tcp", "network", Some("http")),
            port("feed", "udp", "network", None),
            port("api", "tcp", "network", Some(PROVISIONER_PROTOCOL)),
            port("debug", "tcp", "local", None),
        ] });
        let mut run = Run { service_ports: BTreeMap::new(), ..serving(alone) };
        let Some(version) = &mut run.serving else { unreachable!() };
        for (name, port) in [("feed", 8080), ("api", 8081), ("debug", 8082)] {
            version.deployment.ports.push(ApplicationPort { name: name.into(), port, protocol: PortProtocol::Tcp });
        }
        let id = version.deployment.id.clone();
        run.note_network_ports(&id, network_ports(inputs.as_object().unwrap()));
        run
    }

    #[test]
    fn an_offering_s_ports_have_addresses_but_for_its_provisioner_s_and_hold_no_load_of_the_edge() {
        let mut run = providing(false);
        assert!(!run.name_ports(&environment(false)), "of one that holds no offering none has");
        let present = PresentEnvironment { need_offering_id: Some("off_aaaaaaaaaa".into()), ..environment(false) };
        assert!(run.name_ports(&present));
        // Two at one number are told apart by another.
        assert_eq!(run.service_ports.keys().collect::<Vec<_>>(), ["feed", "http"]);
        let service = run.service(&present, |_| true).unwrap();
        let claimed: Vec<_> = service.claimed.values().map(|claimed| (claimed.udp, claimed.to[0].to_string())).collect();
        assert_eq!(service.claimed.keys().collect::<BTreeSet<_>>(), run.service_ports.values().collect());
        assert_eq!(claimed.iter().filter(|(udp, _)| *udp).count(), 1);
        assert_eq!(run.service_addresses().unwrap()["http"].host, "10.231.45.30");
        assert_eq!(run.provisioner(|_| true), Ok(Some("10.231.45.2:8081".parse().unwrap())));
        assert_eq!(run.provisioner(|_| false), Ok(None), "of an instance that answers");
        // Nobody waits at the edge for what claimants alone reach.
        run.unanswered_since = Some(1000);
        assert_eq!(run.holding_until(&present, 1100, None, WINDOW), None);
    }

    #[test]
    fn a_relay_forwards_an_offering_s_tcp_ports_and_its_slot_is_no_instance_s() {
        let mut run = providing(false);
        run.name_ports(&PresentEnvironment { need_offering_id: Some("off_aaaaaaaaaa".into()), ..environment(false) });
        let addresses = run.relayed_addresses("offering-a.internal").unwrap();
        assert_eq!(addresses.keys().collect::<Vec<_>>(), ["http"], "neither the UDP one nor the provisioner's");
        assert_eq!((addresses["http"].host.as_str(), addresses["http"].port), ("offering-a.internal", 8080));

        // From the end of the range, so instances have the addresses they had.
        assert_eq!((run.reserve_relay_slot("env_a", 4), run.reserve_relay_slot("env_b", 4)), (Some(true), Some(true)));
        assert_eq!(run.reserve_relay_slot("env_a", 4), Some(false));
        assert_eq!((&run.relay_slots["env_a"], &run.relay_slots["env_b"]), (&3, &2));
        assert_eq!(run.relay_address("env_a").unwrap().to_string(), "10.231.45.5");
        assert_eq!(run.free_slot(Some(4)), Some(1));
        run.instances.push(InstanceRun { slot: 1, ..instance("second", 400, Some(500)) });
        assert_eq!((run.free_slot(Some(4)), run.reserve_relay_slot("env_c", 4)), (None, None));
        run.instances.clear();
        run.instances.push(InstanceRun { slot: 1, ..instance("second", 400, Some(500)) });
        assert_eq!(run.reserve_relay_slot("env_c", 4), None, "the first is kept for one that writes alone");
    }

    #[test]
    fn on_loopback_an_offering_s_addresses_are_its_instance_s_ports_and_those_kept_between_two_that_write_alone() {
        let mut run = Run { subnet: None, ..providing(true) };
        assert_eq!(run.loopback_addresses(), None, "no instance was given any yet");
        let id = run.serving.as_ref().unwrap().deployment.id.clone();
        let ports = |http: u16| InstancePorts {
            health: 20000,
            ports: [("http", http), ("feed", 20002), ("api", 20003)].map(|(name, port)| (name.to_owned(), port)).into(),
        };
        run.ports.insert(ports_key(&id, 0), ports(20001));
        let http = |run: &Run| run.loopback_addresses().map(|addresses| (addresses["http"].host.clone(), addresses["http"].port));
        assert_eq!(http(&run), Some(("127.0.0.1".into(), 20001)));
        assert_eq!(run.provisioner(|_| true), Ok(Some("127.0.0.1:20003".parse().unwrap())));
        run.instances.clear();
        run.prune_ports();
        assert_eq!(http(&run), Some(("127.0.0.1".into(), 20001)));
        // A number somebody else took is given up, and claimants are told the other.
        run.instances = vec![instance("next", 600, Some(700))];
        run.ports.insert(ports_key(&id, 0), ports(20009));
        assert_eq!(http(&run), Some(("127.0.0.1".into(), 20009)));
    }

    #[test]
    fn a_planned_stop_holds_until_the_next_one_was_reached_for_the_window_or_the_hold_passed() {
        let mut run = serving(true);
        assert_eq!(noted(&mut run, 1000, 1000, 0), (false, None));
        // Recorded before the stop: it listens still, and holds already.
        run.unanswered_since = Some(1000);
        assert_eq!(noted(&mut run, 1100, 1100, 0), (false, Some(1000 + HOLD)));
        run.instances = vec![instance("new", 1200, None)];
        assert_eq!(noted(&mut run, 1300, 1300, 0), (false, Some(1000 + HOLD)));
        assert_eq!(noted(&mut run, 1000 + HOLD, 1000 + HOLD, 0).1, None);
        // Healthy at 1400, where slot 0 led all along: held for the window after.
        run.instances = vec![instance("new", 1200, Some(1400))];
        assert_eq!(noted(&mut run, 1500, 1500, 0), (false, Some(2500)));
        assert_eq!(noted(&mut run, 2500, 2500, 0), (true, None));
        assert_eq!(run.unanswered_since, None);
    }

    #[test]
    fn the_last_instance_that_ended_holds_from_its_end_until_it_was_reached_for_the_window() {
        let mut run = serving(false);
        run.instances[0].restart_at = Some(1700);
        assert_eq!(noted(&mut run, 700, 800, 100), (true, Some(700 + 30_000)));
        // Started again, and not healthy yet.
        (run.instances[0].restart_at, run.instances[0].started_at) = (None, Some(1700));
        assert_eq!(noted(&mut run, 1800, 1800, 100), (false, Some(700 + 30_000)));
        // Healthy, and led to before it ended, as the last of all is: held until the window passed.
        run.instances[0].ready_at = Some(1900);
        assert_eq!(noted(&mut run, 1900, 1900, 100), (false, Some(3000)));
        assert_eq!(noted(&mut run, 3000, 3000, 100), (true, None));
    }

    #[test]
    fn one_that_listens_and_is_never_led_to_holds_no_longer_than_its_hold() {
        let mut run = serving(false);
        run.instances[0].restart_at = Some(1700);
        noted(&mut run, 700, 800, 100);
        (run.instances[0].restart_at, run.instances[0].started_at, run.instances[0].ready_at) =
            (None, Some(1700), Some(1900));
        let present = environment(false);
        let never = |_, _| None;
        assert_eq!(run.holding_until(&present, 2000, run.reached(700, never), WINDOW), Some(700 + 30_000));
        assert!(run.note_unanswered(700 + 30_000, 700 + 30_000, run.reached(700, never), WINDOW, run.hold(&present)));
        assert_eq!(run.unanswered_since, None);
    }

    #[test]
    fn a_receiver_holds_from_its_final_round_until_it_was_reached_for_the_window_whatever_its_item_says_after() {
        let present = environment(false);
        let mut run = Run {
            subnet: Some(subnet()),
            service_ports: [("http".to_owned(), 8080)].into(),
            rolling: Some(Version { deployment: deployment(false), since: 0 }),
            ..Run::default()
        };
        let reached = |run: &Run| run.reached(0, led_since(2000));
        assert!(run.note_receiving(true, 1000, reached(&run), WINDOW));
        assert!(run.holding_received(&present, true, 1000, reached(&run), WINDOW));
        // Healthy at 1500, led to from 2000; it serves, and its item names the copy no more.
        run.instances = vec![instance("new", 1200, Some(1500))];
        run.switch(1600);
        assert_eq!(reached(&run), Some(2000));
        assert!(!run.note_receiving(false, 2500, reached(&run), WINDOW));
        assert!(run.holding_received(&present, false, 2500, reached(&run), WINDOW), "held for the window");
        assert!(!run.holding_received(&environment(true), false, 2500, reached(&run), WINDOW));
        assert!(run.note_receiving(false, 3100, reached(&run), WINDOW));
        assert!(!run.holding_received(&present, false, 3100, reached(&run), WINDOW));
    }

    #[test]
    fn a_held_request_reaches_an_instance_once_its_endpoint_leads_there_and_it_is_healthy() {
        // Writing alone, slot 0 was led to from the first version on: it is reached as it becomes healthy.
        let mut alone = serving(true);
        alone.instances = vec![instance("new", 1200, Some(1400))];
        assert_eq!(alone.reached(1000, led_since(0)), Some(1400));
        // An instance healthy before its unanswered stretch began reaches nothing held since.
        assert_eq!(alone.reached(1500, led_since(0)), None);
        // Of several, each port is reached at the soonest instance its address leads to, each at the later of when
        // it was led to and when it became healthy.
        let mut several = serving(false);
        several.instances = vec![instance("one", 1000, Some(1400)), instance("two", 1000, Some(1600))];
        several.instances[1].slot = 1;
        let (one, two) = (subnet().slot(0).unwrap(), subnet().slot(1).unwrap());
        let led = move |_, endpoint: SocketAddrV4| match *endpoint.ip() {
            ip if ip == one => Some(2000),
            ip if ip == two => Some(1700),
            _ => None,
        };
        assert_eq!(several.reached(1000, led), Some(1700));
        assert_eq!(several.reached(1000, |_, _| None), None, "led nowhere, nothing is reached");
        // Every routed port leads to one, or none is reached.
        several.service_ports.insert("admin".to_owned(), 9090);
        several.serving.as_mut().unwrap().deployment.ports.push(ApplicationPort {
            name: "admin".into(),
            port: 9090,
            protocol: PortProtocol::Tcp,
        });
        let http_only = move |port, endpoint| (port == 8080).then(|| led(port, endpoint)).flatten();
        assert_eq!(several.reached(1000, http_only), None);
        assert_eq!(several.reached(1000, led), Some(1700));
    }

    #[test]
    fn a_record_of_an_agent_that_scaled_nothing_to_zero_reads_and_is_of_what_is_awake() {
        let before = serde_json::to_value(serving(false)).unwrap();
        assert!(before.get("asleep").is_none() && before.get("waking").is_none());
        assert!(before.get("activatorPorts").is_none());
        let read: Run = serde_json::from_value(before).unwrap();
        assert_eq!((read.asleep, read.waking, read.activator_ports), (None, None, BTreeMap::new()));
        let failure = crate::driver::outcome(telorun_deploy_protocol::OutcomeCode::RolloutFailed, "It ended.", None);
        let asleep = Run { asleep: Some(Asleep { failure: Some(failure) }), ..serving(false) };
        assert_eq!(serde_json::from_value::<Run>(serde_json::to_value(&asleep).unwrap()).unwrap(), asleep);
        let waking = Run { waking: Some(Waking { since: 1700, failure: None }), ..serving(false) };
        assert_eq!(serde_json::from_value::<Run>(serde_json::to_value(&waking).unwrap()).unwrap(), waking);
    }

    #[test]
    fn a_first_version_that_writes_alone_is_led_to_before_it_listens() {
        let subnet = subnet();
        let rolling = Run {
            subnet: Some(subnet),
            service_ports: [("http".to_owned(), 8080)].into(),
            rolling: Some(Version { deployment: deployment(true), since: 0 }),
            ..Run::default()
        };
        let led = |run: &Run| run.service(&environment(false), |_| true).unwrap().ports[&8080].clone();
        assert_eq!(led(&rolling), [SocketAddrV4::new(subnet.slot(0).unwrap(), 8080)]);
        // One of several replicas is led to once it is ready.
        let shared = Run { rolling: Some(Version { deployment: deployment(false), since: 0 }), ..rolling };
        assert_eq!(led(&shared), Vec::new());
    }

    #[test]
    fn what_is_suspended_or_never_served_holds_nothing() {
        let mut run = serving(true);
        run.unanswered_since = Some(1000);
        assert_eq!(run.holding_until(&environment(true), 1100, None, WINDOW), None);
        let mut never = Run { serving: None, instances: Vec::new(), unanswered_since: None, ..run };
        assert_eq!(noted(&mut never, 1100, 1100, 0), (false, None));
        assert_eq!(never.unanswered_since, None);
    }
}
