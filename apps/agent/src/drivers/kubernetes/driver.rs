//! The kubernetes driver: the `Driver` port over a cluster, in a pod of it. It keeps its ledger in the store of
//! `<prefix>-state` the agent's own state is kept in, applies each environment's objects where they drifted
//! (`environments.rs`), keeps closures in the closure store, prepares versions in Jobs, reads output from the pod
//! log API, and schedules nothing while the cluster's network does not enforce NetworkPolicy. It holds rights inside
//! a namespace only where it bound its namespace role (`bindings.rs`), and its replacement moves its own Deployment
//! to the next release (`replacement.rs`). No Node twin.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::ops::RangeInclusive;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map};
use telo_agent_protocol::{
    wakeable_ports, ApplicationContract, ClosureReference, PresentEnvironment,
    Allocated, Capability, CapabilityStatus, CheckResult, CheckStatus, DesiredEnvironment, DriverFacts, EngineFacts,
    DesiredVolume, Facts, InstanceCapacity, RouteAddress, MachineFacts, Platform, PresentPreparation, PreparedVersion,
    Redactor, Runtime, RuntimeArtifact, SealedFor, StorageGuarantee, StorageOffering, StoragePerformance, VolumeAccess,
    VolumeState,
};
use telorun_deploy_protocol::OutcomeCode;
use telorun_http_transport::{EgressPolicy, HttpClient};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Mutex, Notify};
use tokio::task::{spawn_local, JoinSet};

use super::api::{Cluster, Endpoint, Resource};
use super::apply::{own, Applier, Watching};
use super::bindings::{self, Bindings};
use super::checks;
use super::closure_objects::{
    closure_store_objects, fresh_key, remove_closure_store, store_key, AgentPlace, SCOPE as CLOSURES_SCOPE,
};
use super::closure_store::ClosureStore;
use super::cluster_relay::{self, Admission};
use super::edge::{ask_edge, AskEdge, ClusterEdge};
use super::environments::{ClusterEnvironment, ClusterRun};
use super::namespace_access::{self, access_need, AccessNeed};
use super::nodes::{self, Nodes};
use super::objects::{copied_secrets, CopiedSecret, CLAIM_OFFERING};
use super::offerings::ActivatedPort;
use super::places::Place;
use super::pod_output;
use super::preparation::{relay_address, upload, Bounds, Preparer, RelayAddress};
use super::replacement::ClusterReplacement;
use super::routing::{self, Layer, EDGE_TLS_SECRET};
use super::settings::{Settings, OWN_IMAGE_VARIABLE};
use super::stage_namespaces::Places;
use super::state;
use super::stored_closures::StoredClosures;
use super::session_objects::SESSION_ROLE;
use super::router::{ClusterRouter, ROUTER_CONTROL_PORT};
use super::sessions::{ClusterSessions, SessionWatch};
use super::volume_copies::{CopyShown, CopyTask};
use super::watches::WatchConnections;
use super::MACHINE_LABEL;
use crate::bounds::{
    IDLE_LOOKS,
    NETWORK_CHECK_AGAIN, PREPARATION_CPU_MILLICORES, PREPARATION_MEMORY_MIB, PREPARATION_WITHIN, RECONCILE,
};
use crate::config::{Config, SessionSettings};
use crate::driver::{
    outcome, Context, Driver, EnvironmentView, Faults, ForwardView, OfferingView, Offerings, Opened, Output, OutputRequest,
    PreparationFailure, Prepared, Registration, Replaced, Session, Surroundings, VolumeView,
};
use crate::error::Refusal;
use crate::holdings::{Changed, Holdings};
use crate::ledger::{contract_id, read_document, write_document, Kind, Ledger};
use crate::machine::admission::{self, Room};
use crate::machine::ports::{self, Ports};
use crate::machine::preparing::{read_build, read_end};
use crate::relay::Onward;
use crate::machine::router::RouterProgram;
use crate::machine::run::{network_ports, NetworkPorts};
use crate::scale_to_zero::activator::Activator;
use crate::scale_to_zero::callers::Callers;
use crate::scale_to_zero::{in_force, Timing};
use crate::sessions::routes::{SessionRouter, WithShares};
use crate::sessions::Sessions;
use crate::Work;

pub const REGISTRATION: Registration = Registration {
    name: "kubernetes",
    probe: |replaced| Box::pin(probe(replaced)),
    open: |surroundings| Box::pin(open(surroundings)),
};

const REQUIREMENTS: [&str; 4] = [
    "Kubernetes 1.30 or newer, with Linux nodes.",
    "A network that enforces NetworkPolicy.",
    "An Ingress controller, or Gateway API with a Gateway routes may attach to, for public addresses.",
    "A StorageClass for the closure store.",
];

/// Why no need is given a port of the machine here.
pub const MACHINE_PORTS_UNAVAILABLE: &str = "A cluster answers hosts only: give the target a base domain.";

/// Whether the cluster's network was shown to enforce NetworkPolicy: nothing is scheduled until it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Unknown,
    Passed(String),
    Failed(String),
}

/// Where a volume's claim is, and why it cannot be had, as its environment's task last read its item.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeStanding {
    /// `None` while it is not decided.
    pub at: Option<ClaimAt>,
    pub refused: Option<telo_agent_protocol::Outcome>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaimAt {
    pub namespace: String,
    pub name: String,
}

/// What the cluster is to the driver, read as it opens.
pub struct Parts {
    pub cluster: Rc<Cluster>,
    /// `instances.architecture` filled in with the agent's own where it is left out.
    pub settings: Settings,
    pub machine: String,
    /// The namespace the agent's pod runs in.
    pub own_namespace: String,
    pub layer: Layer,
    pub ledger: Rc<dyn Ledger>,
    pub store: Rc<ClosureStore>,
    /// The store's key, as its Secret holds it or as it is to.
    pub key: Vec<u8>,
    pub relay: RelayAddress,
    /// Where the relay listens, bound by whoever opens it; bound at `relay.target_port` where it is not.
    pub relay_listener: Option<TcpListener>,
    pub config: Rc<Config>,
    /// The API server's `gitVersion`.
    pub version: String,
    /// The agent's RoleBinding in each namespace it makes.
    pub bindings: Rc<Bindings>,
    /// Where a test says the agent dies.
    pub faults: Faults,
    /// How an edge is asked who this agent is to it.
    pub ask_edge: AskEdge,
    /// The agent's state directory, where what the control plane says of the authority its clients pin is kept.
    pub state: Option<std::path::PathBuf>,
    /// The agent's own pod (`HOSTNAME`), which the relay's EndpointSlice it writes leads to; `None` leads it nowhere.
    pub pod: Option<String>,
    /// The session router this agent carries, which its router pods run; `None` for a build that carries none.
    pub router: Option<RouterProgram>,
    /// Where each router pod is controlled.
    pub router_control_port: u16,
    /// When an environment that scales to zero is stopped.
    pub scale_to_zero: Timing,
}

/// What the driver reads of a version's contract.
pub(super) struct Declared {
    /// The ports whose connections start it.
    pub wakeable: Vec<String>,
    pub network_ports: NetworkPorts,
    /// The ports not routed as `http`, by name, each with its protocol's word.
    pub protocols: BTreeMap<String, String>,
    pub access: Option<AccessNeed>,
}

/// The pull and TLS Secrets of the agent's namespace, as each namespace that runs its images is given them.
#[derive(Default)]
struct Copies {
    /// An application's: what pulls the runtime and the agent's image, and the Ingress's certificate.
    applications: Vec<CopiedSecret>,
    /// `<prefix>-closures`': what pulls both images.
    closures: Vec<CopiedSecret>,
}

pub struct Kubernetes {
    pub(super) cluster: Rc<Cluster>,
    pub(super) settings: Settings,
    pub(super) machine: String,
    pub(super) own_namespace: String,
    pub(super) layer: Layer,
    ledger: Rc<dyn Ledger>,
    pub(super) closures: Rc<StoredClosures>,
    key: Vec<u8>,
    pub(super) relay: RelayAddress,
    relay_listener: RefCell<Option<TcpListener>>,
    pub(super) config: Rc<Config>,
    version: String,
    pub(super) applier: Rc<Applier>,
    pub(super) watches: Rc<WatchConnections>,
    pub(super) bindings: Rc<Bindings>,
    /// The namespaces read as this install's, which are not read again.
    own_namespaces: RefCell<BTreeSet<String>>,
    watching: RefCell<Option<Watching>>,
    pub(super) context: OnceCell<Context>,
    preparer: OnceCell<Preparer>,
    pub(super) relay_admission: Arc<Admission>,
    environments: RefCell<BTreeMap<String, Rc<ClusterEnvironment>>>,
    /// Where each app is, and the namespaces its stage's share (`stage_namespaces.rs`).
    pub(super) places: Places,
    /// A task per volume whose copy is tended, and what each copy shows of its volume.
    pub(super) copy_tasks: RefCell<BTreeMap<String, CopyTask>>,
    pub(super) copy_shown: RefCell<BTreeMap<String, CopyShown>>,
    pub(super) faults: Faults,
    /// Each volume's standing by its id, with the environment it is of.
    volumes: RefCell<BTreeMap<String, (String, VolumeStanding)>>,
    gate: RefCell<Gate>,
    /// Notified whenever the gate is decided anew.
    gate_changed: Notify,
    /// One network check at a time: its namespaces are the same each time.
    network_turn: Mutex<()>,
    pub(super) admission: RefCell<admission::Admission>,
    nodes: Cell<Option<Nodes>>,
    copies: RefCell<Copies>,
    tend: Notify,
    pub(super) edge: ClusterEdge,
    /// The sessions, each a namespace of its own (`sessions.rs`).
    pub(super) sessions: Rc<Sessions>,
    /// The session router's pods (`router.rs`), and the table they are handed: the sessions' and the shares' hosts.
    pub(super) router: Rc<ClusterRouter>,
    pub(super) shares: Rc<WithShares>,
    /// The watch of each session's pods there is.
    pub(super) session_watches: RefCell<BTreeMap<String, Rc<SessionWatch>>>,
    /// The ports each session's slots' runs listen on for a host, as its last step said.
    pub(super) session_ports: RefCell<BTreeMap<String, super::session_objects::SessionPorts>>,
    /// The machine's `sessions` settings in force.
    pub(super) session_settings: RefCell<Option<SessionSettings>>,
    /// Each session's container engine while it is served (`session_containers.rs`).
    pub(super) session_engines: super::session_containers::ClusterEngines,
    /// Whether the control plane's clients pin an authority of its own, as the agent's state says.
    pub(super) pins_authority: Cell<bool>,
    /// The listeners of the layer's Gateway, as the tend read them last; `None` on another layer and before.
    pub(super) gateway_listeners: RefCell<Option<Result<Vec<routing::Listener>, String>>>,
    state: Option<std::path::PathBuf>,
    pod: Option<String>,
    own_address: OnceCell<IpAddr>,
    /// What holds the connections of environments that sleep, and which port of the agent's pod is whose.
    pub(super) activator: Activator,
    pub(super) activator_ports: RefCell<Ports>,
    /// The same of the ports only an offering's claimants reach.
    pub(super) claimant_ports: RefCell<Ports>,
    /// The uid of the relay Service, as read last.
    relay_uid: RefCell<Option<String>>,
    pub(super) scale_to_zero: Timing,
    /// What a version's contract says, by its closure's digest, of every closure asked about.
    declared: RefCell<BTreeMap<String, Rc<Declared>>>,
    /// The agent's own calls of the environments' provisioners.
    pub(super) callers: Rc<Callers>,
    /// How each environment that has a provisioner stands, and who is told when that is another.
    pub(super) offered: RefCell<BTreeMap<String, OfferingView>>,
    pub(super) offered_changed: RefCell<Option<Rc<dyn Fn(&str)>>>,
    /// Whether the account may give applications rights in their namespaces; false until it was asked.
    pub(super) grants_access: Cell<bool>,
    /// The projects given them, as the environments were woken for last.
    access_projects_seen: RefCell<BTreeSet<String>>,
    /// The ports the API server is reached at, as read last; empty before that.
    pub(super) api_server: RefCell<BTreeSet<u16>>,
    /// What asks the sidecars of the instances.
    pub(super) http: HttpClient,
    me: Weak<Kubernetes>,
}

/// The architecture this program runs on, as a node's `kubernetes.io/arch` says it.
fn own_architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        other => other,
    }
}

/// What `enroll` lists: the cluster this pod runs in, or why there is none.
async fn probe(_: Replaced) -> Result<String, String> {
    let endpoint = Endpoint::in_cluster().map_err(|_| "not running in a pod of a Kubernetes cluster".to_owned())?;
    let said = Cluster::new(endpoint).get("/version").await;
    let said = said.map_err(|error| format!("the cluster's API server cannot be asked: {}", error.why()))?;
    Ok(format!("Kubernetes {}", said["gitVersion"].as_str().unwrap_or("of an unknown version")))
}

async fn open(surroundings: Surroundings) -> Result<Opened, Refusal> {
    let Surroundings { machine, config, state: directory, replaced, .. } = surroundings;
    let mut settings = Settings::of(&config).map_err(Refusal::other)?;
    settings.own_image = std::env::var(OWN_IMAGE_VARIABLE).ok().filter(|image| !image.trim().is_empty());
    let endpoint = Endpoint::in_cluster().map_err(Refusal::other)?;
    let own_namespace = Endpoint::own_namespace().map_err(Refusal::other)?;
    let held = state::held(&settings.state_namespace()).ok_or_else(|| {
        Refusal::other(format!(
            "{} is the ledger of the agent that holds its Lease, and this program holds none",
            settings.state_namespace()
        ))
    })?;
    let ledger = crate::agent_state::StateStore::ledger(&*held).await?;
    let cluster = Rc::new(Cluster::new(endpoint));
    let mut parts = Parts::read(cluster, settings, &machine, &own_namespace, Rc::clone(&ledger), config).await?;
    parts.state = Some(directory);
    parts.scale_to_zero = replaced.scale_to_zero.unwrap_or_default();
    let pod = std::env::var("HOSTNAME").ok().filter(|name| !name.is_empty());
    let pod = pod.ok_or_else(|| Refusal::other("HOSTNAME names no pod: the agent finds its own Deployment by its pod"))?;
    parts.pod = Some(pod.clone());
    let replacement = ClusterReplacement::new(Rc::clone(&parts.cluster), &own_namespace, &pod, parts.settings.agent_image().unwrap_or_default());
    Ok(Opened { driver: Kubernetes::new(parts), ledger, replacement: Some(Rc::new(replacement)) })
}

impl Parts {
    /// What the cluster is: its version, the routing layer, the store's key and the relay Service. Refuses what the
    /// driver cannot run without.
    pub async fn read(
        cluster: Rc<Cluster>,
        mut settings: Settings,
        machine: &str,
        own_namespace: &str,
        ledger: Rc<dyn Ledger>,
        config: Rc<Config>,
    ) -> Result<Self, Refusal> {
        settings.required().map_err(Refusal::other)?;
        let service = settings.relay_service.clone().unwrap_or_default();
        settings.instances.architecture.get_or_insert_with(|| own_architecture().to_owned());
        let said = cluster.get("/version").await;
        let said = said.map_err(|error| Refusal::other(format!("the cluster's API server cannot be asked: {}", error.why())))?;
        let version = said["gitVersion"].as_str().unwrap_or_default().to_owned();
        let support = routing::detect(&cluster).await;
        let layer = routing::resolve(&settings, &support, own_namespace).map_err(Refusal::other)?;
        let subject = bindings::subject(&cluster).await.map_err(Refusal::other)?;
        let role = settings.namespace_role().map_err(Refusal::other)?;
        let owned = settings.clone();
        let bindings = Bindings::new(Rc::clone(&cluster), subject, role, Some(machine), move |namespace| owned.owns(namespace));
        let key = Self::store_key(&cluster, &settings, &bindings)
            .await
            .map_err(|error| Refusal::other(format!("the closure store's key cannot be read: {}", error.why())))?;
        let relay = relay_address(&cluster, own_namespace, &service).await.map_err(Refusal::other)?;
        let store = Rc::new(ClosureStore::in_cluster(&settings, key.clone()));
        Ok(Self {
            cluster,
            settings,
            machine: machine.to_owned(),
            own_namespace: own_namespace.to_owned(),
            layer,
            ledger,
            store,
            key,
            relay,
            relay_listener: None,
            config,
            version,
            bindings,
            faults: Faults::default(),
            ask_edge: ask_edge(),
            state: None,
            pod: None,
            router: RouterProgram::embedded(),
            router_control_port: ROUTER_CONTROL_PORT,
            scale_to_zero: Timing::default(),
        })
    }
}

impl Parts {
    /// The closure store's key, read where its namespace is there — bound first, as the agent is nowhere else —
    /// and a new one where it is not.
    async fn store_key(cluster: &Cluster, settings: &Settings, bindings: &Bindings) -> Result<Vec<u8>, super::api::ApiError> {
        let namespace = settings.closures_namespace();
        match cluster.read(&Resource::namespaces(), None, &namespace).await? {
            Some(there) => {
                if let Some(why) = settings.foreign(&there) {
                    return Err(super::api::ApiError::Unavailable(why));
                }
                bindings.ensure(&namespace).await?;
                store_key(cluster, settings).await
            }
            None => fresh_key(),
        }
    }
}

impl Kubernetes {
    pub fn new(parts: Parts) -> Rc<Self> {
        let watches = WatchConnections::new(&parts.cluster);
        let cluster_kinds = vec![Resource::namespaces()];
        let applier =
            Applier::new(Rc::clone(&parts.cluster), &parts.machine, Rc::clone(&watches), Rc::clone(&parts.bindings), cluster_kinds);
        // The policies that admit an offering's claimants to the activator are kept beside the relay Service.
        applier.keep_in_given(&parts.own_namespace);
        let ports_of = |range: &Option<RangeInclusive<u16>>| RefCell::new(range.clone().map(Ports::within).unwrap_or_default());
        let activator_ports = ports_of(&parts.settings.activator_port_range);
        let claimant_ports = ports_of(&parts.settings.claimant_port_range);
        let router = ClusterRouter::new(parts.router, parts.faults.clone(), parts.router_control_port);
        let shares = WithShares::new(Rc::clone(&router) as Rc<dyn SessionRouter>);
        Rc::new_cyclic(|me| Self {
            applier,
            watches,
            bindings: parts.bindings,
            own_namespaces: RefCell::default(),
            cluster: parts.cluster,
            settings: parts.settings,
            machine: parts.machine,
            own_namespace: parts.own_namespace,
            layer: parts.layer,
            ledger: parts.ledger,
            closures: StoredClosures::new(parts.store),
            key: parts.key,
            relay: parts.relay,
            relay_listener: RefCell::new(parts.relay_listener),
            config: Rc::clone(&parts.config),
            version: parts.version,
            watching: RefCell::default(),
            context: OnceCell::new(),
            preparer: OnceCell::new(),
            relay_admission: Arc::default(),
            environments: RefCell::default(),
            places: Places::default(),
            copy_tasks: RefCell::default(),
            copy_shown: RefCell::default(),
            faults: parts.faults,
            volumes: RefCell::default(),
            gate: RefCell::new(Gate::Unknown),
            gate_changed: Notify::new(),
            network_turn: Mutex::new(()),
            admission: RefCell::default(),
            nodes: Cell::new(None),
            copies: RefCell::default(),
            tend: Notify::new(),
            edge: ClusterEdge::new(parts.ask_edge),
            sessions: Sessions::new(Rc::new(ClusterSessions(Weak::clone(me))), Rc::clone(&shares) as Rc<dyn SessionRouter>),
            router,
            shares,
            session_watches: RefCell::default(),
            session_ports: RefCell::default(),
            session_settings: RefCell::new(parts.config.sessions.clone()),
            session_engines: super::session_containers::ClusterEngines::default(),
            pins_authority: Cell::new(false),
            gateway_listeners: RefCell::default(),
            state: parts.state,
            pod: parts.pod,
            own_address: OnceCell::new(),
            activator: Activator::new({
                let me = Weak::clone(me);
                move |id| me.upgrade().iter().for_each(|me: &Rc<Self>| me.wake([id]))
            }),
            callers: Callers::new({
                let me = Weak::clone(me);
                move |id| me.upgrade().iter().for_each(|me: &Rc<Self>| me.wake([id]))
            }),
            offered: RefCell::default(),
            offered_changed: RefCell::default(),
            grants_access: Cell::new(false),
            access_projects_seen: RefCell::default(),
            api_server: RefCell::default(),
            activator_ports,
            claimant_ports,
            relay_uid: RefCell::default(),
            scale_to_zero: parts.scale_to_zero,
            declared: RefCell::default(),
            http: HttpClient::tcp(None, EgressPolicy::open()),
            me: Weak::clone(me),
        })
    }

    fn context(&self) -> Result<&Context, String> {
        self.context.get().ok_or_else(|| "the agent is nobody's yet".to_owned())
    }

    /// Hands the router every present share's hosts the ledger holds, beside the sessions', and has the edge reach
    /// each share's relay.
    fn route_shares(&self) {
        let (Some(me), Ok(holdings)) = (self.me.upgrade(), self.holdings()) else { return };
        spawn_local(async move {
            if let Err(why) = me.shares.take(&holdings).await {
                tracing::error!(why, "the shares' hosts cannot be read from the ledger");
            }
            me.edge.woken();
        });
    }

    pub(super) fn me(&self) -> Option<Rc<Self>> {
        self.me.upgrade()
    }

    pub(super) fn holdings(&self) -> Result<Rc<Holdings>, String> {
        Ok(Rc::clone(&self.context()?.holdings))
    }

    pub(super) fn session(&self) -> Result<Rc<Session>, String> {
        Ok(Rc::clone(&self.context()?.session))
    }

    pub(super) fn changed(&self) {
        if let Some(context) = self.context.get() {
            context.changed.notify_one();
        }
    }

    /// The host the control plane minted for the target, as the desired state read last says.
    pub(super) fn edge_host(&self) -> Option<String> {
        self.context.get()?.edge_host.borrow().clone()
    }

    /// The addresses of an environment's routes whose own route object is programmed.
    pub(super) fn own_routed(&self, id: &str) -> Vec<telo_agent_protocol::RouteAddress> {
        self.environments.borrow().get(id).map(|environment| environment.own_routed()).unwrap_or_default()
    }

    pub(super) fn gate(&self) -> Gate {
        self.gate.borrow().clone()
    }

    /// Where the agent's pod is reached by its Jobs' pods.
    pub(super) fn agent_place(&self) -> AgentPlace<'_> {
        AgentPlace { namespace: &self.own_namespace, relay_port: self.relay.target_port, install: &self.settings.install }
    }

    pub(super) fn agent_image(&self) -> &str {
        self.settings.agent_image().unwrap_or_default()
    }

    /// What a namespace of environments keeps, each kind watched there.
    pub(super) fn application_kinds(&self) -> Vec<Resource> {
        let mut kinds = vec![
            Resource::secrets(),
            Resource::services(),
            Resource::deployments(),
            Resource::stateful_sets(),
            Resource::network_policies(),
            Resource::persistent_volume_claims(),
        ];
        match &self.layer {
            Layer::Ingress { .. } => kinds.push(Resource::ingresses()),
            Layer::Gateway { version, .. } => kinds.push(Resource::http_routes(version)),
            Layer::None => {}
        }
        if self.activates() {
            // A chart from before it gives no right to them.
            kinds.push(Resource::endpoint_slices());
        }
        if self.grants_access() {
            kinds.extend([Resource::service_accounts(), Resource::roles(), Resource::role_bindings()]);
        }
        kinds
    }

    pub(super) fn architecture(&self) -> &str {
        self.settings.instances.architecture.as_deref().unwrap_or_else(|| own_architecture())
    }

    /// The runtime image a node pulls, by digest: from `runtimeImage.repository` where it is named, else from the
    /// release's own repository.
    pub(super) fn runtime_image(&self, runtime: &Runtime) -> Option<String> {
        runtime.artifacts.iter().find_map(|artifact| match artifact {
            RuntimeArtifact::Image(image) => {
                let repository = match &self.settings.runtime_image.repository {
                    Some(repository) => repository.clone(),
                    None => repository_of(&image.reference).to_owned(),
                };
                Some(format!("{repository}@{}", image.digest))
            }
            _ => None,
        })
    }

    pub(super) fn copied_into_applications(&self) -> Vec<CopiedSecret> {
        self.copies.borrow().applications.clone()
    }

    /// The Secrets that pull the agent's and the runtime's images, as a namespace running both is given them.
    pub(super) fn copied_pull_secrets(&self) -> Vec<CopiedSecret> {
        self.copies.borrow().closures.clone()
    }

    /// The target's default base domain, as the desired state read last says.
    pub(super) fn base_domain(&self) -> Option<String> {
        self.context.get()?.session_base_domain.borrow().clone()
    }

    /// Whether an environment routes `host` itself.
    pub(super) fn environment_routes(&self, host: &str) -> bool {
        self.environments.borrow().values().filter_map(|environment| environment.view()).any(|view| {
            view.routes.iter().any(|route| matches!(&route.at, RouteAddress::Host(at) if at.host == host))
        })
    }

    /// Reads again whether the control plane's clients pin an authority of its own.
    async fn read_pins(&self) {
        let Some(state) = self.state.clone() else { return };
        let pins = crate::files::blocking(move || Ok(crate::machine::caddy::authority::pins(&state))).await.unwrap_or(false);
        if self.pins_authority.replace(pins) != pins {
            self.changed();
        }
    }

    /// What there is to give: the nodes', within the configuration's limits and the target's settings; `None`
    /// before the nodes were read.
    pub(super) fn room(&self) -> Option<Room> {
        let nodes = self.nodes.get()?;
        let limits = self.config.limits.as_ref();
        let instance = limits.and_then(|limits| limits.instance.as_ref());
        let least = |of: u64, within: [Option<u64>; 2]| within.into_iter().flatten().fold(of, u64::min);
        Some(Room {
            memory_mib: least(nodes.memory_mib, [limits.and_then(|limits| limits.memory_mib), self.setting(&["memoryMiB"])]),
            cpu_millicores: least(
                nodes.largest_cpu_millicores,
                [instance.and_then(|of| of.cpu_millicores), self.setting(&["instance", "cpuMillicores"])],
            ),
            whole_memory_mib: nodes.memory_mib,
            whole_cpu_millicores: nodes.largest_cpu_millicores,
        })
    }

    /// A number of the target's settings, at `path`.
    fn setting(&self, path: &[&str]) -> Option<u64> {
        let settings = self.context.get()?.settings.borrow();
        let mut value = settings.as_ref()?.values.get(*path.first()?)?;
        for member in &path[1..] {
            value = value.get(member)?;
        }
        value.as_u64()
    }

    /// How the volumes of an environment stand, as its task read them; one it no longer names is forgotten.
    pub(super) fn stand(&self, environment: &str, standings: BTreeMap<String, VolumeStanding>) {
        let mut volumes = self.volumes.borrow_mut();
        let before: BTreeMap<String, VolumeStanding> = volumes
            .iter()
            .filter(|(_, (of, _))| of == environment)
            .map(|(id, (_, standing))| (id.clone(), standing.clone()))
            .collect();
        if before == standings {
            return;
        }
        volumes.retain(|_, (of, _)| of != environment);
        volumes.extend(standings.into_iter().map(|(id, standing)| (id, (environment.to_owned(), standing))));
        drop(volumes);
        self.changed();
    }

    /// The task of the environment each present volume is of, so its claim is made.
    fn spawn_for_volumes(&self, ids: &[String]) {
        let Some(me) = self.me.upgrade() else { return };
        let ids = ids.to_vec();
        spawn_local(async move {
            let Ok(holdings) = me.holdings() else { return };
            for id in ids {
                match holdings.volume(&id).await {
                    Ok(Some(DesiredVolume::Present(volume))) => me.spawn(&volume.environment_id),
                    Ok(_) => {}
                    Err(error) => tracing::warn!(volume = id, why = %error, "a volume's item cannot be read"),
                }
            }
        });
    }

    /// The environment is gone with everything of it.
    pub(super) fn gone(&self, id: &str) {
        self.environments.borrow_mut().remove(id);
        self.changed();
    }

    fn spawn(&self, id: &str) {
        let Some(me) = self.me.upgrade() else { return };
        let mut environments = self.environments.borrow_mut();
        if let Some(environment) = environments.get(id) {
            environment.asked();
            return;
        }
        let environment = ClusterEnvironment::new(id, me);
        environments.insert(id.to_owned(), Rc::clone(&environment));
        spawn_local(environment.run());
    }

    /// Has the tasks of these environments look again.
    pub(super) fn wake(&self, ids: impl IntoIterator<Item = impl AsRef<str>>) {
        let environments = self.environments.borrow();
        ids.into_iter().filter_map(|id| environments.get(id.as_ref())).for_each(|environment| environment.woken());
    }

    /// Whether an offering's environment here admits a claimant ([`ClusterEnvironment::admits`]).
    pub(super) fn admits(&self, offering: &str, claimant: &str) -> bool {
        self.environments.borrow().get(offering).is_some_and(|environment| environment.admits(claimant))
    }

    fn wake_all(&self) {
        for environment in self.environments.borrow().values() {
            environment.woken();
        }
    }

    /// Every environment's task looks again: a volume it mounts may have been received.
    pub(super) fn wake_environments(&self) {
        self.wake_all();
    }

    /// Why `namespace`, where it is there, is another install's (or no install's) though it is named as this one's.
    /// Read until it is known to be this install's: the policy forbids relabelling, so that stays.
    pub(super) async fn another_installs(&self, namespace: &str) -> Result<Option<String>, super::api::ApiError> {
        if self.own_namespaces.borrow().contains(namespace) {
            return Ok(None);
        }
        let there = self.cluster.read(&Resource::namespaces(), None, namespace).await?;
        let Some(there) = there else { return Ok(None) };
        let why = self.settings.foreign(&there);
        if why.is_none() {
            self.own_namespaces.borrow_mut().insert(namespace.to_owned());
        }
        Ok(why)
    }

    /// Where an environment that is present here is; `None` while nothing of it was made and that is not decided.
    pub(super) fn place_of(&self, id: &str) -> Option<Place> {
        self.holdings().ok()?.environments.get(id).filter(|head| head.present)?;
        self.places.get(id)
    }

    /// The pods of an environment, as its task watches them.
    pub(super) fn pods_of(&self, id: &str) -> Vec<serde_json::Value> {
        self.environments.borrow().get(id).map(|environment| environment.pods()).unwrap_or_default()
    }

    /// Reads every environment's record before any of them is worked on, so that no room is given twice.
    async fn resume(&self) -> Result<Vec<String>, Refusal> {
        let failed = |error: crate::ledger::LedgerError| Refusal::other(error.to_string());
        let holdings = self.holdings().map_err(Refusal::other)?;
        let mut ids: BTreeSet<String> = holdings.environments.ids().into_iter().collect();
        ids.extend(self.ledger.ids(Kind::Run).await.map_err(failed)?);
        for id in &ids {
            let run: Option<ClusterRun> = read_document(&*self.ledger, Kind::Run, id).await.map_err(failed)?;
            let Some(run) = run else { continue };
            run.place.iter().for_each(|place| self.places.keep(id, place));
            for port in run.activator_ports.values() {
                let claimants = self.settings.claimant_port_range.as_ref().is_some_and(|range| range.contains(port));
                self.ports_of(!claimants).0.borrow_mut().hold(id, *port);
            }
            if let Some(version) = run.rolling.as_ref().or(run.serving.as_ref()) {
                let claim = run.claim(&version.deployment, None, run.admitted);
                self.admission.borrow_mut().claim(id, claim);
            }
        }
        Ok(ids.into_iter().collect())
    }

    /// Reads the Secrets of the agent's namespace each namespace running its images is given a copy of.
    async fn copy_secrets(&self) -> Result<(), String> {
        let failed = |error: super::api::ApiError| error.why();
        let (cluster, own) = (&self.cluster, self.own_namespace.as_str());
        let both = copied_secrets(cluster, own, &self.settings.pull_secrets(true, true)).await.map_err(failed)?;
        let mut applications = both.clone();
        if let Some(tls) = &self.settings.routing.ingress_tls_secret {
            let read = copied_secrets(&self.cluster, &self.own_namespace, std::slice::from_ref(tls)).await;
            applications.extend(read.map_err(failed)?.into_iter().map(|copied| CopiedSecret { name: EDGE_TLS_SECRET.to_owned(), ..copied }));
        }
        let copies = Copies { applications, closures: both };
        *self.copies.borrow_mut() = copies;
        Ok(())
    }

    /// The name of the agent's own pod; empty where a test gives it none.
    pub(super) fn own_pod(&self) -> &str {
        self.pod.as_deref().unwrap_or_default()
    }

    /// The address of the agent's own pod, of the relay Service's family: one and the same for as long as it runs.
    async fn own_address(&self) -> Result<IpAddr, String> {
        if let Some(address) = self.own_address.get() {
            return Ok(*address);
        }
        let (namespace, pod) = (self.own_namespace.as_str(), self.pod.as_ref().ok_or("the agent's own pod is not known")?);
        let read = self.cluster.read(&Resource::pods(), Some(namespace), pod).await;
        let read = read.map_err(|error| format!("the agent's pod {pod} cannot be read: {}", error.why()))?;
        let own = read.ok_or_else(|| format!("the agent's pod {pod} of {namespace} is not there"))?;
        let listed = own["status"]["podIPs"].as_array().into_iter().flatten().filter_map(|ip| ip["ip"].as_str());
        let addresses: Vec<IpAddr> = listed.chain(own["status"]["podIP"].as_str()).filter_map(|ip| ip.parse().ok()).collect();
        let family = self.relay.address.is_ipv4();
        let address = addresses.into_iter().find(|address| address.is_ipv4() == family).ok_or_else(|| {
            format!("the agent's pod {pod} has no address of the relay Service's family yet")
        })?;
        Ok(*self.own_address.get_or_init(|| address))
    }

    // ---- scale to zero

    /// Whether anything scales to zero here: its chart admits connections to the activator.
    pub(super) fn activates(&self) -> bool {
        self.settings.activator_port_range.is_some()
    }

    /// Whether an environment scales to zero here.
    pub(super) fn scales(&self, environment: &PresentEnvironment) -> bool {
        self.activates() && in_force(&self.config, environment)
    }

    /// What the contract of a closure says. Where the ledger lacks it, it is read from the closure the store holds,
    /// fetched into it where it is not there, and kept again; what cannot be told is tried again.
    pub(super) async fn declared(&self, closure: &ClosureReference) -> Result<Rc<Declared>, String> {
        let digest = &closure.digest;
        if let Some(declared) = self.declared.borrow().get(digest) {
            return Ok(Rc::clone(declared));
        }
        let id = contract_id(digest).ok_or_else(|| "a digest is none".to_owned())?;
        let kept = || read_document::<ApplicationContract>(&*self.ledger, Kind::Contract, &id);
        let contract = match kept().await.map_err(|error| error.to_string())? {
            Some(contract) => contract,
            None => {
                let session = self.session()?;
                let had = self.closures.ensure(&session.control_plane, &*self.ledger, closure).await;
                had.map_err(|error| error.why().to_owned())?;
                let kept = kept().await.map_err(|error| error.to_string())?;
                kept.ok_or_else(|| "the contract of its closure is not kept".to_owned())?
            }
        };
        let declared = Rc::new(Declared {
            wakeable: wakeable_ports(&contract.inputs),
            network_ports: network_ports(&contract.inputs),
            protocols: routing::protocols(&contract.inputs),
            access: access_need(&contract),
        });
        self.declared.borrow_mut().insert(digest.to_owned(), Rc::clone(&declared));
        Ok(declared)
    }

    /// What gives the activator its ports: those of what is routed, or of what only claimants reach. The range, and
    /// the setting that names it.
    fn ports_of(&self, routed: bool) -> (&RefCell<Ports>, Option<&RangeInclusive<u16>>, &'static str) {
        match routed {
            true => (&self.activator_ports, self.settings.activator_port_range.as_ref(), "activatorPortRange"),
            false => (&self.claimant_ports, self.settings.claimant_port_range.as_ref(), "claimantPortRange"),
        }
    }

    /// Gives each of these ports of an environment, where the activator listens for it, its number in the record: the
    /// one it has while that is `free` and of the range the port belongs to, otherwise another. Whether any is another.
    pub(super) fn give_activator_ports(
        &self,
        id: &str,
        run: &mut ClusterRun,
        ports: &BTreeMap<String, ActivatedPort>,
        free: impl Fn(u16) -> bool,
    ) -> Result<bool, String> {
        let mut another = false;
        for routed in [true, false] {
            let names: Vec<String> = ports.iter().filter(|(_, port)| port.routed == routed).map(|(name, _)| name.clone()).collect();
            if names.is_empty() {
                continue;
            }
            let ((given_by, range, setting), (other, ..)) = (self.ports_of(routed), self.ports_of(!routed));
            let range = range.ok_or_else(|| format!("the chart renders no kubernetes.{setting}"))?;
            let mut had = BTreeMap::new();
            for (name, port) in names.iter().filter_map(|name| Some((name, *run.activator_ports.get(name)?))) {
                match range.contains(&port) {
                    true => drop(had.insert(name.clone(), port)),
                    false => other.borrow_mut().release_port(id, port),
                }
            }
            let given = given_by.borrow_mut().keep(id, &had, &names, ports::start_within(range), &free);
            let given = given.ok_or_else(|| format!("no port of kubernetes.{setting} is left for the activator to listen at"))?;
            another |= given != had;
            run.activator_ports.extend(given);
        }
        Ok(another)
    }

    /// Gives back every port the activator was given for an environment.
    pub(super) fn release_activator_ports(&self, id: &str) {
        self.activator_ports.borrow_mut().release(id);
        self.claimant_ports.borrow_mut().release(id);
    }

    /// Has the activator listen for the ports of an environment that a connection starts it by and that are routed or
    /// its claimants', each where the record says it is, for the life of its name; one that something else of the pod
    /// listens at is given up for another, in the record before it is used. Where it listens, by name.
    pub(super) async fn activate(
        &self,
        id: &str,
        environment: &PresentEnvironment,
        run: &mut ClusterRun,
    ) -> Result<BTreeMap<String, SocketAddr>, String> {
        let address = self.own_address().await?;
        let mut missing = run.activated(environment, self.leads_claimants());
        let mut at = self.activator.listens(id);
        at.retain(|name, at| {
            let port = missing.get(name).filter(|_| run.activator_ports.get(name) == Some(&at.port()));
            port.is_some_and(|port| self.ports_of(port.routed).1.is_some_and(|range| range.contains(&at.port())))
        });
        missing.retain(|name, _| !at.contains_key(name));
        let free = |port| std::net::TcpListener::bind((address, port)).is_ok();
        if self.give_activator_ports(id, run, &missing, free)? {
            write_document(&*self.ledger, Kind::Run, id, run).await.map_err(|error| error.to_string())?;
        }
        let given = missing.into_keys().filter_map(|name| Some((run.activator_ports.get(&name).copied()?, name)));
        at.extend(given.map(|(port, name)| (name, SocketAddr::new(address, port))));
        self.activator.listen(id, &at).map_err(|error| format!("the activator cannot listen for it: {error}"))?;
        Ok(at)
    }

    /// Looks, for as long as the agent runs, at which environments nobody uses any more.
    async fn look_for_quiet(self: Rc<Self>) {
        loop {
            tokio::time::sleep(self.scale_to_zero.look_every).await;
            if !matches!(self.gate(), Gate::Passed(_)) {
                continue;
            }
            let environments: Vec<Rc<ClusterEnvironment>> = self.environments.borrow().values().cloned().collect();
            let mut looks = JoinSet::new();
            for environment in environments {
                if looks.len() >= IDLE_LOOKS {
                    looks.join_next().await;
                }
                looks.spawn_local(async move { environment.look().await });
            }
            while looks.join_next().await.is_some() {}
        }
    }

    /// Leads the relay Service to this agent's pod, the one that holds the Lease, through the EndpointSlice it makes and
    /// owns: written where it is absent or differs, so an idle cluster is written nothing.
    async fn keep_relay_endpoint(&self) -> Result<(), String> {
        let Some(pod) = &self.pod else { return Ok(()) };
        let (namespace, slices) = (self.own_namespace.as_str(), Resource::endpoint_slices());
        let address = self.own_address().await?;
        let service = self.settings.relay_service.as_deref().unwrap_or_default();
        let name = cluster_relay::relay_endpoint_name(service, address);
        let there = self.cluster.read(&slices, Some(namespace), &name).await;
        let there = there.map_err(|error| format!("EndpointSlice {name} cannot be read: {}", error.why()))?;
        let uid = self.read_relay_uid().await?;
        let wanted = cluster_relay::relay_endpoint(service, &uid, namespace, pod, address, self.relay.target_port);
        if there.is_some_and(|there| cluster_relay::is_kept(&there, &wanted, address, self.relay.target_port)) {
            return Ok(());
        }
        self.cluster.apply(&slices, &wanted).await.map(drop).map_err(|error| format!("EndpointSlice {name} cannot be written: {}", error.why()))?;
        tracing::info!(pod = %pod, %address, "the relay leads to this agent's pod");
        Ok(())
    }

    /// Reads the uid of the relay Service, which owns what the agent makes in its own namespace and is another once the
    /// chart was installed again.
    async fn read_relay_uid(&self) -> Result<String, String> {
        let (namespace, service) = (self.own_namespace.as_str(), self.settings.relay_service.as_deref().unwrap_or_default());
        let owner = self.cluster.read(&Resource::services(), Some(namespace), service).await;
        let owner = owner.map_err(|error| format!("Service {service} cannot be read: {}", error.why()))?;
        let owner = owner.ok_or_else(|| format!("Service {service} of {namespace} (kubernetes.relayService) is not there"))?;
        let uid = owner["metadata"]["uid"].as_str().ok_or_else(|| format!("Service {service} of {namespace} has no uid"))?;
        *self.relay_uid.borrow_mut() = Some(uid.to_owned());
        Ok(uid.to_owned())
    }

    /// That uid as each tend reads it.
    pub(super) async fn relay_uid(&self) -> Result<String, String> {
        let read = self.relay_uid.borrow().clone();
        match read {
            Some(uid) => Ok(uid),
            None => self.read_relay_uid().await,
        }
    }

    /// The closure store's objects, as they are to be.
    async fn keep_closure_store(&self) -> Result<(), String> {
        let place = AgentPlace { namespace: &self.own_namespace, relay_port: self.relay.target_port, install: &self.settings.install };
        let copied = self.copies.borrow().closures.clone();
        let objects = closure_store_objects(&self.settings, &self.machine, &place, self.agent_image(), &self.key, &copied);
        let kinds = [
            Resource::persistent_volume_claims(),
            Resource::secrets(),
            Resource::deployments(),
            Resource::services(),
            Resource::network_policies(),
        ];
        self.applier.want(CLOSURES_SCOPE, &kinds, objects).await.map(drop).map_err(|error| error.why())
    }

    /// Runs the network check, and decides the gate by it.
    async fn network_check(&self) -> CheckResult {
        let turn = self.network_turn.lock().await;
        let pull = copied_secrets(&self.cluster, &self.own_namespace, &self.settings.pull_secrets(true, false)).await;
        let result = match pull {
            Ok(pull) => checks::network_policy(&self.cluster, &self.settings, &self.bindings, &self.machine, &pull).await,
            Err(error) => CheckResult {
                code: "cluster_network_policy".to_owned(),
                status: CheckStatus::Fail,
                message: format!("what pulls the agent's image cannot be read, so the check runs nothing: {}", error.why()),
            },
        };
        drop(turn);
        let gate = match result.status {
            CheckStatus::Pass => Gate::Passed(result.message.clone()),
            CheckStatus::Fail => Gate::Failed(result.message.clone()),
        };
        if *self.gate.borrow() != gate {
            match &gate {
                Gate::Failed(why) => tracing::error!(why, "nothing is scheduled on this cluster until its network enforces NetworkPolicy"),
                _ => tracing::info!("the cluster's network enforces NetworkPolicy"),
            }
            *self.gate.borrow_mut() = gate;
            self.changed();
        }
        self.gate_changed.notify_waiters();
        self.wake_all();
        result
    }

    /// Decides the gate as the agent starts, and again a while after each time it failed.
    async fn keep_gate(self: Rc<Self>) {
        self.network_check().await;
        loop {
            let changed = self.gate_changed.notified();
            match self.gate() {
                Gate::Passed(_) => changed.await,
                _ => {
                    tokio::select! {
                        () = tokio::time::sleep(NETWORK_CHECK_AGAIN) => {}
                        () = changed => {}
                    }
                    if !matches!(self.gate(), Gate::Passed(_)) {
                        self.network_check().await;
                    }
                }
            }
        }
    }

    /// Waits until the gate is decided, and answers whether it passed and why not.
    async fn gate_decided(&self) -> Result<(), String> {
        loop {
            let changed = self.gate_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            match self.gate() {
                Gate::Passed(_) => return Ok(()),
                Gate::Failed(why) => return Err(why),
                Gate::Unknown => changed.await,
            }
        }
    }

    /// Keeps what all environments share as it is to be, now and then.
    async fn tend(self: Rc<Self>) {
        loop {
            match nodes::read(&self.cluster, &self.settings).await {
                Ok(nodes) => {
                    if self.nodes.replace(Some(nodes)) != Some(nodes) {
                        self.changed();
                        self.wake_all();
                    }
                }
                Err(error) => tracing::warn!(why = error.why(), "the cluster's nodes cannot be read"),
            }
            match self.copy_secrets().await {
                // What is kept in a stage's namespace waited for them.
                Ok(()) => {
                    if self.places.read_copies() {
                        self.wake_all();
                    }
                }
                Err(why) => {
                    tracing::warn!(why, "the Secrets namespaces are given copies of cannot be read");
                    self.places.copies_failed(&why);
                }
            }
            if let Err(why) = self.keep_relay_endpoint().await {
                tracing::warn!(why, "the relay does not lead to this agent's pod");
            }
            self.look_at_grants().await;
            if self.grants_access() {
                if let Err(why) = self.read_api_server().await {
                    tracing::warn!(why, "at which ports the API server is reached is not read again");
                }
            }
            // Whether session hosts are answered over TLS on a Gateway.
            let listeners = routing::gateway_listeners(&self.cluster, &self.layer).await;
            if *self.gateway_listeners.borrow() != listeners {
                *self.gateway_listeners.borrow_mut() = listeners;
                self.changed();
                self.edge.woken();
            }
            if let Err(why) = self.keep_closure_store().await {
                tracing::warn!(why, "the closure store's objects are not applied");
            }
            if let Err(why) = self.tend_closures().await {
                tracing::warn!(why, "the closure store is not looked after");
            }
            // Each environment compares its own scope with what the watches show; a scope compared before its
            // environment said what it wants would be pruned.
            self.wake_all();
            tokio::select! {
                () = self.tend.notified() => {}
                () = tokio::time::sleep(RECONCILE) => {}
            }
        }
    }

    /// The closures a version is, or may be, made of.
    async fn kept_closures(&self) -> Result<BTreeSet<String>, String> {
        let holdings = self.holdings()?;
        let unread = |error: crate::ledger::LedgerError| error.to_string();
        let mut keep = BTreeSet::new();
        for id in self.ledger.ids(Kind::Run).await.map_err(unread)? {
            let run: Option<ClusterRun> = read_document(&*self.ledger, Kind::Run, &id).await.map_err(unread)?;
            let versions = run.iter().flat_map(|run| [&run.serving, &run.rolling].into_iter().flatten().chain(&run.leaving));
            keep.extend(versions.map(|version| version.deployment.closure.digest.clone()));
        }
        for (id, head) in holdings.environments.all() {
            let held = holdings.environment(&id).await.map_err(unread)?;
            let Some(DesiredEnvironment::Present(present)) = held.filter(|_| head.present) else { continue };
            let deployed = present.deployment.iter().map(|deployment| &deployment.closure);
            let closures = deployed.chain(present.retained.iter().map(|retained| &retained.closure));
            keep.extend(closures.map(|closure| closure.digest.clone()));
        }
        Ok(keep)
    }

    /// Has earlier versions' closures in the store, sends those the control plane lacks, and removes what no
    /// version is made of any more while nothing is being fetched.
    async fn tend_closures(&self) -> Result<(), String> {
        let (holdings, session) = (self.holdings()?, self.session()?);
        let unread = |error: crate::ledger::LedgerError| error.to_string();
        for (id, head) in holdings.environments.all() {
            let held = holdings.environment(&id).await.map_err(unread)?;
            let Some(DesiredEnvironment::Present(present)) = held.filter(|_| head.present) else { continue };
            let deployed = present.deployment.iter().map(|deployment| &deployment.closure);
            for closure in deployed.chain(present.retained.iter().map(|retained| &retained.closure)) {
                if let Err(error) = self.closures.send_missing(&session.control_plane, closure, present.generation).await {
                    tracing::warn!(environment = id, why = error.why(), "a closure the control plane lacks was not sent");
                }
            }
            if present.suspended {
                continue;
            }
            for retained in &present.retained {
                if let Err(error) = self.closures.ensure(&session.control_plane, holdings.ledger(), &retained.closure).await {
                    tracing::info!(environment = id, why = error.why(), "an earlier version is not kept yet");
                }
            }
        }
        // Listed first and judged after, so nothing fetched since is taken for what nothing names.
        let contracts = self.ledger.ids(Kind::Contract).await.map_err(unread)?;
        let Some(quiet) = self.closures.quiet() else { return Ok(()) };
        let keep = self.kept_closures().await?;
        if self.closures.quiet() != Some(quiet) {
            return Ok(());
        }
        self.declared.borrow_mut().retain(|digest, _| keep.contains(digest));
        let removed = self.closures.retain(&keep).await.map_err(|error| error.to_string())?;
        if removed > 0 {
            tracing::info!(removed, "closures no version is made of any more are removed");
        }
        let kept: BTreeSet<String> = keep.iter().filter_map(|digest| contract_id(digest)).collect();
        for id in contracts.iter().filter(|id| !kept.contains(*id)) {
            if self.closures.quiet() != Some(quiet) {
                return Ok(());
            }
            self.ledger.remove(Kind::Contract, id).await.map_err(unread)?;
        }
        Ok(())
    }

    /// What a preparation may take: the target's settings, within the configuration's limits.
    fn preparation_bounds(&self) -> Bounds {
        let limits = self.config.limits.as_ref().and_then(|limits| limits.preparation.as_ref());
        let of = |name: &str, default: u64, limit: Option<u64>| {
            let set = self.setting(&["preparation", name]).unwrap_or(default);
            limit.map_or(set, |limit| set.min(limit))
        };
        Bounds {
            within: Duration::from_secs(of("timeoutSeconds", PREPARATION_WITHIN.as_secs(), limits.and_then(|of| of.timeout_seconds))),
            memory_mib: of("memoryMiB", PREPARATION_MEMORY_MIB, limits.and_then(|of| of.memory_mib)),
            cpu_millicores: of("cpuMillicores", PREPARATION_CPU_MILLICORES, limits.and_then(|of| of.cpu_millicores)),
        }
    }

    async fn prepared(&self, item: &PresentPreparation) -> Result<Prepared, PreparationFailure> {
        let later = |detail: String| PreparationFailure {
            outcome: Box::new(outcome(OutcomeCode::PreparationFailed, "The version could not be prepared now.", Some(detail))),
            diagnostics: Vec::new(),
            refusals: Vec::new(),
            again: true,
        };
        let refused = |detail: &str| PreparationFailure {
            again: false,
            outcome: Box::new(outcome(OutcomeCode::PreparationFailed, "The version could not be prepared.", Some(detail.to_owned()))),
            ..later(String::new())
        };
        let _fetching = self.closures.fetches();
        let session = self.session().map_err(later)?;
        let preparer = self.preparer.get().ok_or_else(|| later("the driver has not started".to_owned()))?;
        // A preparation's pod is confined by NetworkPolicy alone.
        self.gate_decided().await.map_err(|why| later(format!("nothing is scheduled on this cluster: {why}")))?;
        let image = self.runtime_image(&item.runtime).ok_or_else(|| refused("its runtime is had in no form this target runs"))?;
        let made = preparer.prepare(item, &image, self.preparation_bounds(), &session.control_plane).await?;
        if matches!(item.version, PreparedVersion::Source(_)) {
            read_build(&made.end)?;
            let stored = made.built.ok_or_else(|| refused("it built no archive"))?;
            return Ok(Prepared { closure: stored, contract: None });
        }
        read_end(&made.end)?;
        let closure = made.closure.ok_or_else(|| refused("it made no closure"))?;
        let stored = upload(&self.closures.store, &session.control_plane, item, &closure).await?;
        if let Some(id) = contract_id(&closure.digest) {
            let written = write_document(&*self.ledger, Kind::Contract, &id, &closure.contract).await;
            written.map_err(|error| later(error.to_string()))?;
        }
        Ok(Prepared { closure: stored, contract: Some(closure.contract) })
    }

    pub(super) async fn redactor_of(&self, environment_id: &str, deployment_id: &str) -> Option<Redactor> {
        let session = self.session().ok()?;
        let run: ClusterRun = read_document(&*self.ledger, Kind::Run, environment_id).await.ok()??;
        let Some(inputs) = &run.version(deployment_id)?.deployment.inputs else {
            return Some(Redactor::new(&telo_agent_protocol::Inputs { values: BTreeMap::new() }));
        };
        let sealed_for = SealedFor { target_id: &session.target_id, environment_id, deployment_id };
        session.keys.open_inputs(&sealed_for, inputs).ok().map(|inputs| Redactor::new(&inputs))
    }

    fn capabilities(&self) -> BTreeMap<String, Capability> {
        let available = |message: String| Capability { status: CapabilityStatus::Available, code: None, message };
        let mut capabilities = BTreeMap::new();
        let logs = "Output is read from the cluster's pod log API while a pod is there: stdout and stderr together.";
        capabilities.insert("logs".to_owned(), available(logs.to_owned()));
        let routing = match &self.layer {
            Layer::Ingress { class: Some(class) } => available(format!("Public addresses are routed by Ingress of IngressClass {class}.")),
            Layer::Ingress { class: None } => available("Public addresses are routed by Ingress of the cluster's default IngressClass.".to_owned()),
            Layer::Gateway { name, namespace, .. } => available(format!("Public addresses are routed by Gateway {namespace}/{name}.")),
            Layer::None => Capability {
                status: CapabilityStatus::Unavailable,
                code: Some("routing_unavailable".to_owned()),
                message: "routing.mode is none: nothing routes this cluster's hosts.".to_owned(),
            },
        };
        capabilities.insert("routing".to_owned(), routing);
        let machine_ports = Capability {
            status: CapabilityStatus::Unavailable,
            code: Some("routing_unavailable".to_owned()),
            message: MACHINE_PORTS_UNAVAILABLE.to_owned(),
        };
        capabilities.insert("machinePorts".to_owned(), machine_ports);
        capabilities
    }

    /// The one storage offering: a claim the cluster provisions, of `storage.storageClass` or its default class.
    fn storage_offering(&self) -> StorageOffering {
        let name = match &self.settings.storage.storage_class {
            Some(class) => format!("Claim of StorageClass {class}"),
            None => "Claim of the cluster's default StorageClass".to_owned(),
        };
        let both = || vec![VolumeAccess::SingleWriter, VolumeAccess::Shared];
        StorageOffering {
            id: CLAIM_OFFERING.to_owned(),
            name,
            access: both(),
            default_for: both(),
            expandable: false,
            guarantee: StorageGuarantee::SingleMachine,
            performance: StoragePerformance::Standard,
        }
    }

    /// Removes every namespace labelled with this machine but the one the agent's records are in, which the
    /// teardown forgets last. Without purge a namespace of applications that holds a volume's claim stays with its
    /// claims, everything else of the agent's in it removed.
    async fn remove_everything(&self, purge: bool) -> Result<(), Refusal> {
        let failed = |error: super::api::ApiError| Refusal::other(format!("what the agent made cannot be removed: {}", error.why()));
        // This driver was not started: what it gave applications of their namespaces goes too.
        self.ask_grants().await.map_err(|why| Refusal::other(format!("what the agent made cannot be removed: {why}")))?;
        let selector = format!("{MACHINE_LABEL}={}", self.machine);
        let listed = self.cluster.list_metadata(&Resource::namespaces(), None, &selector).await.map_err(failed)?;
        let (state, closures) = (self.settings.state_namespace(), self.settings.closures_namespace());
        let names = listed.items.iter().filter_map(|namespace| {
            let session = namespace["metadata"]["labels"][super::ROLE_LABEL] == SESSION_ROLE;
            Some((namespace["metadata"]["name"].as_str()?, session))
        });
        for (name, session) in names.filter(|(name, _)| ![state.as_str(), closures.as_str()].contains(name)) {
            let claims = Resource::persistent_volume_claims();
            // A session's storage is no volume: it goes with its namespace, purge or not.
            if !purge && !session && !self.cluster.list_metadata(&claims, Some(name), &selector).await.map_err(failed)?.items.is_empty() {
                let mut kinds = self.application_kinds();
                // A copy's Job, and its token Secret with it.
                kinds.push(Resource::jobs());
                for kind in kinds.iter().filter(|kind| **kind != claims) {
                    let listed = self.cluster.list_metadata(kind, Some(name), &own(kind, selector.clone())).await.map_err(failed)?;
                    let names = listed.items.iter().filter_map(|object| object["metadata"]["name"].as_str());
                    // What the agent does the rest by stays with the namespace.
                    for object in names.filter(|name| *kind != Resource::role_bindings() || *name != bindings::BINDING) {
                        self.cluster.delete(kind, Some(name), object, None).await.map_err(failed)?;
                    }
                }
                continue;
            }
            self.cluster.delete(&Resource::namespaces(), None, name, None).await.map_err(failed)?;
        }
        if self.leads_claimants() {
            // Beside the chart's own, which carries no machine's label.
            let (policies, own) = (Resource::network_policies(), Some(self.own_namespace.as_str()));
            let listed = self.cluster.list_metadata(&policies, own, &selector).await.map_err(failed)?;
            for name in listed.items.iter().filter_map(|policy| policy["metadata"]["name"].as_str()) {
                self.cluster.delete(&policies, own, name, None).await.map_err(failed)?;
            }
        }
        self.leave_superseded_routes().await;
        remove_closure_store(&self.cluster, &self.settings).await.map_err(failed)
    }
}

/// A reference without its tag or digest: `ghcr.io/telorun/releases/telo:0.150.0` is
/// `ghcr.io/telorun/releases/telo`.
pub(super) fn repository_of(reference: &str) -> &str {
    let reference = reference.split('@').next().unwrap_or(reference);
    let last = reference.rfind('/').map_or(0, |slash| slash + 1);
    match reference[last..].find(':') {
        Some(colon) => &reference[..last + colon],
        None => reference,
    }
}

impl Driver for Kubernetes {
    fn facts(&self) -> Facts {
        let nodes = self.nodes.get().unwrap_or_default();
        let room = self.room().unwrap_or(Room::of(0, 0));
        let (memory_mib, cpu_millicores, instances) = self.admission.borrow().allocated();
        let mut details = Map::new();
        details.insert("namespacePrefix".to_owned(), json!(self.settings.namespace_prefix));
        let gate = match self.gate() {
            Gate::Unknown => "not known yet".to_owned(),
            Gate::Passed(_) => "enforced".to_owned(),
            Gate::Failed(why) => why,
        };
        details.insert("networkPolicy".to_owned(), json!(gate));
        Facts {
            driver: DriverFacts {
                name: "kubernetes".to_owned(),
                label: "Kubernetes".to_owned(),
                settings_schema: Some(namespace_access::settings_schema()),
                requirements: REQUIREMENTS.iter().map(|requirement| (*requirement).to_owned()).collect(),
            },
            engine: Some(EngineFacts { name: "Kubernetes".to_owned(), version: self.version.clone(), api_version: None }),
            machine: MachineFacts {
                name: self.own_namespace.clone(),
                system: format!("Kubernetes {}", self.version),
                kernel: String::new(),
            },
            platform: Some(Platform { os: "linux".to_owned(), arch: self.architecture().to_owned(), libc: Some("gnu".to_owned()) }),
            capacity: telo_agent_protocol::Capacity {
                cpu_millicores: nodes.cpu_millicores,
                memory_mib: room.memory_mib,
                instances: None,
                instance: InstanceCapacity {
                    cpu_millicores: room.cpu_millicores,
                    memory_mib: nodes.largest_memory_mib.min(room.memory_mib),
                },
            },
            allocated: Allocated { cpu_millicores, memory_mib, instances },
            disk: None,
            limits: self.config.limits.clone(),
            routing_addresses: None,
            edge: self.edge.facts(),
            ca_sha256: None,
            storage_offerings: vec![self.storage_offering()],
            capabilities: {
                let mut capabilities = self.capabilities();
                capabilities.extend(self.session_capabilities());
                capabilities
            },
            certificate_hosts: Vec::new(),
            refused_hosts: Vec::new(),
            details,
            // Each app is under the `restricted` standard, behind deny-all policies, in a namespace it shares with no
            // other project's or stage's.
            isolated: Some(true),
            sessions: Some(self.session_facts()),
            edge_intermediate_csr: None,
            // The routing layer answers every host over https on 443.
            public_listener: Some(telo_agent_protocol::PublicListener::https()),
            supplied_needs: self.supplied_needs(),
        }
    }

    fn check(&self) -> Work<'_, Vec<CheckResult>> {
        Box::pin(async move {
            vec![
                checks::version(&self.cluster).await,
                checks::rights(&self.cluster, &self.settings, &self.bindings, !self.access_projects().is_empty()).await,
                self.network_check().await,
                checks::closure_storage(&self.cluster, &self.settings, &self.closures.store).await,
            ]
        })
    }

    fn start(&self, context: Context) -> Work<'_, Result<(), Refusal>> {
        Box::pin(async move {
            let control_plane = &context.session.control_plane;
            let preparer = Preparer {
                cluster: Rc::clone(&self.cluster),
                settings: self.settings.clone(),
                machine: self.machine.clone(),
                relay: self.relay.clone(),
                admission: Arc::clone(&self.relay_admission),
                store: Rc::clone(&self.closures.store),
                control_plane: control_plane.address().to_owned(),
                bindings: Rc::clone(&self.bindings),
            };
            drop(self.preparer.set(preparer));
            let onward = Arc::new(Onward::to(control_plane));
            let sessions_context = context.clone();
            drop(self.context.set(context));
            let listener = match self.relay_listener.borrow_mut().take() {
                Some(listener) => listener,
                None => {
                    let port = self.relay.target_port;
                    let bound = match TcpListener::bind(("::", port)).await {
                        Ok(listener) => Ok(listener),
                        Err(_) => TcpListener::bind(("0.0.0.0", port)).await,
                    };
                    bound.map_err(|error| Refusal::other(format!("the relay cannot listen on port {port}: {error}")))?
                }
            };
            spawn_local(cluster_relay::serve(listener, Arc::clone(&self.relay_admission), onward));
            *self.watching.borrow_mut() = Some(self.applier.watch());
            // Before anything is wanted, so that what an earlier agent gave is known to be this one's.
            self.look_at_grants().await;
            let ids = self.resume().await?;
            let Some(me) = self.me.upgrade() else { return Ok(()) };
            spawn_local({
                let me = Rc::clone(&me);
                async move {
                    loop {
                        me.applier.changed().await;
                        me.wake_all();
                        me.edge.woken();
                    }
                }
            });
            spawn_local(Rc::clone(&me).keep_gate());
            spawn_local(Rc::clone(&me).tend());
            spawn_local(Rc::clone(&me).keep_edge());
            spawn_local(Rc::clone(&me).remove_superseded_routes());
            if self.activates() {
                spawn_local(Rc::clone(&me).look_for_quiet());
            }
            for id in ids {
                self.spawn(&id);
            }
            self.resume_copies().await.map_err(Refusal::other)?;
            self.read_pins().await;
            self.router.start(Rc::clone(&sessions_context.changed));
            self.sessions.start(sessions_context).await.map_err(Refusal::other)?;
            self.route_shares();
            Ok(())
        })
    }

    fn apply(&self, changed: &Changed) {
        for id in &changed.environments {
            self.spawn(id);
        }
        if !changed.environments.is_empty() {
            // A closure it names may be one the control plane lacks, or one no version is made of any more.
            self.tend.notify_one();
        }
        // Who claims from what may be another, which the policies of both ends name.
        let claims = self.holdings().is_ok_and(|holdings| !holdings.claimants().is_empty());
        let access_projects = self.access_projects();
        let other_projects = *self.access_projects_seen.borrow() != access_projects;
        if !changed.need_claims.is_empty() || (claims && !changed.environments.is_empty()) || other_projects {
            *self.access_projects_seen.borrow_mut() = access_projects;
            self.wake_all();
        }
        if !changed.volumes.is_empty() {
            // A volume gone is pruned by its environment's task, which a present one makes if there is none.
            self.wake_all();
            self.spawn_for_volumes(&changed.volumes);
        }
        if !changed.volumes.is_empty() || !changed.forwards.is_empty() {
            self.changed();
        }
        if !changed.forwards.is_empty() || !changed.environments.is_empty() {
            self.edge.woken();
        }
        if !changed.shares.is_empty() {
            self.route_shares();
        }
        if !changed.sessions.is_empty() {
            let (sessions, ids) = (Rc::clone(&self.sessions), changed.sessions.clone());
            spawn_local(async move {
                if let Err(why) = sessions.apply(&ids).await {
                    tracing::error!(why, "sessions that changed are not taken up");
                }
            });
        }
    }

    fn reconcile(&self) {
        self.wake_all();
        self.tend.notify_one();
        self.edge.reconcile();
        self.sessions.reconcile();
        self.route_shares();
        if let Some(me) = self.me.upgrade() {
            spawn_local(async move {
                me.reread_session_settings().await;
                me.read_pins().await;
            });
        }
    }

    fn environment(&self, id: &str) -> Option<EnvironmentView> {
        self.environments.borrow().get(id)?.view()
    }

    fn volume(&self, id: &str) -> Option<VolumeView> {
        let head = self.holdings().ok()?.volumes.get(id)?;
        let view = |state, capacity_mib, outcome| VolumeView { state, capacity_mib, used_mib: None, directory: None, outcome, copy: None };
        if !head.present {
            // Its environment's task prunes the claim; one whose environment is gone went with its namespace.
            let there = self.volumes.borrow().get(id).is_some();
            return Some(view(if there { VolumeState::Deleting } else { VolumeState::Absent }, None, None));
        }
        let Some((_, standing)) = self.volumes.borrow().get(id).cloned() else {
            // Its environment is not named yet, or its task has not read it.
            return Some(view(VolumeState::Pending, None, None));
        };
        if let Some(refused) = standing.refused {
            return Some(view(VolumeState::Failing, None, Some(refused)));
        }
        let Some(ClaimAt { namespace, name: claim }) = standing.at else { return Some(view(VolumeState::Pending, None, None)) };
        let shown = self.applier.shown(&Resource::persistent_volume_claims(), Some(&namespace), &claim);
        let Some(shown) = shown else { return Some(view(VolumeState::Pending, None, None)) };
        let capacity = shown.status["capacity"]["storage"].as_str().and_then(|text| nodes::quantity(text, false));
        let mut seen = match shown.status["phase"].as_str() {
            Some("Bound") => view(VolumeState::Ready, capacity, None),
            Some("Lost") => {
                let detail = format!("the claim {claim} of {namespace} lost the volume it was bound to");
                let lost = outcome(OutcomeCode::StorageUnavailable, "The volume's storage is gone.", Some(detail));
                return Some(view(VolumeState::Failing, None, Some(lost)));
            }
            _ => view(VolumeState::Pending, None, None),
        };
        if let Some((copy, used, refused)) = self.copy_shown(id) {
            (seen.copy, seen.used_mib) = (Some(copy), used);
            seen.outcome = seen.outcome.or(refused);
        }
        Some(seen)
    }

    fn session(&self, id: &str) -> Option<crate::driver::SessionView> {
        self.sessions.view(id)
    }

    fn session_events_answered(&self, id: &str, instance: &str, seq: u64) {
        self.sessions.answered(id, instance, seq);
    }

    fn share(&self, id: &str) -> Option<telo_agent_protocol::ObservedShare> {
        self.shares.share(id)
    }

    fn forward(&self, id: &str) -> Option<ForwardView> {
        self.holdings().ok()?.forwards.get(id).filter(|head| head.present)?;
        self.forward_view(id)
    }

    fn output(&self, request: OutputRequest) -> Work<'_, mpsc::Receiver<Output>> {
        Box::pin(async move {
            match self.me.upgrade() {
                Some(me) => pod_output::open(me, request),
                None => mpsc::channel(1).1,
            }
        })
    }

    fn redactor(&self, environment_id: &str, deployment_id: &str) -> Work<'_, Option<Rc<Redactor>>> {
        let (environment_id, deployment_id) = (environment_id.to_owned(), deployment_id.to_owned());
        Box::pin(async move { self.redactor_of(&environment_id, &deployment_id).await.map(Rc::new) })
    }

    fn prepare<'a>(&'a self, item: &'a PresentPreparation) -> Work<'a, Result<Prepared, PreparationFailure>> {
        Box::pin(self.prepared(item))
    }

    fn scales_to_zero(&self) -> bool {
        self.activates()
    }

    fn offerings(&self) -> Option<&dyn Offerings> {
        Some(self)
    }

    fn teardown(&self, purge: bool) -> Work<'_, Result<(), Refusal>> {
        // With purge or without, every environment and the closure store go, and without it the volumes' claims
        // stay; what is kept of the agent's own records is the teardown's to keep.
        Box::pin(async move {
            tracing::info!(purge, "removing every namespace this agent made");
            self.remove_everything(purge).await
        })
    }
}
