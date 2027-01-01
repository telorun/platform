//! What drivers that run instances on a machine share: the ledger on disk, rollouts, volumes, closures,
//! addresses, admission, health and the edge. It asks for instances through a port (`instances.rs`) and
//! names no container. No Node twin.

pub mod admission;
pub mod caddy;
pub mod claim_relay;
pub mod claimants;
pub mod closures;
pub mod copies;
pub mod copy_receive;
pub mod copy_send;
pub mod copy_tree;
pub mod edge;
pub mod environment;
pub mod file_ledger;
pub mod forwards;
pub mod health;
pub mod instances;
#[cfg(target_os = "linux")]
pub mod netfilter;
#[cfg(target_os = "linux")]
pub mod nf_table;
pub mod output;
pub mod owners;
pub mod packet_filter;
pub mod ports;
pub mod preparing;
pub mod router;
pub mod run;
pub mod runtimes;
pub mod sessions;
pub mod subnets;
pub mod tree;
pub mod user_database;
pub mod volumes;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use serde_json::{json, Map, Value};
use telo_agent_protocol::{
    wakeable_ports, ApplicationContract, PresentEnvironment, PublicListener,
    Allocated, Capability, CapabilityStatus, CheckResult, CheckStatus, ClosureReference, DesiredEnvironment,
    DesiredSession, DesiredVolume, Disk, DriverFacts, Facts, InstanceCapacity, PresentPreparation, Redactor, RouteUse, RoutingState,
    Runtime, SealedFor, StorageGuarantee, StorageOffering, StoragePerformance, VolumeAccess, VolumeState,
};
use telorun_deploy_protocol::OutcomeCode;
use tokio::sync::{mpsc, Mutex, Notify};
use tokio::task::spawn_local;

use self::admission::{Admission, Claim, Room};
use self::claim_relay::ClaimRelays;
use self::claimants::{Admitted, Claimant, Claimants, NotAdmitted};
use self::closures::{contract_of, Closures, MaterialError};
use self::edge::{Edge, EdgeContext, EdgeError, EdgeFacts, EdgeRoute, Holder, Holders, RouteTable, SessionsRoute};
use self::environment::Environment;
use self::forwards::{present, table_of, Forwarded};
use self::health::Health;
use self::instances::{Closed, EngineError, Found, Instances, SeenState};
use self::packet_filter::{Claimed, Filtering, PacketFilter, Service};
use self::router::{RouterHost, RouterProgram, SessionRouting};
use self::run::{Leads, Run};
use self::subnets::{routed, Allocator, Subnet};
use self::volumes::Volumes;
use crate::bounds::{ACTIVATOR_PORTS, FILTER_PAUSE, PREPARATION_CPU_MILLICORES, PREPARATION_MEMORY_MIB, PREPARATION_WITHIN, RECONCILE};
use crate::config::Config;
use crate::driver::{
    outcome, Context, Driver, EnvironmentView, Faults, ForwardView, OfferingView, Offerings, Output, OutputRequest,
    PreparationFailure, Prepared, Session, VolumeView,
};
use crate::error::Refusal;
use crate::files::{blocking, remove_tree};
use crate::holdings::{Changed, Holdings};
use crate::instants::now;
use crate::scale_to_zero::activator::Activator;
use crate::scale_to_zero::callers::{Callers, Calling};
use crate::scale_to_zero::{in_force, Timing};
use crate::sessions::routes::Unrouted;
use crate::sessions::Sessions;
use crate::ledger::{contract_id, read_document, write_document, Kind};
use crate::Work;

/// What a machine's driver is made of.
pub struct MachineParts {
    pub instances: Rc<dyn Instances>,
    pub edge: Rc<dyn Edge>,
    pub state: PathBuf,
    pub config: Rc<Config>,
    pub faults: Faults,
    pub found: Found,
    pub filter: Rc<dyn PacketFilter>,
    pub memory_mib: Option<u64>,
    /// What both parts of being healthy hold for.
    pub healthy_for: Duration,
    /// When an environment that scales to zero is stopped, where the driver does that.
    pub scale_to_zero: Timing,
    /// What a volume copy's work on files is bounded by.
    pub copy_limits: copy_send::CopyLimits,
    /// What runs a session's front: this program, where it is not given.
    pub supervisor: Option<PathBuf>,
    /// What runs the session router, where the driver runs sessions.
    pub router: Option<RouterParts>,
}

/// What runs the session router, and the router the agent carries (`None` for a build that carries none).
pub struct RouterParts {
    pub host: Rc<dyn RouterHost>,
    pub program: Option<RouterProgram>,
    /// How long a router that stops has for its connections: the edge's grace.
    pub grace: Duration,
}

/// Why a machine whose driver runs sessions takes none.
const NO_ROUTER: &str = "This build of the agent carries no session router.";

pub struct Machine {
    instances: Rc<dyn Instances>,
    edge: Rc<dyn Edge>,
    state: PathBuf,
    config: Rc<Config>,
    faults: Faults,
    found: RefCell<Found>,
    filtering: Rc<Filtering>,
    /// How claimants reach an offering here, where the driver lets them.
    claimants: Option<Rc<dyn Claimants>>,
    /// Who does, as this run said it last: one saying at a time.
    admitted: Mutex<Admitted>,
    /// The slots of each environment's range its record reserves for relays (`Run::relay_slots`).
    relay_slots: RefCell<BTreeMap<String, BTreeMap<String, u8>>>,
    /// The offerings' environments as their steps found them, and who is told of a change.
    offered: RefCell<BTreeMap<String, OfferingView>>,
    offered_changed: RefCell<Option<Rc<dyn Fn(&str)>>>,
    /// The agent's own calls of a provisioner.
    callers: Rc<Callers>,
    memory_mib: Option<u64>,
    context: OnceCell<Context>,
    closures: Closures,
    volumes: Volumes,
    health: Rc<Health>,
    allocator: RefCell<Allocator>,
    admission: RefCell<Admission>,
    environments: RefCell<BTreeMap<String, Rc<Environment>>>,
    volume_views: RefCell<BTreeMap<String, VolumeView>>,
    /// The routes of each environment, as they were put in force or are to be.
    routes: RefCell<BTreeMap<String, Vec<EdgeRoute>>>,
    /// The forwards the ledger holds, by environment id.
    forwards: RefCell<BTreeMap<String, Forwarded>>,
    /// One table at a time.
    route_turn: Mutex<()>,
    /// The environments' routes, as they were asked for, in the table put in force last.
    applied: RefCell<Option<RouteTable>>,
    /// The forwards' routes in the table put in force last.
    applied_forwards: RefCell<Vec<EdgeRoute>>,
    /// When a load last waited for requests that were held, in milliseconds since the epoch.
    load_waited: Cell<Option<i64>>,
    /// What is being fetched, beyond what the ledger names.
    fetching: Cell<u32>,
    /// How many fetches began.
    fetched: Cell<u64>,
    tend: Notify,
    /// What versions there are is another.
    versions: Notify,
    preparation_subnets: RefCell<BTreeMap<String, Subnet>>,
    /// The generation of the environment item each missing closure was sent for, by key.
    missing_sent: RefCell<BTreeMap<String, u64>>,
    /// The task of each volume's copy, by the volume's id: the copy's id, the task, and what wakes it.
    copy_tasks: RefCell<BTreeMap<String, (String, tokio::task::JoinHandle<()>, Rc<Notify>)>>,
    copy_limits: copy_send::CopyLimits,
    /// Which workload runs as which uid, as the ledger keeps it.
    owners: RefCell<owners::Owners>,
    /// One giving or letting go of a uid at a time.
    owner_turn: Mutex<()>,
    /// The sessions, where the driver runs them.
    sessions: Option<Rc<Sessions>>,
    /// The machine's `sessions` settings in force.
    session_settings: RefCell<Option<crate::config::SessionSettings>>,
    supervisor: Option<PathBuf>,
    /// What runs the session router, and the router, where it runs.
    router_host: Option<Rc<dyn RouterHost>>,
    router: Option<Rc<SessionRouting>>,
    /// The table the router is handed, the shares' hosts beside the sessions', where the driver runs sessions.
    shares: Option<Rc<crate::sessions::routes::WithShares>>,
    /// Its workloads share the machine's own loopback and files (`Instances::host`): every port they listen on
    /// is given by `ports`, and its routes lead to the instances themselves.
    host: bool,
    ports: RefCell<ports::Ports>,
    /// The loopback ports each session's front listened on last, by name: a front made again asks for them first.
    front_ports: RefCell<BTreeMap<String, BTreeMap<String, u16>>>,
    /// What holds the connections of environments that sleep, and which of its loopback ports is whose.
    activator: Activator,
    activator_ports: RefCell<ports::Ports>,
    scale_to_zero: Timing,
    /// The ports whose connections start a version, by its closure's digest, of every closure asked about.
    wakeable: RefCell<BTreeMap<String, Rc<Vec<String>>>>,
    /// Where routes lead to instances themselves: since when each environment's endpoint was in a table in force.
    edge_led: RefCell<BTreeMap<(String, SocketAddr), i64>>,
    /// The control plane's last answer holds `desktopHost`, so it reads an environment's `finished`.
    desktop_spoken: Cell<bool>,
    /// The program is stopped, and what runs here was stopped with it: nothing is made or started any more.
    quitting: Cell<bool>,
    me: Weak<Machine>,
}

impl Machine {
    pub fn new(parts: MachineParts) -> Rc<Self> {
        // Only a driver that runs sessions routes their hosts.
        let routed = parts.router.filter(|_| parts.instances.sessions().is_some());
        let router_host = routed.as_ref().map(|router| Rc::clone(&router.host));
        let router = routed.and_then(|router| {
            let program = router.program?;
            Some(SessionRouting::new(router.host, program, &parts.state, parts.faults.clone(), router.grace))
        });
        Rc::new_cyclic(|me| {
            let routed = parts.instances.sessions().is_some().then(|| {
                let workloads = Rc::new(self::sessions::MachineSessions(Weak::clone(me)));
                let routes: Rc<dyn crate::sessions::routes::SessionRouter> = match (&router, &router_host) {
                    (Some(router), _) => Rc::clone(router) as _,
                    (None, Some(_)) => Rc::new(Unrouted::because(NO_ROUTER)),
                    (None, None) => Rc::new(Unrouted::default()),
                };
                let routes = Rc::new(self::sessions::AdmittingHosts { router: routes, edge: Rc::clone(&parts.edge) });
                let routes = crate::sessions::routes::WithShares::new(routes);
                (Sessions::new(workloads, Rc::clone(&routes) as _), routes)
            });
            let (sessions, shares) = routed.map_or((None, None), |(sessions, shares)| (Some(sessions), Some(shares)));
            let filtering = Rc::new(Filtering::new(parts.filter));
            let claimants = parts.instances.claimants(&filtering);
            let woken = |me: &Weak<Self>| {
                let me = Weak::clone(me);
                move |id: &str| {
                    let environment = me.upgrade().and_then(|me| me.environments.borrow().get(id).cloned());
                    if let Some(environment) = environment {
                        environment.woken();
                    }
                }
            };
            if let Some(relays) = claimants.as_ref().and_then(|claimants| claimants.relays()) {
                relays.watch(Rc::new(woken(me)));
            }
            Self {
                sessions,
                shares,
                router_host,
                router,
                host: parts.instances.host(),
                ports: RefCell::default(),
                front_ports: RefCell::default(),
                activator: Activator::new(woken(me)),
                claimants,
                admitted: Mutex::default(),
                relay_slots: RefCell::default(),
                offered: RefCell::default(),
                offered_changed: RefCell::default(),
                callers: Callers::new(woken(me)),
                activator_ports: RefCell::new(ports::Ports::within(ACTIVATOR_PORTS)),
                scale_to_zero: parts.scale_to_zero,
                wakeable: RefCell::default(),
                edge_led: RefCell::default(),
                desktop_spoken: Cell::new(false),
                quitting: Cell::new(false),
                session_settings: RefCell::new(parts.config.sessions.clone()),
                supervisor: parts.supervisor,
                closures: Closures::new(&parts.state),
                volumes: Volumes::new(&parts.state),
                instances: parts.instances,
                edge: parts.edge,
                state: parts.state,
                config: parts.config,
                faults: parts.faults,
                found: RefCell::new(parts.found),
                filtering,
                memory_mib: parts.memory_mib,
                context: OnceCell::new(),
                health: Rc::new(Health::new(parts.healthy_for)),
                allocator: RefCell::default(),
                admission: RefCell::default(),
                environments: RefCell::default(),
                volume_views: RefCell::default(),
                routes: RefCell::default(),
                forwards: RefCell::default(),
                route_turn: Mutex::default(),
                applied: RefCell::default(),
                applied_forwards: RefCell::default(),
                load_waited: Cell::new(None),
                fetching: Cell::new(0),
                fetched: Cell::default(),
                tend: Notify::new(),
                versions: Notify::new(),
                preparation_subnets: RefCell::default(),
                missing_sent: RefCell::default(),
                copy_tasks: RefCell::default(),
                copy_limits: parts.copy_limits,
                owners: RefCell::default(),
                owner_turn: Mutex::default(),
                me: Weak::clone(me),
            }
        })
    }

    /// There from the start of the work on.
    fn context(&self) -> Result<&Context, EngineError> {
        self.context.get().ok_or_else(|| EngineError::Unavailable("the agent is nobody's yet".to_owned()))
    }

    fn session(&self) -> Result<Rc<Session>, EngineError> {
        Ok(Rc::clone(&self.context()?.session))
    }

    fn holdings(&self) -> Result<Rc<Holdings>, EngineError> {
        Ok(Rc::clone(&self.context()?.holdings))
    }

    fn changed(&self) {
        if let Some(context) = self.context.get() {
            context.changed.notify_one();
        }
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

    /// What there is to give: what the machine has, within its own bounds and the target's settings.
    fn room(&self) -> Room {
        let capacity = self.found.borrow().capacity.clone();
        let limits = self.config.limits.as_ref();
        let instance = limits.and_then(|limits| limits.instance.as_ref());
        Room::of(
            least(
                self.memory_mib.unwrap_or(capacity.memory_mib),
                [limits.and_then(|limits| limits.memory_mib), self.setting(&["memoryMiB"])],
            ),
            least(
                capacity.cpu_millicores,
                [instance.and_then(|of| of.cpu_millicores), self.setting(&["instance", "cpuMillicores"])],
            ),
        )
    }

    /// The hosts this machine's own control plane is answered at, as the desired state read last says. Until an
    /// answer was read they are not known, and no table is loaded that would leave the control plane unanswered.
    fn control_plane_hosts(&self) -> Result<Vec<String>, EdgeError> {
        if self.config.control_plane.is_none() {
            return Ok(Vec::new());
        }
        let hosts = self.context.get().and_then(|context| context.control_plane_hosts.borrow().clone());
        hosts.ok_or_else(|| {
            EdgeError::Unreachable("the control plane has not said yet which hosts it is answered at".to_owned())
        })
    }

    /// The edge's one route of every session host: there where the machine takes sessions — a base domain, a
    /// router, and capability `sessions` available — whichever sessions there are.
    fn sessions_route(&self) -> Option<SessionsRoute> {
        let router = self.router.as_ref()?;
        let base_domain = self.context.get()?.session_base_domain.borrow().clone()?;
        let [(_, sessions), _] = self.session_capabilities(&self.edge.facts());
        (sessions.status == CapabilityStatus::Available)
            .then(|| SessionsRoute { base_domain, upstream: router.listener() })
    }

    /// Hands the router every present share's hosts the ledger holds, beside the sessions'.
    fn route_shares(&self) {
        let (Some(shares), Some(context)) = (self.shares.clone(), self.context.get().cloned()) else { return };
        spawn_local(async move {
            if let Err(why) = shares.take(&context.holdings).await {
                tracing::error!(why, "the shares' hosts cannot be read from the ledger");
            }
        });
    }

    /// Why a desktop app cannot run here; `None` where it can.
    fn no_desktop(&self) -> Option<String> {
        match self.instances.desktop_host() {
            Some(Ok(_)) => None,
            Some(Err(why)) => Some(why),
            None => Some(crate::sessions::capability::no_desktop_host().message),
        }
    }

    /// Stops what runs of every environment, each instance within its stop grace, and every session's front, its
    /// storage kept; their records stay as they are, so the next start makes all of it again.
    async fn stop_everything(&self, deadline: Option<std::time::Instant>) {
        self.quitting.set(true);
        // The graces end a little before the deadline, which leaves the time to end what is left.
        let soft = deadline.map(|deadline| deadline.checked_sub(crate::bounds::QUIT_KILL_RESERVE).unwrap_or(deadline));
        let left = || soft.map_or(u64::MAX, |soft| soft.saturating_duration_since(std::time::Instant::now()).as_secs());
        let mut stopping = tokio::task::JoinSet::new();
        let stopped = self.instances.seen(None).await.unwrap_or_else(|error| {
            tracing::warn!(why = error.why(), "what runs is not known, and is ended with the program");
            Vec::new()
        });
        let holdings = self.holdings().ok();
        for seen in stopped.into_iter().filter(|seen| seen.state == SeenState::Running) {
            let run = match &holdings {
                Some(holdings) => read_document::<Run>(holdings.ledger(), Kind::Run, &seen.environment_id).await.ok().flatten(),
                None => None,
            };
            let instance = run.as_ref().and_then(|run| run.instances.iter().find(|instance| instance.id == seen.id));
            let version = instance.and_then(|instance| run.as_ref()?.version(&instance.deployment_id));
            let seconds = version.map_or(0, |version| version.deployment.timeouts.stop_seconds).min(left());
            let Some(me) = self.me.upgrade() else { return };
            stopping.spawn_local(async move {
                if let Err(error) = me.instances.stop(&seen.id, seconds).await {
                    tracing::warn!(instance = seen.id, why = error.why(), "an instance is ended with the program");
                }
            });
        }
        if let Ok(units) = self.session_units() {
            for (id, _) in units.all().await.unwrap_or_default() {
                let Some(me) = self.me.upgrade() else { return };
                stopping.spawn_local(async move {
                    let stopped = match me.session_units() {
                        Ok(units) => units.stop(&id).await,
                        Err(error) => Err(error),
                    };
                    if let Err(error) = stopped {
                        tracing::warn!(session = id, why = error.why(), "a session's front is ended with the program");
                    }
                });
            }
        }
        let all_stopped = async { while stopping.join_next().await.is_some() {} };
        let Some(soft) = soft else { return all_stopped.await };
        if tokio::time::timeout_at(tokio::time::Instant::from_std(soft), all_stopped).await.is_err() {
            tracing::warn!("the quit's deadline came: what still runs is ended");
            stopping.abort_all();
            if let Err(error) = self.instances.end_all().await {
                tracing::warn!(why = error.why(), "what still ran at the quit's deadline was not all ended");
            }
        }
    }

    // ---- addresses

    async fn elsewhere(&self) -> Result<Vec<Subnet>, EngineError> {
        let mut elsewhere = self.instances.other_subnets().await?;
        let table = blocking(|| std::fs::read_to_string("/proc/net/route")).await.unwrap_or_default();
        let ours: Vec<Subnet> = self.ours();
        elsewhere.extend(routed(&table).into_iter().filter(|subnet| !ours.contains(subnet)));
        // A wide route that holds the whole pool, a VPN's of `10.0.0.0/8` for one, leaves nothing else to give.
        Ok(elsewhere)
    }

    fn ours(&self) -> Vec<Subnet> {
        let routes = self.allocator.borrow();
        let preparing = self.preparation_subnets.borrow();
        routes.held().chain(preparing.values().copied()).collect()
    }

    fn pool(&self) -> Result<Subnet, EngineError> {
        self.config.pool().map_err(EngineError::Refused)
    }

    /// The range of an environment: what it was given first, for life.
    async fn subnet(&self, id: &str) -> Result<Subnet, EngineError> {
        let (pool, elsewhere) = (self.pool()?, self.elsewhere().await?);
        let given = self.allocator.borrow_mut().give(id, pool, &elsewhere);
        given.ok_or_else(|| EngineError::Refused(format!("{pool} has no range left for another application")))
    }

    /// Closes what no instance may reach. An instance is made only while this holds.
    async fn close_addresses(&self) -> Result<(), EngineError> {
        let closed = Closed {
            pool: Some(self.pool()?),
            networks: self.instances.control_plane_subnets().await?,
            // What forwards to it is believed.
            ports: self.config.proxy.behind.iter().map(|behind| behind.listen.port()).collect(),
            admitted: vec![0, caddy::proxy_files::PROXY_USER],
            forwarding: self.instances.forwarding(),
        };
        self.filtering.close(closed).await.map_err(|why| {
            EngineError::Refused(format!(
                "link-local addresses cannot be closed to applications, nor can their own lead to them ({why}): the \
                 agent takes CAP_NET_ADMIN and a kernel with nf_tables and its NAT"
            ))
        })
    }

    /// Puts in force at once what somebody else undid of the packet filter.
    async fn keep_filtered(self: Rc<Self>) {
        loop {
            let restored = match self.filtering.touched().await {
                Ok(()) => self.filtering.restore().await,
                Err(why) => Err(why),
            };
            let pause = match restored {
                Ok(()) => FILTER_PAUSE,
                Err(why) => {
                    tracing::error!(why, "what somebody else undid of the packet filter is not restored");
                    RECONCILE
                }
            };
            tokio::time::sleep(pause).await;
        }
    }

    /// Has exactly the claimants the ledger's present claims name reach the offerings that run here, each from the
    /// range it has now. With `of`, the environment it is done for, a failure that is of other networks alone is none.
    async fn admit_claimants(&self, of: Option<&str>) -> Result<(), EngineError> {
        let Some(claimants) = &self.claimants else { return Ok(()) };
        let mut said = self.admitted.lock().await;
        let admitted: Admitted = {
            let (holdings, allocator) = (self.holdings()?, self.allocator.borrow());
            let slots = self.relay_slots.borrow();
            let claimant = |offering: &str, id: String| {
                let range = allocator.of(&id)?;
                let relay = slots.get(&id).and_then(|slots| range.slot(*slots.get(offering)?));
                Some((id, Claimant { range, relay }))
            };
            let of = |offering: String, ids: BTreeSet<String>| {
                let claimants = ids.into_iter().filter_map(|id| claimant(&offering, id)).collect();
                (offering, claimants)
            };
            holdings.claimants().into_iter().map(|(offering, ids)| of(offering, ids)).collect()
        };
        // Relays say themselves what of it is a change.
        let another = *said != admitted && claimants.relays().is_none();
        if another {
            self.faults.reached("claimants.admitting").await;
        }
        // Said again where it is the same: somebody else may have undone it.
        if let Err(not) = claimants.admit(admitted.clone()).await {
            if of.is_some_and(|of| !not.concerns(of)) {
                return Ok(());
            }
            let NotAdmitted { why, .. } = not;
            return Err(EngineError::Unavailable(format!("claimants cannot be let to an offering: {why}")));
        }
        if another {
            *said = admitted;
            self.faults.reached("claimants.admitted").await;
        }
        Ok(())
    }

    /// What leads claimants here in the packet filter's place, where it does not lead them.
    fn relays(&self) -> Option<&ClaimRelays> {
        self.claimants.as_ref()?.relays()
    }

    /// Takes which slots an environment's record reserves for relays.
    fn note_relay_slots(&self, id: &str, run: &Run) {
        let mut slots = self.relay_slots.borrow_mut();
        match run.relay_slots.is_empty() {
            true => drop(slots.remove(id)),
            false => drop(slots.insert(id.to_owned(), run.relay_slots.clone())),
        }
    }

    /// An address as the packet filter leads it, and where a relay leads claimants instead, where one does.
    fn apart(&self, mut service: Service) -> (Service, BTreeMap<u16, Claimed>) {
        let relayed = self.relays().map(|_| std::mem::take(&mut service.claimed));
        (service, relayed.unwrap_or_default())
    }

    /// Takes how an offering's environment stands; `None` for one that is none, or is gone.
    fn note_offered(&self, id: &str, view: Option<OfferingView>) {
        let before = match view.clone() {
            Some(view) => self.offered.borrow_mut().insert(id.to_owned(), view),
            None => self.offered.borrow_mut().remove(id),
        };
        let changed = self.offered_changed.borrow().clone();
        if let Some(changed) = changed.filter(|_| before != view) {
            changed(id);
        }
    }

    // ---- routes

    /// Puts the routes of an environment in force, and answers once they are.
    async fn route(&self, id: &str, routes: Vec<EdgeRoute>) -> Result<(), EdgeError> {
        let before = match routes.is_empty() {
            true => self.routes.borrow_mut().remove(id),
            false => self.routes.borrow_mut().insert(id.to_owned(), routes),
        };
        let done = self.apply_routes().await;
        if matches!(done, Err(EdgeError::Refused(_))) {
            // Refused for what this one changed: the others' are handed over without it.
            let mut routes = self.routes.borrow_mut();
            match before {
                Some(before) => drop(routes.insert(id.to_owned(), before)),
                None => drop(routes.remove(id)),
            }
        }
        done
    }

    async fn apply_routes(&self) -> Result<(), EdgeError> {
        let turn = self.route_turn.lock().await;
        let control_plane = self.control_plane_hosts()?;
        let routes = self.routes.borrow().values().flatten().cloned().collect();
        let wanted = RouteTable { routes, sessions: None, control_plane: Vec::new() };
        let forwarded = self.forward_routes();
        let routes = table_of(&wanted.routes, &forwarded);
        let table = RouteTable { routes, sessions: self.sessions_route(), control_plane };
        let done = self.edge.apply(&table).await;
        match &done {
            Ok(()) => {
                self.note_led(&wanted);
                *self.applied.borrow_mut() = Some(wanted);
                // A leaving forward the table no longer carries is done with: the environment's own routes took
                // its addresses in this very load.
                self.forwards.borrow_mut().retain(|_, forward| {
                    !forward.leaving || forward.routes.iter().any(|route| forwarded.contains(route))
                });
                *self.applied_forwards.borrow_mut() = forwarded;
            }
            Err(EdgeError::Refused(why)) => {
                // A forward whose routes were not in force before is left out, and says why once it is decided.
                let in_force = self.applied_forwards.borrow().clone();
                for forward in self.forwards.borrow_mut().values_mut() {
                    if forward.refusal.is_none() && forward.routes.iter().any(|route| !in_force.contains(route)) {
                        forward.refusal = Some(why.clone());
                    }
                }
            }
            Err(EdgeError::Unreachable(_)) => {}
        }
        drop(turn);
        done
    }

    /// Notes since when each endpoint a route leads to itself is in force, and forgets those it no longer leads to.
    fn note_led(&self, table: &RouteTable) {
        let at = now();
        let mut led = self.edge_led.borrow_mut();
        let mut now_led = BTreeMap::new();
        for route in &table.routes {
            if let edge::Upstreams::Instances { endpoints, .. } = &route.upstreams {
                for endpoint in endpoints {
                    let key = (route.environment_id.clone(), *endpoint);
                    let since = led.get(&key).copied().unwrap_or(at);
                    now_led.insert(key, since);
                }
            }
        }
        *led = now_led;
    }

    /// Since when an environment's routed port has led, in force, to an endpoint: by the packet filter's
    /// service, or where routes lead to instances themselves, by the edge's table.
    pub(crate) fn led_since(&self, environment_id: &str, port: u16, endpoint: SocketAddrV4) -> Option<i64> {
        match self.host {
            true => self.edge_led.borrow().get(&(environment_id.to_owned(), SocketAddr::V4(endpoint))).copied(),
            false => self.filtering.led_since(environment_id, port, endpoint),
        }
    }

    /// The routes of every forward the edge has not refused, a leaving one's while it is still wanted.
    fn forward_routes(&self) -> Vec<EdgeRoute> {
        let (forwards, routes) = (self.forwards.borrow(), self.routes.borrow());
        let holdings = self.holdings().ok();
        let present = |id: &str| {
            holdings.as_ref().and_then(|holdings| holdings.environments.get(id)).is_some_and(|head| head.present)
        };
        forwards
            .iter()
            .filter(|(id, forward)| {
                let own = routes.get(*id).map(Vec::as_slice).unwrap_or_default();
                forward.refusal.is_none() && forward.still_wanted(present(id), own)
            })
            .flat_map(|(_, forward)| forward.routes.clone())
            .collect()
    }

    /// Takes forwards the ledger holds now, and puts the table in force.
    async fn take_forwards(self: Rc<Self>, ids: Vec<String>) {
        for id in &ids {
            self.take_forward(id).await;
        }
        self.faults.reached("forward.taken").await;
        if let Err(error) = self.apply_routes().await {
            tracing::warn!(why = error.why(), "the routes are not in force");
        }
        self.changed();
    }

    async fn take_forward(self: &Rc<Self>, id: &str) {
        let Ok(holdings) = self.holdings() else { return };
        let item = match holdings.forward(id).await {
            Ok(item) => present(item),
            Err(error) => {
                tracing::warn!(forward = id, %error, "a forward cannot be read");
                return;
            }
        };
        let Some(item) = item else {
            // Make-before-break: it goes in the load that first carries the environment's own routes.
            if let Some(forward) = self.forwards.borrow_mut().get_mut(id) {
                forward.leaving = true;
            }
            return;
        };
        let before = self.forwards.borrow().get(id).cloned();
        if before.as_ref().is_some_and(|before| before.generation == item.generation && !before.leaving) {
            return;
        }
        let forwarded = Forwarded::of(&item, before.as_ref());
        self.forwards.borrow_mut().insert(id.to_owned(), forwarded);
        self.ask_edge(id);
    }

    /// Asks a forward's edge who this machine is to it, unless that is being asked.
    fn ask_edge(self: &Rc<Self>, id: &str) {
        let edge = {
            let mut forwards = self.forwards.borrow_mut();
            let Some(forward) = forwards.get_mut(id) else { return };
            if forward.probe.asking {
                return;
            }
            forward.probe.asking = true;
            forward.edge.clone()
        };
        let (me, id) = (Rc::clone(self), id.to_owned());
        spawn_local(async move {
            let answered = forwards::probe(&edge).await;
            if let Some(forward) = me.forwards.borrow_mut().get_mut(&id).filter(|forward| forward.edge == edge) {
                forward.probe.asking = false;
                match answered {
                    Ok(from) => (forward.probe.from, forward.probe.why) = (Some(from), None),
                    Err(why) => {
                        tracing::warn!(forward = id, why, "a forward's edge does not answer");
                        (forward.probe.from, forward.probe.why) = (None, Some(why));
                    }
                }
            }
            me.changed();
        });
    }

    /// Holds every forward the ledger holds, and asks each edge again.
    async fn tend_forwards(self: &Rc<Self>) {
        let Ok(holdings) = self.holdings() else { return };
        let present: BTreeSet<String> =
            holdings.forwards.all().into_iter().filter(|(_, head)| head.present).map(|(id, _)| id).collect();
        for (id, forward) in self.forwards.borrow_mut().iter_mut() {
            forward.leaving |= !present.contains(id);
        }
        for id in &present {
            self.take_forward(id).await;
            self.ask_edge(id);
        }
    }

    /// Why one of an environment's own addresses is not answered and never will be.
    fn refused(&self, routes: &[EdgeRoute]) -> Option<String> {
        let refused = |route: &EdgeRoute| {
            let status = self.edge.status(&route.environment_id, &route.need, &route.at)?;
            (status.routing == RoutingState::Refused).then(|| status.message.unwrap_or_default())
        };
        routes.iter().filter(|route| route.r#use == RouteUse::Address).find_map(refused)
    }

    /// Whether the routes of an environment are in force as they are: as this program put them, or, before it
    /// put any, as `recorded` says they were ([`run::fingerprint`]).
    fn routed(&self, id: &str, routes: &[EdgeRoute], recorded: Option<&str>) -> bool {
        match self.applied.borrow().as_ref() {
            Some(table) => table.routes.iter().filter(|route| route.environment_id == id).eq(routes),
            None => recorded == Some(run::fingerprint(routes).as_str()),
        }
    }

    /// The environments whose requests may be held now.
    async fn holding(&self) -> Vec<Holder> {
        let Ok(holdings) = self.holdings() else { return Vec::new() };
        let mut holding = Vec::new();
        for (id, head) in holdings.environments.all() {
            if !head.present {
                continue;
            }
            let read = async {
                let present = match holdings.environment(&id).await? {
                    Some(DesiredEnvironment::Present(present)) => present,
                    _ => return Ok(None),
                };
                let run: Option<Run> = read_document(holdings.ledger(), Kind::Run, &id).await?;
                let Some(run) = run else { return Ok(None) };
                let (at, window) = (now(), self.edge.retry_window());
                let led = |port, endpoint| self.led_since(&id, port, endpoint);
                let reached = run.unanswered_since.and_then(|since| run.reached(since, led));
                if run.holding_until(&present, at, reached, window).is_some() {
                    return Ok(Some(run.routed));
                }
                // Its requests are held from when a final round of its volume was named to it until its address has
                // led to an instance that listens for the edge's retry window.
                let named = self.final_round_named(&run).await;
                let receiving = run.holding_received(&present, named, at, run.reached(0, led), window);
                Ok::<_, crate::ledger::LedgerError>(receiving.then_some(run.routed))
            };
            match read.await {
                Ok(Some(routed)) => holding.push(Holder { environment_id: id, routed }),
                Ok(None) => {}
                // Not known to hold, so nothing waits for it.
                Err(error) => tracing::warn!(environment = id, %error, "whether requests for it are held is not known"),
            }
        }
        holding
    }

    // ---- scale to zero

    /// Whether an environment scales to zero here.
    fn scales(&self, environment: &PresentEnvironment) -> bool {
        self.instances.scales_to_zero() && in_force(&self.config, environment)
    }

    /// The ports whose connections start what is made of a closure, by its contract.
    async fn wakeable_ports(&self, closure: &ClosureReference) -> Result<Rc<Vec<String>>, String> {
        if let Some(ports) = self.wakeable.borrow().get(&closure.digest) {
            return Ok(Rc::clone(ports));
        }
        let ports = Rc::new(wakeable_ports(&self.contract(closure).await?.inputs));
        self.wakeable.borrow_mut().insert(closure.digest.clone(), Rc::clone(&ports));
        Ok(ports)
    }

    /// What the contract of a closure says. Where the ledger lacks it, it is read from the closure, which is fetched
    /// where it is not there, and kept again. A version of which it cannot be told declares nothing to nobody: what
    /// needs it is tried again.
    async fn contract(&self, closure: &ClosureReference) -> Result<ApplicationContract, String> {
        let why = |error: EngineError| error.why().to_owned();
        let holdings = self.holdings().map_err(why)?;
        let id = contract_id(&closure.digest).ok_or_else(|| "a digest is none".to_owned())?;
        let kept = || read_document(holdings.ledger(), Kind::Contract, &id);
        if let Some(contract) = kept().await.map_err(|error| error.to_string())? {
            return Ok(contract);
        }
        let _fetching = self.fetches();
        let session = self.session().map_err(why)?;
        self.held_closure(&session, closure).await.map_err(|error| error.why().to_owned())?;
        let kept = kept().await.map_err(|error| error.to_string())?;
        kept.ok_or_else(|| "the contract of its closure is not kept".to_owned())
    }

    /// Has the activator listen for the ports of an environment that a connection starts it by and that have an
    /// address, each where the record says it is, for the life of its name; one that something else of the machine
    /// listens at is given up for another, in the record before it is used. Where it listens, by name.
    async fn activate(
        &self,
        environment: &PresentEnvironment,
        run: &mut Run,
    ) -> Result<BTreeMap<String, SocketAddr>, String> {
        let id = environment.environment_id.as_str();
        let mut names = BTreeSet::new();
        for version in [&run.serving, &run.rolling].into_iter().flatten() {
            let ports = self.wakeable_ports(&version.deployment.closure).await?;
            names.extend(ports.iter().filter(|name| run.service_ports.contains_key(*name)).cloned());
        }
        let mut at = self.activator.listens(id);
        at.retain(|name, _| names.contains(name));
        let missing: Vec<String> = names.into_iter().filter(|name| !at.contains_key(name)).collect();
        if !missing.is_empty() {
            let had = missing.iter().filter_map(|name| Some((name.clone(), *run.activator_ports.get(name)?))).collect();
            let start = ports::start_within(&ACTIVATOR_PORTS);
            let given = self.activator_ports.borrow_mut().keep(id, &had, &missing, start, ports::free);
            let given = given.ok_or("no loopback port is left for the activator to listen at")?;
            if given != had {
                run.activator_ports.extend(given.clone());
                let holdings = self.holdings().map_err(|error| error.why().to_owned())?;
                let kept = write_document(holdings.ledger(), Kind::Run, id, run).await;
                kept.map_err(|error| error.to_string())?;
                self.faults.reached("activator.recorded").await;
            }
            at.extend(given.into_iter().map(|(name, port)| (name, SocketAddr::from((ports::LOOPBACK, port)))));
        }
        let listening = self.activator.listen(id, &at);
        listening.map_err(|error| format!("the activator cannot listen for it: {error}"))?;
        Ok(at)
    }

    /// Has the activator listen for claimants as well, at the ports of theirs it listens for: at the machine's own
    /// address in the environment's range, which its network has to be there for, and which nobody else reaches.
    async fn activate_for_claimants(
        &self,
        environment: &PresentEnvironment,
        run: &Run,
        at: &BTreeMap<String, SocketAddr>,
    ) -> Result<(), String> {
        if self.relays().is_some() {
            // The relay holds theirs.
            return Ok(());
        }
        let id = environment.environment_id.as_str();
        let beside = run.held_for_claimants(environment, at.keys());
        if let (false, Some(subnet)) = (beside.is_empty(), run.subnet) {
            let made = self.instances.ensure_network(&environment::names(environment), subnet).await;
            made.map_err(|error| error.why().to_owned())?;
            self.filtering.gate(id, |port| run.gate(environment, port)).await?;
        }
        let listening = self.activator.listen_beside(id, &beside);
        listening.map_err(|error| format!("the activator cannot listen for its claimants: {error}"))
    }

    /// Whether each of these environments was used since it was asked last: a connection to its address is open, or
    /// was opened meanwhile, or the activator carries one. One of which that cannot be told is used.
    async fn used(&self, ids: &[String]) -> BTreeSet<String> {
        let mut used = self.filtering.used(ids).await.unwrap_or_else(|why| {
            tracing::warn!(why, "whether applications are used cannot be told: they are taken to be");
            ids.iter().cloned().collect()
        });
        used.extend(ids.iter().filter(|id| self.activator.carries(id) | self.callers.used(id)).cloned());
        if let Some(relays) = self.relays() {
            for id in ids {
                // Each is asked, whoever else uses it: what it took counts from when it was.
                if relays.used(id).await {
                    used.insert(id.clone());
                }
            }
        }
        used
    }

    /// Looks, for as long as the agent runs, at which environments nobody uses any more.
    async fn look_for_quiet(self: Rc<Self>) {
        loop {
            tokio::time::sleep(self.scale_to_zero.look_every).await;
            let of = self.environments.borrow();
            let watched: Vec<(String, Rc<Environment>)> =
                of.iter().filter(|(_, one)| one.sleep().watched()).map(|(id, one)| (id.clone(), Rc::clone(one))).collect();
            drop(of);
            let ids: Vec<String> = watched.iter().map(|(id, _)| id.clone()).collect();
            let used = self.used(&ids).await;
            let at = tokio::time::Instant::now();
            for (id, environment) in watched {
                if environment.sleep().looked(used.contains(&id), at) {
                    environment.woken();
                }
            }
        }
    }

    // ---- environments

    fn spawn(&self, id: &str) {
        let Some(me) = self.me.upgrade() else { return };
        let mut environments = self.environments.borrow_mut();
        if let Some(environment) = environments.get(id) {
            environment.asked();
            return;
        }
        let environment = Environment::new(id, me);
        environments.insert(id.to_owned(), Rc::clone(&environment));
        spawn_local(environment.run());
    }

    /// Reads what every environment has before any of them is worked on: a table of routes is whole, and no
    /// range or memory is given twice.
    async fn resume(&self) -> Result<Vec<String>, Refusal> {
        let failed = |error: crate::ledger::LedgerError| Refusal::other(error.to_string());
        let holdings = self.holdings().map_err(|error| Refusal::other(error.why()))?;
        self.load_owners().await.map_err(failed)?;
        // The sessions' ranges are given to no environment.
        if let Err(error) = self.resume_sessions().await {
            tracing::warn!(why = error.why(), "the sessions' networks are not known yet");
        }
        // Where the engine cannot be asked yet, the record is what there is.
        let running: Option<BTreeSet<String>> =
            self.instances.seen(None).await.ok().map(|seen| {
                seen.into_iter().filter(|seen| seen.state == SeenState::Running).map(|seen| seen.id).collect()
            });
        let (mut ids, mut asleep) = (Vec::new(), Vec::new());
        for (id, head) in holdings.environments.all() {
            let run: Option<Run> = read_document(holdings.ledger(), Kind::Run, &id).await.map_err(failed)?;
            if run.is_none() && !head.present {
                // It is gone, with everything of it.
                continue;
            }
            let run = run.unwrap_or_default();
            if let Some(subnet) = run.subnet {
                self.allocator.borrow_mut().hold(&id, subnet);
            }
            self.note_relay_slots(&id, &run);
            if let (Some(relays), Some(_)) = (self.relays(), &run.claim_relay) {
                // It forwards as it did, and is waiting to be spoken to.
                if let Err(error) = relays.open(&id) {
                    tracing::warn!(environment = id, %error, "its claim relay cannot connect");
                }
            }
            for port in run.activator_ports.values() {
                self.activator_ports.borrow_mut().hold(&id, *port);
            }
            let by_slot = run.ports.iter().map(|(key, given)| (run.port_holder(key), given));
            for (holder, given) in by_slot.chain(run.lasting_ports.iter().map(|given| (run::LASTING_PORTS, given))) {
                let holder = format!("environment:{id}:{holder}");
                let mut ports = self.ports.borrow_mut();
                given.ports.values().chain([&given.health]).for_each(|port| ports.hold(&holder, *port));
            }
            if let Some(DesiredEnvironment::Present(present)) = holdings.environment(&id).await.map_err(failed)? {
                let up = |id: &str| running.as_ref().is_none_or(|of| of.contains(id));
                let sleeps = run.asleep.is_some() && self.scales(&present) && !present.suspended;
                let service = match sleeps {
                    // Listened at before its address is led there again.
                    true => {
                        asleep.push(present.clone());
                        None
                    }
                    false => run.service(&present, up),
                };
                if let Some(service) = service {
                    self.filtering.resume(&id, self.apart(service).0);
                }
                let leads = if self.host { Leads::Instances(&up) } else { Leads::Service };
                let routes = run.routes(&present, leads);
                if !routes.is_empty() {
                    self.routes.borrow_mut().insert(id.clone(), routes);
                }
                if let (Some(version), false) = (&run.serving, present.suspended || run.finished.is_some()) {
                    let resources = &version.deployment.resources;
                    let claim = Claim {
                        overhead_mib: self.instances.workload_overhead_mib(),
                        memory_mib: resources.memory_mib,
                        cpu_millicores: resources.cpu_millicores,
                        instances: run.admitted,
                        surges: !run.alone(version),
                        ..Claim::default()
                    };
                    self.admission.borrow_mut().claim(&id, claim);
                }
            }
            ids.push(id);
        }
        // With every record read, no port another environment holds is given to one of these.
        for present in asleep {
            let id = present.environment_id.clone();
            let run: Option<Run> = read_document(holdings.ledger(), Kind::Run, &id).await.map_err(failed)?;
            let mut run = run.unwrap_or_default();
            let at = self.activate(&present, &mut run).await.unwrap_or_else(|why| {
                // It leads nowhere until its own step has it listened for.
                tracing::warn!(environment = id, why, "connections to what sleeps are not held yet");
                BTreeMap::new()
            });
            if let Some(service) = run.service_held(&present, &at) {
                self.filtering.resume(&id, self.apart(service).0);
            }
        }
        // With every range known, and before anything is put in force: a restart changes nothing of who reaches what.
        // A relay goes on by what it was told, and is looked at as the machine is tended.
        if self.relays().is_none() {
            if let Err(error) = self.admit_claimants(None).await {
                tracing::warn!(why = error.why(), "who reaches the offerings here is not known yet");
            }
        }
        Ok(ids)
    }

    /// Everything a version of some environment is made of.
    async fn kept(&self) -> Result<(BTreeSet<String>, BTreeSet<String>), EngineError> {
        let failed = |error: crate::ledger::LedgerError| EngineError::Unavailable(error.to_string());
        let holdings = self.holdings()?;
        let (mut closures, mut runtimes) = (BTreeSet::new(), BTreeSet::new());
        let mut keep = |closure: &str, runtime: &Runtime| {
            closures.insert(closure.to_owned());
            runtimes.extend(self.instances.runtime_name(runtime));
        };
        for (id, head) in holdings.environments.all() {
            let run: Option<Run> = read_document(holdings.ledger(), Kind::Run, &id).await.map_err(failed)?;
            for version in run.iter().flat_map(|run| [&run.serving, &run.rolling]).flatten() {
                keep(&version.deployment.closure.digest, &version.deployment.runtime);
            }
            if !head.present {
                continue;
            }
            if let Some(DesiredEnvironment::Present(present)) = holdings.environment(&id).await.map_err(failed)? {
                if let Some(deployment) = &present.deployment {
                    keep(&deployment.closure.digest, &deployment.runtime);
                }
                for retained in &present.retained {
                    keep(&retained.closure.digest, &retained.runtime);
                }
            }
        }
        // What a session's apps and session agent run on, while it is there.
        for (id, head) in holdings.sessions.all() {
            if !head.present {
                continue;
            }
            if let Some(DesiredSession::Present(present)) = holdings.session(&id).await.map_err(failed)? {
                let of_agent = present.agent.iter().map(|agent| &agent.runtime);
                let all = present.apps.iter().map(|app| &app.runtime).chain(of_agent);
                runtimes.extend(all.filter_map(|runtime| self.instances.runtime_name(runtime)));
            }
        }
        Ok((closures, runtimes))
    }

    /// What has been fetched so far, while nothing is being fetched.
    fn quiet(&self) -> Option<u64> {
        (self.fetching.get() == 0).then(|| self.fetched.get())
    }

    /// Lets go of what no version is made of any more, while nothing is being fetched. What there is is listed first
    /// and judged after, so nothing fetched since is taken for what nothing names.
    async fn collect(&self) -> Result<(), EngineError> {
        if self.fetching.get() > 0 {
            return Ok(());
        }
        let failed = |error: crate::ledger::LedgerError| EngineError::Unavailable(error.to_string());
        let unread = |error: std::io::Error| EngineError::Unavailable(error.to_string());
        let holdings = self.holdings()?;
        let ledger = holdings.ledger();
        let there = self.closures.there().await.map_err(unread)?;
        let contracts = ledger.ids(Kind::Contract).await.map_err(failed)?;
        let Some(quiet) = self.quiet() else { return Ok(()) };
        let (closures, runtimes) = self.kept().await?;
        if self.quiet() != Some(quiet) {
            return Ok(());
        }
        // Nothing is awaited from that judgement to the closures' leaving their names.
        let retired = self.closures.retire(&closures, there).map_err(unread)?;
        self.wakeable.borrow_mut().retain(|digest, _| closures.contains(digest));
        self.closures.sweep(retired).await.map_err(unread)?;
        let kept: BTreeSet<String> = closures.iter().filter_map(|digest| contract_id(digest)).collect();
        for id in contracts.iter().filter(|id| !kept.contains(*id)) {
            if self.quiet() != Some(quiet) {
                return Ok(());
            }
            ledger.remove(Kind::Contract, id).await.map_err(failed)?;
        }
        if self.quiet() != Some(quiet) {
            return Ok(());
        }
        self.instances.retain_runtimes(&runtimes).await?;
        self.release_owners().await
    }

    /// Has what each environment's earlier versions are made of, so that going back to one needs no network.
    async fn retain(&self) -> Result<(), EngineError> {
        let (holdings, session) = (self.holdings()?, self.session()?);
        for (id, head) in holdings.environments.all() {
            let held = holdings.environment(&id).await;
            let Ok(Some(DesiredEnvironment::Present(present))) = held else { continue };
            if !head.present || present.suspended {
                continue;
            }
            for retained in &present.retained {
                let _fetching = self.fetches();
                let had = self.held_closure(&session, &retained.closure).await;
                let had = match had {
                    Ok(_) => self.instances.load_runtime(&session, &retained.runtime).await.map(drop),
                    Err(error) => Err(error),
                };
                if let Err(error) = had {
                    tracing::info!(environment = id, why = error.why(), "an earlier version is not kept yet");
                }
            }
        }
        Ok(())
    }

    /// A closure, fetched where it is not there yet, its contract kept in the ledger beside what names it.
    pub(crate) async fn held_closure(
        &self,
        session: &Session,
        closure: &ClosureReference,
    ) -> Result<PathBuf, MaterialError> {
        let unavailable = |why: String| MaterialError::Unavailable(why);
        let (path, unpacked) = self.closures.fetched(session, closure).await?;
        let holdings = self.holdings().map_err(|error| unavailable(error.why().to_owned()))?;
        let id = contract_id(&closure.digest).ok_or_else(|| MaterialError::Refused("a digest is none".to_owned()))?;
        let contract = match unpacked {
            Some((_, contract)) => Some(contract),
            None => match holdings.ledger().read(Kind::Contract, &id).await {
                Ok(Some(_)) => None,
                // There from before its contract was kept: read this once.
                Ok(None) => {
                    let tree = path.clone();
                    let read = blocking(move || Ok(contract_of(&tree))).await?;
                    Some(read.map_err(|why| MaterialError::Refused(format!("its closure.json {why}")))?)
                }
                Err(error) => return Err(unavailable(error.to_string())),
            },
        };
        if let Some(contract) = contract {
            let written = write_document(holdings.ledger(), Kind::Contract, &id, &contract).await;
            written.map_err(|error| unavailable(error.to_string()))?;
        }
        Ok(path)
    }

    /// Sends each closure the control plane marks missing that this machine holds, once per generation of
    /// the item that names it.
    async fn send_missing(&self) -> Result<(), EngineError> {
        let failed = |error: crate::ledger::LedgerError| EngineError::Unavailable(error.to_string());
        let (holdings, session) = (self.holdings()?, self.session()?);
        for (id, head) in holdings.environments.all() {
            let held = holdings.environment(&id).await.map_err(failed)?;
            let Some(DesiredEnvironment::Present(present)) = held.filter(|_| head.present) else { continue };
            let deployed = present.deployment.iter().map(|deployment| &deployment.closure);
            for closure in deployed.chain(present.retained.iter().map(|retained| &retained.closure)) {
                let sent = self.missing_sent.borrow().get(&closure.key).is_some_and(|sent| *sent >= present.generation);
                if !closure.missing || sent || !self.closures.holds(&closure.digest) {
                    continue;
                }
                let _fetching = self.fetches();
                match self.closures.send(&session, closure).await {
                    Ok(()) => drop(self.missing_sent.borrow_mut().insert(closure.key.clone(), present.generation)),
                    Err(error) => tracing::warn!(
                        environment = id,
                        why = error.why(),
                        "a closure the control plane lacks was not sent"
                    ),
                }
            }
        }
        Ok(())
    }

    /// Nothing is collected while this is held.
    fn fetches(&self) -> Fetching {
        self.fetching.set(self.fetching.get() + 1);
        self.fetched.set(self.fetched.get() + 1);
        Fetching(self.me.clone())
    }

    /// Keeps the machine itself as it has to be, now and then.
    async fn tend(self: Rc<Self>) {
        loop {
            if let Ok(found) = self.instances.find().await {
                let other = *self.found.borrow() != found;
                *self.found.borrow_mut() = found;
                if other {
                    self.changed();
                }
            }
            if let Err(error) = self.close_addresses().await {
                tracing::error!(why = error.why(), "addresses that are to be closed are open");
            }
            if let Err(error) = self.admit_claimants(None).await {
                tracing::error!(why = error.why(), "who reaches the offerings here is not as the claims say");
            }
            self.tend_forwards().await;
            if let Err(error) = self.apply_routes().await {
                tracing::warn!(why = error.why(), "the routes are not in force");
            }
            self.tend_volumes().await;
            tokio::select! {
                () = self.tend.notified() => {}
                () = tokio::time::sleep(RECONCILE) => {}
            }
        }
    }

    /// Keeps what versions are made of as it has to be, which may wait for a network that is not there.
    async fn tend_versions(self: Rc<Self>) {
        loop {
            if let Err(error) = self.collect().await {
                tracing::warn!(why = error.why(), "what no version is made of any more is there still");
            }
            if let Err(error) = self.retain().await {
                tracing::warn!(why = error.why(), "earlier versions are not looked after");
            }
            if let Err(error) = self.send_missing().await {
                tracing::warn!(why = error.why(), "closures the control plane lacks are not sent");
            }
            tokio::select! {
                () = self.versions.notified() => {}
                () = tokio::time::sleep(RECONCILE) => {}
            }
        }
    }

    // ---- volumes

    async fn tend_volumes(self: &Rc<Self>) {
        let Ok(holdings) = self.holdings() else { return };
        for (id, head) in holdings.volumes.all() {
            // What was removed, and nobody asks about, is done with.
            if !head.present && !head.listed && !self.volumes.exists(&id) {
                continue;
            }
            let held = match holdings.volume(&id).await {
                Ok(held) => held,
                Err(error) => {
                    tracing::error!(volume = id, error = %error, "a volume's record cannot be read");
                    continue;
                }
            };
            let view = match held {
                None => continue,
                Some(DesiredVolume::Present(volume)) if head.present => {
                    self.tend_copy(&id, volume.copy.as_ref()).await;
                    self.present_volume(&id, volume.copy.as_ref()).await
                }
                Some(_) => {
                    if let Err(why) = self.forget_copy(&id).await {
                        tracing::warn!(volume = id, why, "what a volume's copy left is there still");
                    }
                    self.absent_volume(&id).await
                }
            };
            let before = self.volume_views.borrow_mut().insert(id, view.clone());
            if before.as_ref() != Some(&view) {
                self.changed();
            }
        }
    }

    async fn present_volume(&self, id: &str, copy: Option<&telo_agent_protocol::VolumeCopy>) -> VolumeView {
        let made = match self.volume_owner(id).await {
            Ok(owner) => self.volumes.ensure(id, owner).await,
            Err(error) => Err(std::io::Error::other(error.why().to_owned())),
        };
        let directory = Some(self.volumes.path(id).display().to_string());
        let (state, outcome) = match made {
            Ok(_) => (VolumeState::Ready, None),
            Err(error) => (VolumeState::Failing, Some(storage_unavailable(error.to_string()))),
        };
        let Some(copy) = copy else {
            return VolumeView { state, capacity_mib: None, used_mib: None, directory, outcome, copy: None };
        };
        let record = self.copy_record(id).await.unwrap_or_else(|why| {
            tracing::warn!(volume = id, why, "a volume's copy cannot be read");
            None
        });
        let (used_mib, refused) = copies::used_and_refused(copy, record.as_ref());
        let copied = Some(copies::copy_view(copy, record.as_ref()));
        VolumeView { state, capacity_mib: None, used_mib, directory, outcome: outcome.or(refused), copy: copied }
    }

    async fn absent_volume(&self, id: &str) -> VolumeView {
        let mounted = match self.mounted(id).await {
            Ok(mounted) => mounted,
            Err(error) => {
                let outcome = Some(storage_unavailable(error.why().to_owned()));
                return VolumeView {
                    state: VolumeState::Deleting,
                    capacity_mib: None,
                    used_mib: None,
                    directory: None,
                    outcome,
                    copy: None,
                };
            }
        };
        let (state, outcome) = if mounted {
            let message = "The volume is mounted by what runs, and is deleted once it is not.";
            (VolumeState::Deleting, Some(self::outcome(OutcomeCode::StorageUnavailable, message, None)))
        } else {
            match self.volumes.destroy(id).await {
                Ok(()) => (VolumeState::Absent, None),
                Err(error) => (VolumeState::Deleting, Some(storage_unavailable(error.to_string()))),
            }
        };
        VolumeView { state, capacity_mib: None, used_mib: None, directory: None, outcome, copy: None }
    }

    /// Whether something that runs, or is being made to, has the volume.
    async fn mounted(&self, volume: &str) -> Result<bool, EngineError> {
        let failed = |error: crate::ledger::LedgerError| EngineError::Unavailable(error.to_string());
        let holdings = self.holdings()?;
        for id in holdings.ledger().ids(Kind::Run).await.map_err(failed)? {
            let run: Option<Run> = read_document(holdings.ledger(), Kind::Run, &id).await.map_err(failed)?;
            let mut versions =
                run.iter().flat_map(|run| [&run.serving, &run.rolling].into_iter().flatten().chain(&run.leaving));
            let of = |version: &run::Version| version.deployment.mounts.iter().any(|mount| mount.volume_id == volume);
            if versions.any(of) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Destroys every volume of an environment that is purged.
    async fn purge(&self, environment: &str) -> Result<(), EngineError> {
        let failed = |error: crate::ledger::LedgerError| EngineError::Unavailable(error.to_string());
        let holdings = self.holdings()?;
        for (id, head) in holdings.volumes.all() {
            let Some(DesiredVolume::Present(volume)) = holdings.volume(&id).await.map_err(failed)? else { continue };
            if !head.present || volume.environment_id != environment {
                continue;
            }
            holdings.forget_volume(&id).await.map_err(failed)?;
            self.volumes.destroy(&id).await.map_err(|error| EngineError::Unavailable(error.to_string()))?;
        }
        Ok(())
    }

    fn capabilities(&self) -> BTreeMap<String, Capability> {
        let available =
            |message: &str| Capability { status: CapabilityStatus::Available, code: None, message: message.to_owned() };
        let mut capabilities = BTreeMap::new();
        capabilities.insert("logs".to_owned(), available(self.instances.output_kept()));
        let routing = match self.edge.facts().unavailable {
            None => available("Public addresses are answered."),
            Some(why) => Capability {
                status: CapabilityStatus::Unavailable,
                code: Some("routing_unavailable".to_owned()),
                message: why,
            },
        };
        capabilities.insert("routing".to_owned(), routing);
        capabilities.insert("machinePorts".to_owned(), machine_ports(&self.edge.facts()));
        capabilities
    }

    fn disk(&self) -> Option<Disk> {
        let space = crate::platform::space(&self.state).ok()??;
        Some(Disk { total_mib: space.total / (1024 * 1024), free_mib: space.free / (1024 * 1024) })
    }
}

/// Why a route at a port of the machine is not answered behind the operator's own proxy.
pub const NO_PORT_BEHIND_A_PROXY: &str = "Behind a proxy of the operator's own there is no port of this machine to answer at.";

/// Capability `machinePorts`: behind the operator's own proxy no record points at this machine, so none of its
/// ports is an address.
fn machine_ports(edge: &EdgeFacts) -> Capability {
    match edge.routing_addresses {
        Some(_) => Capability {
            status: CapabilityStatus::Available,
            code: None,
            message: "A need with no base domain is given a port of this machine.".to_owned(),
        },
        None => Capability {
            status: CapabilityStatus::Unavailable,
            code: Some("routing_unavailable".to_owned()),
            message: NO_PORT_BEHIND_A_PROXY.to_owned(),
        },
    }
}

/// A number within what is said of it.
fn least(of: u64, within: [Option<u64>; 2]) -> u64 {
    within.into_iter().flatten().fold(of, u64::min)
}

fn storage_unavailable(detail: String) -> telo_agent_protocol::Outcome {
    outcome(OutcomeCode::StorageUnavailable, "The volume's directory is not to be had.", Some(detail))
}

/// What the edge asks the machine while a load waits.
struct MachineHolders(Weak<Machine>);

impl Holders for MachineHolders {
    fn holding(&self) -> Work<'_, Vec<Holder>> {
        Box::pin(async {
            match self.0.upgrade() {
                Some(machine) => machine.holding().await,
                None => Vec::new(),
            }
        })
    }

    fn newest(&self) -> Option<RouteTable> {
        let machine = self.0.upgrade()?;
        let control_plane = machine.control_plane_hosts().ok()?;
        let wanted: Vec<EdgeRoute> = machine.routes.borrow().values().flatten().cloned().collect();
        let routes = table_of(&wanted, &machine.forward_routes());
        Some(RouteTable { routes, sessions: machine.sessions_route(), control_plane })
    }

    fn waited(&self) {
        if let Some(machine) = self.0.upgrade() {
            machine.load_waited.set(Some(now()));
        }
    }
}

struct Fetching(Weak<Machine>);

impl Drop for Fetching {
    fn drop(&mut self) {
        if let Some(machine) = self.0.upgrade() {
            machine.fetching.set(machine.fetching.get().saturating_sub(1));
        }
    }
}

/// The settings every driver on a machine takes.
pub fn settings_schema() -> Map<String, Value> {
    let whole = |description: &str| json!({ "description": description, "type": "integer", "minimum": 1 });
    let schema = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "memoryMiB": whole("Memory of all applications together; what the machine has where it is left out."),
            "instance": {
                "description": "What one instance may be given.",
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "cpuMillicores": whole("Its CPU; what the machine has where it is left out."),
                },
            },
            "preparation": {
                "description": "What preparing one version may take.",
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "timeoutSeconds": whole("How long it may take."),
                    "memoryMiB": whole("Its memory."),
                    "cpuMillicores": whole("Its CPU."),
                },
            },
        },
    });
    schema.as_object().cloned().unwrap_or_default()
}

impl Driver for Machine {
    fn facts(&self) -> Facts {
        let (name, label, requirements) = self.instances.describe();
        let found = self.found.borrow().clone();
        let edge = self.edge.facts();
        let session_capabilities = self.session_capabilities(&edge);
        let share_capability = self.share_capability(&edge);
        let (memory_mib, cpu_millicores, instances) = self.admission.borrow().allocated();
        let room = self.room();
        let both = || vec![VolumeAccess::SingleWriter, VolumeAccess::Shared];
        let mut capacity = found.capacity;
        capacity.memory_mib = room.memory_mib;
        capacity.instance = InstanceCapacity { cpu_millicores: room.cpu_millicores, memory_mib: room.memory_mib };
        Facts {
            driver: DriverFacts {
                name: name.to_owned(),
                label: label.to_owned(),
                settings_schema: Some(settings_schema()),
                requirements,
            },
            engine: Some(found.engine),
            machine: found.machine,
            platform: Some(found.platform),
            capacity,
            allocated: Allocated { cpu_millicores, memory_mib, instances },
            disk: self.disk(),
            limits: self.config.limits.clone(),
            routing_addresses: edge.routing_addresses,
            edge: edge.edge,
            ca_sha256: edge.ca_sha256,
            storage_offerings: vec![StorageOffering {
                id: "directory".to_owned(),
                name: "Directory".to_owned(),
                access: both(),
                default_for: both(),
                expandable: true,
                guarantee: StorageGuarantee::SingleMachine,
                performance: StoragePerformance::Standard,
            }],
            capabilities: {
                let mut capabilities = self.capabilities();
                capabilities.extend(session_capabilities);
                capabilities.extend([share_capability]);
                capabilities
            },
            certificate_hosts: edge.certificate_hosts,
            refused_hosts: edge.refused_hosts,
            details: Map::new(),
            // Each environment and session has a user, a network and a root of its own; on the machine's own
            // loopback and files, as its user, none of them has.
            isolated: Some(!self.host),
            sessions: Some(self.session_facts()),
            edge_intermediate_csr: edge.intermediate_csr,
            supplied_needs: None,
            // Behind a proxy, where the operator says that proxy answers; else the edge's own, https on 443.
            public_listener: Some(
                self.config.proxy.behind.as_ref().map_or_else(PublicListener::https, |behind| behind.public_listener.clone()),
            ),
        }
    }

    fn check(&self) -> Work<'_, Vec<CheckResult>> {
        Box::pin(async {
            let mut results = self.instances.check().await;
            let result = |code: &str, failure: Option<String>, message: &str| CheckResult {
                code: code.to_owned(),
                status: if failure.is_some() { CheckStatus::Fail } else { CheckStatus::Pass },
                message: failure.unwrap_or_else(|| message.to_owned()).chars().take(1000).collect(),
            };
            let closed = self.close_addresses().await.err().map(|error| error.why().to_owned());
            results.push(result("addresses_closed", closed, "Link-local addresses are closed to applications."));
            let mut free = None;
            match self.elsewhere().await {
                Ok(elsewhere) => {
                    let pool = self.pool().ok();
                    let fits = pool.and_then(|pool| Allocator::default().give("check", pool, &elsewhere));
                    if fits.is_none() {
                        free = Some(format!("{} has no range this machine does not route elsewhere; another can be named in network.pool.", self.config.network.pool));
                    }
                }
                Err(error) => free = Some(error.why().to_owned()),
            }
            results.push(result("addresses_free", free, "There are addresses for applications."));
            results.push(result("uid_range", self.uids_left().await, "There are users for applications."));
            let unknown = self.orphans().await;
            results.push(result("orphans", unknown, "Everything this agent made is something it knows."));
            let routing = self.apply_routes().await.err().map(|error| error.why().to_owned());
            results.push(result("routes", routing, "The routes of this target are in force."));
            let edge = self.edge.facts();
            let faults = (!edge.faults.is_empty()).then(|| edge.faults.join(" "));
            results.push(result("certificates", faults, "The proxy's configuration is in force."));
            results
        })
    }

    fn start(&self, context: Context) -> Work<'_, Result<(), Refusal>> {
        Box::pin(async move {
            // It is started once.
            let of_edge = EdgeContext {
                session: Rc::clone(&context.session),
                changed: Rc::clone(&context.changed),
                holders: Rc::new(MachineHolders(Weak::clone(&self.me))),
            };
            let refused = self.session_settings.borrow().as_ref().and_then(|settings| self.refused_session_settings(settings));
            if let Some(why) = refused {
                return Err(Refusal::other(why));
            }
            let sessions_context = context.clone();
            drop(self.context.set(context));
            let ids = self.resume().await?;
            self.edge.start(of_edge);
            if let Err(error) = self.instances.clear_preparations().await {
                tracing::warn!(why = error.why(), "what a preparation left is there still");
            }
            let preparations = self.state.join("preparations");
            let cleared = blocking(move || remove_tree(&preparations)).await;
            cleared.map_err(|error| Refusal::other(format!("what a preparation left cannot be removed: {error}")))?;
            if let Err(error) = self.close_addresses().await {
                tracing::error!(why = error.why(), "addresses that are to be closed are open");
            }
            let Some(me) = self.me.upgrade() else { return Ok(()) };
            spawn_local(Rc::clone(&self.health).run());
            spawn_local({
                let me = Rc::clone(&me);
                async move {
                    let of = Rc::downgrade(&me);
                    let ended = move |id: &str| {
                        let Some(me) = of.upgrade() else { return };
                        let environment = me.environments.borrow().get(id).cloned();
                        if let Some(environment) = environment {
                            environment.woken();
                        }
                        if let Some(sessions) = &me.sessions {
                            sessions.wake(id);
                        }
                    };
                    me.instances.watch(Rc::new(ended)).await;
                }
            });
            me.tend_volumes().await;
            for id in ids {
                self.spawn(&id);
            }
            if let Some(router) = &self.router {
                router.start(Rc::clone(&sessions_context.changed));
            }
            if let Some(sessions) = &self.sessions {
                sessions.start(sessions_context).await.map_err(Refusal::other)?;
            }
            self.route_shares();
            spawn_local(Rc::clone(&me).keep_filtered());
            if self.instances.scales_to_zero() {
                spawn_local(Rc::clone(&me).look_for_quiet());
            }
            spawn_local(Rc::clone(&me).tend());
            spawn_local(me.tend_versions());
            Ok(())
        })
    }

    fn apply(&self, changed: &Changed) {
        // Before the environments: an environment leaving here is answered by its forward from the same load.
        if let (false, Some(me)) = (changed.forwards.is_empty(), self.me.upgrade()) {
            spawn_local(me.take_forwards(changed.forwards.clone()));
        }
        for id in &changed.environments {
            self.spawn(id);
        }
        if self.relays().is_some() && !changed.need_claims.is_empty() {
            // Whoever claims now has an address in its network reserved for what it claims from.
            self.environments.borrow().values().for_each(|environment| environment.woken());
        }
        let claims = !changed.need_claims.is_empty() || !changed.environments.is_empty();
        if let (true, Some(me)) = (claims && self.claimants.is_some(), self.me.upgrade()) {
            spawn_local(async move {
                if let Err(error) = me.admit_claimants(None).await {
                    // Said again as the machine is tended.
                    tracing::error!(why = error.why(), "who reaches the offerings here is not as the claims say");
                    me.tend.notify_one();
                }
            });
        }
        if !changed.environments.is_empty() {
            // A closure it names may be one the control plane lacks.
            self.versions.notify_one();
        }
        if !changed.volumes.is_empty() {
            self.tend.notify_one();
        }
        if let (false, Some(sessions)) = (changed.sessions.is_empty(), &self.sessions) {
            let (sessions, ids) = (Rc::clone(sessions), changed.sessions.clone());
            spawn_local(async move {
                if let Err(why) = sessions.apply(&ids).await {
                    tracing::error!(why, "sessions that changed are not taken up");
                }
            });
            // What a session's apps run on is kept from now on.
            self.versions.notify_one();
        }
        if !changed.shares.is_empty() {
            self.route_shares();
        }
    }

    fn reconcile(&self) {
        for environment in self.environments.borrow().values() {
            environment.woken();
        }
        self.tend.notify_one();
        if let Some(sessions) = &self.sessions {
            sessions.reconcile();
        }
        if let Some(router) = &self.router {
            router.reconcile();
        }
        self.route_shares();
        if let Some(me) = self.me.upgrade() {
            spawn_local(async move { me.reread_session_settings().await });
        }
    }

    fn environment(&self, id: &str) -> Option<EnvironmentView> {
        let environment = self.environments.borrow().get(id).cloned()?;
        let mut view = environment.view();
        // How routes are answered is the edge's to know, and changes without the rollout; but one the environment
        // never routes (a desktop app's window port) is refused by it.
        for route in view.routes.iter_mut().filter(|route| route.routing != RoutingState::Refused) {
            let Some(status) = self.edge.status(id, &route.need, &route.at) else { continue };
            route.routing = status.routing;
            route.tls = status.tls;
            route.certificate = status.certificate;
            route.message = status.message;
            route.checked_at = status.checked_at;
        }
        Some(view)
    }

    fn volume(&self, id: &str) -> Option<VolumeView> {
        self.volume_views.borrow().get(id).cloned()
    }

    fn session(&self, id: &str) -> Option<crate::driver::SessionView> {
        self.sessions.as_ref()?.view(id)
    }

    fn session_events_answered(&self, id: &str, instance: &str, seq: u64) {
        if let Some(sessions) = &self.sessions {
            sessions.answered(id, instance, seq);
        }
    }

    fn share(&self, id: &str) -> Option<telo_agent_protocol::ObservedShare> {
        self.shares.as_ref()?.share(id)
    }

    fn forward(&self, id: &str) -> Option<ForwardView> {
        let forward = self.forwards.borrow().get(id).cloned().filter(|forward| !forward.leaving)?;
        forward.view(&*self.edge, &self.applied_forwards.borrow())
    }

    fn output(&self, request: OutputRequest) -> Work<'_, mpsc::Receiver<Output>> {
        Box::pin(async move {
            match self.me.upgrade() {
                Some(me) => output::open(me, request),
                None => mpsc::channel(1).1,
            }
        })
    }

    fn redactor(&self, environment_id: &str, deployment_id: &str) -> Work<'_, Option<Rc<Redactor>>> {
        let (environment_id, deployment_id) = (environment_id.to_owned(), deployment_id.to_owned());
        Box::pin(async move { self.redactor_of(&environment_id, &deployment_id).await.map(Rc::new) })
    }

    fn prepare<'a>(&'a self, item: &'a PresentPreparation) -> Work<'a, Result<Prepared, PreparationFailure>> {
        Box::pin(preparing::prepare(self, item))
    }

    fn scales_to_zero(&self) -> bool {
        self.instances.scales_to_zero()
    }

    fn answers_control_plane_hosts(&self) -> bool {
        true
    }

    fn offerings(&self) -> Option<&dyn Offerings> {
        self.claimants.is_some().then_some(self as &dyn Offerings)
    }

    fn features(&self, features: &[String]) {
        let spoken = features.iter().any(|feature| feature == telo_agent_protocol::DESKTOP_HOST_FEATURE);
        if self.desktop_spoken.replace(spoken) != spoken {
            self.reconcile();
        }
    }

    fn quit(&self, deadline: Option<std::time::Instant>) -> Work<'_, ()> {
        Box::pin(async move {
            if self.host {
                self.stop_everything(deadline).await;
            }
        })
    }

    fn teardown(&self, purge: bool) -> Work<'_, Result<(), Refusal>> {
        Box::pin(async move {
            let failed = |error: EngineError| Refusal::other(error.why());
            let edge = |error: EdgeError| Refusal::other(error.why());
            // Nothing leads to a network that is removed.
            self.edge.teardown().await.map_err(edge)?;
            self.instances.teardown().await.map_err(failed)?;
            if let Some(host) = &self.router_host {
                host.remove_everything().await.map_err(failed)?;
            }
            let removed = self.filtering.remove().await;
            removed.map_err(|why| Refusal::other(format!("the packet filter's table cannot be removed: {why}")))?;
            for (_, task, _) in std::mem::take(&mut *self.copy_tasks.borrow_mut()).into_values() {
                task.abort();
            }
            // Fetched runtimes and a successor's download are caches: neither outlives a teardown.
            let mut going: Vec<_> = [
                claim_relay::RELAYS, "closures", "copies", "desktop", "instances", "preparations", "images", "relay", "router", "runtimes", "session-runtimes",
                "sessions",
                "supervisor", "update",
            ]
                .iter()
                .map(|name| self.state.join(name))
                .collect();
            if purge {
                going.push(self.state.join("volumes"));
            }
            let removed = blocking(move || going.iter().try_for_each(|path| remove_tree(path))).await;
            removed.map_err(|error| Refusal::other(error.to_string()))
        })
    }
}

impl Offerings for Machine {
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

impl Machine {
    async fn redactor_of(&self, environment_id: &str, deployment_id: &str) -> Option<Redactor> {
        let (holdings, session) = (self.holdings().ok()?, self.session().ok()?);
        let run = read_document::<Run>(holdings.ledger(), Kind::Run, environment_id).await.ok()??;
        let Some(inputs) = &run.version(deployment_id)?.deployment.inputs else {
            return Some(Redactor::new(&telo_agent_protocol::Inputs { values: BTreeMap::new() }));
        };
        let sealed_for = SealedFor { target_id: &session.target_id, environment_id, deployment_id };
        session.keys.open_inputs(&sealed_for, inputs).ok().map(|inputs| Redactor::new(&inputs))
    }

    /// What this agent made and has no record of, as a sentence.
    async fn orphans(&self) -> Option<String> {
        let seen = match self.instances.seen(None).await {
            Ok(seen) => seen,
            Err(error) => return Some(error.why().to_owned()),
        };
        let relays = match self.relays() {
            Some(relays) => match relays.host.seen(None).await {
                Ok(relays) => relays,
                Err(error) => return Some(error.why().to_owned()),
            },
            None => Vec::new(),
        };
        let holdings = self.holdings().ok()?;
        let of = seen.iter().map(|seen| &seen.environment_id).chain(relays.iter().map(|relay| &relay.environment_id));
        let unknown: BTreeSet<_> =
            of.filter(|id| holdings.environments.get(id).is_none()).map(String::as_str).collect();
        (!unknown.is_empty()).then(|| {
            let ids: Vec<_> = unknown.into_iter().collect();
            format!(
                "What was made for environments this agent has no record of is here, and is left alone: {}.",
                ids.join(", ")
            )
        })
    }

    /// What a preparation may take: the target's settings, within the machine's bounds.
    pub fn preparation_bounds(&self) -> (Duration, u64, u64) {
        let limits = self.config.limits.as_ref().and_then(|limits| limits.preparation.as_ref());
        let of = |name: &str, default: u64, limit: Option<u64>| {
            least(self.setting(&["preparation", name]).unwrap_or(default), [limit, None])
        };
        let seconds = of("timeoutSeconds", PREPARATION_WITHIN.as_secs(), limits.and_then(|of| of.timeout_seconds));
        let memory = of("memoryMiB", PREPARATION_MEMORY_MIB, limits.and_then(|of| of.memory_mib));
        let cpu = of("cpuMillicores", PREPARATION_CPU_MILLICORES, limits.and_then(|of| of.cpu_millicores));
        (Duration::from_secs(seconds), memory, cpu.min(self.found.borrow().capacity.cpu_millicores))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_of_the_machine_is_an_address_unless_behind_the_operator_s_proxy() {
        let routed = EdgeFacts { routing_addresses: Some(vec!["203.0.113.7".into()]), ..EdgeFacts::default() };
        assert_eq!(machine_ports(&routed).status, CapabilityStatus::Available);
        let behind = machine_ports(&EdgeFacts::default());
        assert_eq!((behind.status, behind.message.as_str()), (CapabilityStatus::Unavailable, NO_PORT_BEHIND_A_PROXY));
    }
}
