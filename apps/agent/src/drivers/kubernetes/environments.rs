//! One environment in the cluster, as a task of its own, level-triggered: each step decides from the ledger and
//! from what the watches show, writes what it decided to the environment's record, then applies the objects of
//! the version that is to run, so a kill anywhere is the same step again. The cluster does the rollout itself (a
//! Deployment that surges one pod and never has fewer ready than asked); a step reads how it went from the
//! workload's status and its pods. A version's `closure` init container, and the sidecar that counts its connections
//! where one can start it, run the agent image pinned in the record when the version first rolled out. Whether it
//! sleeps, and what is done for connections, is `scale_to_zero.rs`'s. No Node twin.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use telo_agent_protocol::bounds::INSTANCES;
use telo_agent_protocol::{
    CertificatePolicy, Deployment, DeploymentProgress, DesiredEnvironment, EnvironmentHealth, EnvironmentState,
    DesiredVolume, Instance, InstanceState, ObservedDeployment, ObservedReplicas, ObservedRoute, Outcome,
    PresentEnvironment, PresentVolume, RouteAddress, RouteUse, RoutingState, SealedFor, Serving, TlsState,
    VariableSource, VolumeAccess,
};
use telorun_deploy_protocol::OutcomeCode;
use tokio::sync::Notify;
use tokio::time::{sleep, Instant};

use super::api::Resource;
use super::apply::Shown;
use super::driver::{ClaimAt, Declared, VolumeStanding};
use super::closure_store::{closure_init_container, token_secret};
use super::connection_counter::{counter_container, status_port};
use super::driver::{Gate, Kubernetes};
use super::objects::{
    claim_name, copies, copy_policies, environment_objects, namespace as namespace_object, values_secret, volume_claims,
    volumes_init_container, ClaimMount, EnvironmentWorkload, Rendered, VolumeClaim, APP, CLAIM_OFFERING, STATE_ROOT,
};
use super::namespace_access::{Access, ROOT_CA};
use super::offerings::ClaimedPort;
use super::places::{peers, Place};
use super::pod_output::last_words;
use super::pods::{container, deployment_of, instance_of, unschedulable, Pods};
use super::routing::{health, object_routing, verdict, CertificateSource, Protocol, RoutedPort};
use super::scale_to_zero::Sleeping;
use super::stored_closures::Supply;
use crate::bounds::{COUNTER_CPU_MILLICORES, COUNTER_MEMORY_MIB, FETCH_WITHIN, HEALTHY_FOR, ROUTE_PROGRAMMED_WITHIN};
use crate::control_plane::Backoff;
use crate::driver::{outcome, EnvironmentView};
use crate::instants::{instant, now, this_instant};
use crate::ledger::{read_document, write_document, Kind};
use crate::machine::admission::Claim;
use crate::machine::environment::CLOSURE_ROOT;
use crate::machine::run::{health_port, pod_health_listen, port_of, NetworkPorts, Version, PROVISIONER_PORT_UNROUTED};
use crate::scale_to_zero::sleep::Turn;
use crate::scale_to_zero::{Asleep, Waking};

pub(super) const PUT_IN_PLACE: &str = "The version could not be put in place.";
/// What a container's waiting says where it will never start as it is.
const NEVER_STARTS: [&str; 4] = ["InvalidImageName", "CreateContainerConfigError", "CreateContainerError", "ErrImageNeverPull"];

/// What the driver did of an environment, as the ledger keeps it. `serving`, `rolling`, `last`, `leaving` and
/// `admitted` mean what a machine's record means by them, so `telo-agent status` reads either.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ClusterRun {
    pub serving: Option<Version>,
    pub rolling: Option<Version>,
    pub last: Option<ObservedDeployment>,
    /// Versions of which pods are still there.
    pub leaving: Vec<Version>,
    /// How many instances there is room for.
    pub admitted: u32,
    /// The image of each version's `closure` init container, by deployment id: the agent's own when the version
    /// first rolled out, so an agent of another release changes no pod.
    pub closure_images: BTreeMap<String, String>,
    /// The sidecar of each version a connection can start, by deployment id, pinned as its closure's image is: a
    /// version of an agent from before it has none until scale to zero is in force here.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub counters: BTreeMap<String, Counted>,
    /// That it is asleep: written once its last instance stopped for want of connections, cleared once one is
    /// ready, or a deployment is healthy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asleep: Option<Asleep>,
    /// That its instances are being started with nothing ready, since it stopped sleeping without a connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waking: Option<Waking>,
    /// Where the activator listens for each port a connection starts it by, in the agent's pod, for the life of the
    /// port's name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub activator_ports: BTreeMap<String, u16>,
    /// The ports each version's contract lets a network reach, by deployment id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub network_ports: BTreeMap<String, NetworkPorts>,
    /// The ports of each version that are not routed as `http`, by deployment id and name, each with its protocol's
    /// word: noted as the version rolls out and never after, so no release of the agent changes the route of a
    /// deployment. One rolled out by an agent that noted none has no entry, and is routed as `http` for its life.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub protocols: BTreeMap<String, BTreeMap<String, String>>,
    /// The port of the Service at which claimants reach each port of its offering, for the life of the port's name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub claimed_ports: BTreeMap<String, ClaimedPort>,
    /// What each version that asked for it is given of its namespace, by deployment id, pinned as it rolled out, so
    /// that no setting changes a pod.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub accesses: BTreeMap<String, Access>,
    /// Where its objects are and what they are called, for life; `None` while nothing of it was made and where it is
    /// to be hangs on what its version asks for.
    #[serde(rename = "label")]
    pub place: Option<Place>,
}

/// The sidecar that counts the connections of a version's instances.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counted {
    pub image: String,
    /// The version's ports a connection starts it by, by name.
    pub ports: BTreeMap<String, u16>,
}

impl ClusterRun {
    /// What `instances` of a version it holds take, with room for `beside` where they are started next to it.
    pub(super) fn claim(&self, deployment: &Deployment, beside: Option<&Deployment>, instances: u32) -> Claim {
        let surges = !alone(deployment);
        let counted = self.counters.contains_key(&deployment.id);
        let beside = beside.filter(|_| surges).map_or(0, |beside| beside.resources.memory_mib);
        Claim {
            overhead_mib: 0,
            memory_mib: deployment.resources.memory_mib.max(beside),
            cpu_millicores: deployment.resources.cpu_millicores,
            instances,
            surges,
            beside_memory_mib: if counted { COUNTER_MEMORY_MIB } else { 0 },
            beside_cpu_millicores: if counted { COUNTER_CPU_MILLICORES } else { 0 },
        }
    }

    pub fn version(&self, deployment_id: &str) -> Option<&Version> {
        let running = [&self.serving, &self.rolling].into_iter().flatten();
        running.chain(&self.leaving).find(|version| version.deployment.id == deployment_id)
    }

    /// How a port of a version is routed, as was noted when the version rolled out.
    fn protocol(&self, deployment_id: &str, port: &str) -> Protocol {
        let word = self.protocols.get(deployment_id).and_then(|ports| ports.get(port));
        word.map_or(Protocol::Http, |word| Protocol::of(word))
    }

    /// Where it is, or why nothing can be done there.
    pub(super) fn placed(&self) -> Result<&Place, String> {
        self.place.as_ref().ok_or_else(|| "where its objects are to be is not decided yet".to_owned())
    }

    /// What is kept of it while its volumes alone are: where they are, and how what served was routed, since a move that
    /// failed has the same deployment roll out here again.
    fn left(&self, place: Place) -> Self {
        let mut protocols = self.protocols.clone();
        if let Some(serving) = &self.serving {
            protocols.retain(|id, _| *id == serving.deployment.id);
            protocols.entry(serving.deployment.id.clone()).or_default();
        }
        Self { place: Some(place), protocols, ..Self::default() }
    }

    fn give_up(&mut self) {
        let Some(rolling) = self.rolling.take() else { return };
        self.leaving.push(rolling);
        if let Some(waking) = &mut self.waking {
            // What serves is started from here on.
            *waking = Waking { since: now(), failure: None };
        }
    }

    fn switch(&mut self, at: i64) {
        self.leaving.extend(self.serving.take());
        self.serving = self.rolling.take().map(|version| Version { since: at, ..version });
    }
}

/// Why a volume cannot be had here, as its item asks for it.
pub fn volume_refusal(volume: &PresentVolume) -> Option<Outcome> {
    if let Some(offering) = volume.offering.as_deref().filter(|offering| *offering != CLAIM_OFFERING) {
        let detail = format!("it asks for the storage offering {offering}, and this cluster offers {CLAIM_OFFERING} alone");
        return Some(outcome(OutcomeCode::StorageUnavailable, "The volume's storage is not offered on this cluster.", Some(detail)));
    }
    None
}

/// Whether a deployment's instances write alone: one at a time, a replacement included.
pub(super) fn alone(deployment: &Deployment) -> bool {
    deployment.mounts.iter().any(|mount| mount.access == VolumeAccess::SingleWriter)
}

pub(super) enum Next {
    /// Again at once.
    Now,
    /// Once woken: by the ledger, the watches, the network check or a reconcile.
    Idle,
    After(Duration),
    Gone,
}

impl Next {
    /// The sooner of this and again after `left`.
    pub(super) fn or_after(self, left: Duration) -> Self {
        match self {
            Self::Idle => Self::After(left),
            Self::After(pause) => Self::After(pause.min(left)),
            next => next,
        }
    }
}

pub(super) enum Failure {
    /// Tried again.
    Stopped(String),
    /// The rollout ends with it.
    Final(Outcome),
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Self::Stopped(why)
    }
}

pub(super) fn failed(code: OutcomeCode, message: &str, detail: impl Into<String>) -> Failure {
    Failure::Final(outcome(code, message, Some(detail.into())))
}

/// That a network enforces nothing, which nothing is scheduled on.
pub(super) fn unenforced(why: String) -> Outcome {
    let message = "Nothing is scheduled on this cluster while its network does not enforce NetworkPolicy.";
    outcome(OutcomeCode::ApplyFailed, message, Some(why))
}

pub(super) fn no_room(claim: &Claim) -> Outcome {
    let beside = match claim.beside_memory_mib {
        0 => String::new(),
        memory => format!(", {memory} MiB and {} millicores of a connection counter beside each", claim.beside_cpu_millicores),
    };
    let detail = format!(
        "{} instances of {} MiB and {} millicores{beside}, with room for one more while a version is replaced",
        claim.instances, claim.memory_mib, claim.cpu_millicores
    );
    outcome(OutcomeCode::CapacityExceeded, "There is no room for this where the app runs.", Some(detail))
}

/// How a route is made: the object its host is routed by, the cluster's proxy where a forward holds the host, or why
/// none routes it.
#[derive(Debug, Clone, PartialEq)]
enum RouteSlot {
    Unmade,
    Object { resource: Resource, name: String },
    Forwarded,
    Refused(String),
}

/// How a version's rollout stands.
enum Progress {
    Pending,
    Healthy,
    Failed(Outcome),
}

pub struct ClusterEnvironment {
    /// When this agent began to look after it.
    pub(super) began: i64,
    pub(super) id: String,
    pub(super) driver: Rc<Kubernetes>,
    wake: Rc<Notify>,
    asked: Cell<u64>,
    view: RefCell<Option<EnvironmentView>>,
    /// The stage its item named as it was looked for what is there of it already, where nothing was.
    placed_by: RefCell<Option<Option<String>>>,
    pods: RefCell<Option<Rc<Pods>>>,
    /// Each route of the item's, by its index, with its host.
    routes: RefCell<Vec<(String, RouteSlot)>>,
    /// When each host's route was first wanted, which its layer has `ROUTE_PROGRAMMED_WITHIN` to take.
    routed_since: RefCell<BTreeMap<String, Instant>>,
    pub(super) sleeping: Sleeping,
    /// The claimants its policies admit, as they were applied last; `None` before that.
    pub(super) admits: RefCell<Option<BTreeSet<String>>>,
    /// Since when the version that rolls out waits for its stage's namespace to take it.
    held: Cell<Option<Instant>>,
}

impl ClusterEnvironment {
    pub fn new(id: &str, driver: Rc<Kubernetes>) -> Rc<Self> {
        Rc::new(Self {
            id: id.to_owned(),
            sleeping: Sleeping::new(driver.scale_to_zero),
            driver,
            wake: Rc::default(),
            asked: Cell::new(0),
            view: RefCell::default(),
            placed_by: RefCell::default(),
            pods: RefCell::default(),
            routes: RefCell::default(),
            routed_since: RefCell::default(),
            admits: RefCell::default(),
            held: Cell::default(),
            began: now(),
        })
    }

    /// What is asked of it is another.
    pub fn asked(&self) {
        self.asked.set(self.asked.get() + 1);
        self.wake.notify_one();
    }

    pub fn woken(&self) {
        self.wake.notify_one();
    }

    pub fn view(&self) -> Option<EnvironmentView> {
        self.view.borrow().clone()
    }

    /// The addresses of its routes whose own route object the routing layer programmed.
    pub fn own_routed(&self) -> Vec<RouteAddress> {
        let Some(place) = self.driver.place_of(&self.id) else { return Vec::new() };
        let namespace = place.namespace(&self.driver.settings);
        let layer = &self.driver.layer;
        let slots = self.routes.borrow();
        slots
            .iter()
            .filter_map(|(host, slot)| {
                let RouteSlot::Object { resource, name } = slot else { return None };
                let shown = self.driver.applier.shown(resource, Some(&namespace), name)?;
                let programmed = verdict(layer, &serde_json::json!({ "status": shown.status })) == super::routing::Verdict::Programmed;
                programmed.then(|| RouteAddress::Host(telo_agent_protocol::HostAddress { host: host.clone() }))
            })
            .collect()
    }

    /// Its pods, once they are watched.
    pub fn pods(&self) -> Vec<Value> {
        self.pods.borrow().as_ref().map(|pods| pods.all()).unwrap_or_default()
    }

    /// Whether what its pods are is known.
    pub(super) fn knows_pods(&self) -> bool {
        self.pods.borrow().as_ref().is_some_and(|pods| pods.synced())
    }

    /// Makes it true, for as long as there is something of it.
    pub async fn run(self: Rc<Self>) {
        let mut backoff = Backoff::default();
        loop {
            let asked = self.asked.get();
            let pause = match self.step().await {
                Ok(Next::Gone) if asked == self.asked.get() => {
                    self.driver.gone(&self.id);
                    return;
                }
                Ok(Next::Now | Next::Gone) => {
                    backoff.reset();
                    tokio::task::yield_now().await;
                    continue;
                }
                Ok(Next::After(pause)) => {
                    backoff.reset();
                    Some(pause)
                }
                Ok(Next::Idle) => {
                    backoff.reset();
                    None
                }
                Err(why) => {
                    tracing::warn!(environment = self.id, why, "a step is tried again");
                    Some(backoff.next(None))
                }
            };
            match pause {
                Some(pause) => tokio::select! {
                    () = sleep(pause) => {}
                    () = self.wake.notified() => {}
                },
                None => self.wake.notified().await,
            }
        }
    }

    async fn step(&self) -> Result<Next, String> {
        let holdings = self.driver.holdings()?;
        let unread = |error: crate::ledger::LedgerError| error.to_string();
        let Some(item) = holdings.environment(&self.id).await.map_err(unread)? else { return Ok(Next::Gone) };
        let run: Option<ClusterRun> = read_document(holdings.ledger(), Kind::Run, &self.id).await.map_err(unread)?;
        let mut run = run.unwrap_or_default();
        // A record whose write was answered an error may be written all the same, and is gone by from here on.
        if let Some(place) = &run.place {
            self.driver.places.keep(&self.id, place);
        }
        let before = run.clone();
        let present = match item {
            DesiredEnvironment::Absent(absent) => return self.absent(&run, absent.purge).await,
            DesiredEnvironment::Present(present) => present,
        };
        let next = self.present(&present, &mut run).await;
        if run != before {
            write_document(holdings.ledger(), Kind::Run, &self.id, &run).await.map_err(unread)?;
        }
        self.show(&present, &run);
        next
    }

    pub(super) async fn keep(&self, run: &ClusterRun) -> Result<(), String> {
        let holdings = self.driver.holdings()?;
        write_document(holdings.ledger(), Kind::Run, &self.id, run).await.map_err(|error| error.to_string())
    }

    // ---- gone

    /// Gone: with `purge` its volumes too, now; otherwise each stays until its own item is absent.
    async fn absent(&self, run: &ClusterRun, purge: bool) -> Result<Next, String> {
        let holdings = self.driver.holdings()?;
        if purge {
            for volume in self.volumes().await? {
                holdings.forget_volume(&volume.volume_id).await.map_err(|error| error.to_string())?;
            }
        }
        let mut run = run.clone();
        if run.place.is_none() {
            // One whose record is gone is in a namespace of its own, where that is there.
            let named = holdings.environments.get(&self.id).and_then(|head| head.names).map(|names| Place::Own(names.label));
            if let Some(own) = named {
                run.place = self.driver.stands(&own.namespace(&self.driver.settings)).await?.then_some(own);
            }
        }
        let kept = self.rest(None, &mut run).await?;
        self.driver.admission.borrow_mut().release(&self.id);
        self.hold_no_more();
        self.admit_nobody(&run).await?;
        self.driver.callers.forget(&self.id);
        self.driver.release_activator_ports(&self.id);
        self.pods.borrow_mut().take();
        *self.view.borrow_mut() = None;
        self.driver.note_offered(&self.id, None);
        match (kept, run.place.clone()) {
            (true, Some(place)) => {
                // Its volumes outlive it: where they are is kept with them.
                let left = run.left(place.clone());
                if run != left || self.driver.places.get(&self.id).is_none() {
                    self.keep(&left).await?;
                    self.driver.places.keep(&self.id, &place);
                }
                return Ok(Next::Idle);
            }
            (true, None) => return Ok(Next::Idle),
            (_, Some(Place::Stage(stage))) => {
                let place = Place::Stage(stage.clone());
                self.driver.leave_stage_namespace(&self.id, &place, &stage).await?;
            }
            _ => {
                holdings.ledger().remove(Kind::Run, &self.id).await.map_err(|error| error.to_string())?;
                self.driver.places.remove(&self.id);
            }
        }
        Ok(Next::Gone)
    }

    /// The volumes of the environment whose items are present, each told to the driver as it stands.
    async fn volumes(&self) -> Result<Vec<PresentVolume>, String> {
        let holdings = self.driver.holdings()?;
        let mut volumes = Vec::new();
        for (id, head) in holdings.volumes.all() {
            if !head.present {
                continue;
            }
            let read = holdings.volume(&id).await.map_err(|error| error.to_string())?;
            if let Some(DesiredVolume::Present(volume)) = read.filter(|_| head.present) {
                if volume.environment_id == self.id {
                    volumes.push(volume);
                }
            }
        }
        Ok(volumes)
    }

    /// Tells the driver where each volume's claim is and why one cannot be had, and has each copy tended.
    fn stand(&self, place: Option<&Place>, volumes: &[PresentVolume]) {
        let standings = volumes.iter().map(|volume| {
            (volume.volume_id.clone(), VolumeStanding { at: self.claim_at(place, volume), refused: volume_refusal(volume) })
        });
        self.driver.stand(&self.id, standings.collect());
        self.driver.tend_copies(volumes);
    }

    fn claim_at(&self, place: Option<&Place>, volume: &PresentVolume) -> Option<ClaimAt> {
        let at = |place: &Place| ClaimAt { namespace: place.namespace(&self.driver.settings), name: claim_name(place, &volume.volume_id) };
        place.map(at)
    }

    /// Nothing of it runs: everything of it goes but the claims of its volumes, which outlive every version, and their
    /// namespace, with what a copy's Job of them needs (the agent image's pull secrets, its policies). Whether any is
    /// kept, or is to be. `environment` is its item where it is present, and its stage's namespace stays then too.
    async fn rest(&self, environment: Option<&PresentEnvironment>, run: &mut ClusterRun) -> Result<bool, String> {
        let volumes = self.volumes().await?;
        let claims: Vec<VolumeClaim> = volumes.iter().filter(|volume| claimable(volume)).map(claim_of).collect();
        self.routes.borrow_mut().clear();
        let driver = &self.driver;
        if let Some(environment) = environment.filter(|_| run.place.is_none() && !claims.is_empty()) {
            self.place_claims(environment, run).await?;
        }
        let Some(place) = run.place.clone() else {
            // Nothing of it was made, and its claims wait for a version that says where.
            self.stand(None, &volumes);
            return Ok(!claims.is_empty());
        };
        let forgets = claims.is_empty() && (place.in_stage().is_none() || environment.is_none());
        if forgets {
            self.stand(Some(&place), &volumes);
            if place.in_stage().is_none() {
                self.forget(&place).await?;
            }
            return Ok(false);
        }
        let namespace = place.namespace(&driver.settings);
        let owner = driver.another_installs(&namespace).await;
        if let Some(why) = owner.map_err(|error| format!("{namespace} cannot be read: {}", error.why()))? {
            let taken = outcome(OutcomeCode::StorageUnavailable, "The volume's namespace is not this agent's.", Some(why.clone()));
            let standings = volumes.iter().map(|volume| {
                let refused = volume_refusal(volume).unwrap_or_else(|| taken.clone());
                (volume.volume_id.clone(), VolumeStanding { at: self.claim_at(Some(&place), volume), refused: Some(refused) })
            });
            driver.stand(&self.id, standings.collect());
            return Err(why);
        }
        self.stand(Some(&place), &volumes);
        let mut objects = Vec::new();
        match place.in_stage() {
            Some(stage) => driver.keep_stage_namespace(&self.id, stage, environment.map(|environment| &environment.names)).await?,
            None => {
                let own = namespace_object(&driver.settings, &namespace, &driver.machine, "environment", Some(&self.id));
                objects.push((Resource::namespaces(), own));
                objects.extend(copies(&namespace, &driver.copied_into_applications()));
                objects.extend(copy_policies(&namespace, &driver.agent_place()));
            }
        }
        if claims.is_empty() {
            self.forget(&place).await?;
            return Ok(false);
        }
        objects.extend(volume_claims(&driver.settings, &place, &claims));
        let wanted = driver.applier.want(&place.scope(), &driver.application_kinds(), objects).await;
        wanted.map_err(|error| format!("its volumes' claims are not applied: {}", error.why()))?;
        Ok(true)
    }

    async fn forget(&self, place: &Place) -> Result<(), String> {
        let forgotten = self.driver.applier.forget(&place.scope()).await;
        forgotten.map(drop).map_err(|error| format!("its objects are not removed: {}", error.why()))
    }

    // ---- where it is

    /// Decides where the claims of an app of which nothing runs are to be, by the version its item names. One without
    /// a version, or whose version's contract is not had now, has none until the next look.
    async fn place_claims(&self, environment: &PresentEnvironment, run: &mut ClusterRun) -> Result<(), String> {
        let Some(deployment) = &environment.deployment else { return Ok(()) };
        match self.driver.declared(&deployment.closure).await {
            Ok(declared) => drop(self.driver.choose_place(&self.id, environment, run, Some(declared.access.is_some())).await?),
            Err(why) => tracing::info!(environment = self.id, why, "where its volumes are to be is not known yet"),
        }
        Ok(())
    }

    /// Decides where a version that rolls out is to be, where nothing of its app was made yet, and waits while its
    /// stage's namespace cannot take it: it is still being removed, or the Secrets it is given copies of are not read.
    /// The wait is as long as the version is given to start, at most, and its start counts from when the wait is over.
    /// `running` is what serves and runs meanwhile, which only a namespace that goes cannot keep.
    async fn place_rolling(
        &self,
        environment: &PresentEnvironment,
        run: &mut ClusterRun,
        rolling: &Version,
        running: Option<&Version>,
    ) -> Result<Option<Next>, Failure> {
        if run.place.is_none() {
            let declared = self.supplied(rolling).await?;
            self.driver.choose_place(&self.id, environment, run, Some(declared.access.is_some())).await?;
        }
        let Some(stage) = run.placed()?.in_stage() else { return Ok(None) };
        let going = self.driver.is_going(stage).await?;
        let why = match going {
            true => Some(format!("the namespace {} is still being deleted", stage.namespace)),
            false => self.driver.places.awaits_copies(),
        };
        let held = self.held.take();
        let Some(why) = why else {
            if let Some(rolling) = run.rolling.as_mut().filter(|_| held.is_some()) {
                rolling.since = now();
            }
            return Ok(None);
        };
        let held = held.unwrap_or_else(Instant::now);
        self.held.set(Some(held));
        let within = Duration::from_secs(rolling.deployment.timeouts.start_seconds) + HEALTHY_FOR;
        let Some(left) = within.checked_sub(held.elapsed()) else {
            return Err(failed(OutcomeCode::RolloutTimeout, "No instance became healthy in time.", why));
        };
        tracing::info!(environment = self.id, why, "it waits for its stage's namespace");
        if let Some(rolling) = &mut run.rolling {
            rolling.since = now();
        }
        if let Some(running) = running.filter(|_| !going) {
            self.want(run, running, run.admitted, None).await?;
        }
        // What ends the wait wakes it: the watch of namespaces, or the read of the Secrets.
        Ok(Some(Next::After(left)))
    }

    /// Has the version's closure in the store; what its contract says.
    async fn supplied(&self, rolling: &Version) -> Result<Rc<Declared>, Failure> {
        let driver = &self.driver;
        let (session, holdings) = (driver.session()?, driver.holdings()?);
        let had = driver.closures.ensure(&session.control_plane, holdings.ledger(), &rolling.deployment.closure).await;
        match had {
            Ok(()) => {}
            Err(Supply::Unavailable(why)) if now().saturating_sub(rolling.since) < millis(FETCH_WITHIN) => {
                return Err(Failure::Stopped(why));
            }
            Err(error) => return Err(failed(OutcomeCode::ApplyFailed, PUT_IN_PLACE, error.why())),
        }
        Ok(driver.declared(&rolling.deployment.closure).await?)
    }

    // ---- there

    async fn present(&self, environment: &PresentEnvironment, run: &mut ClusterRun) -> Result<Next, String> {
        self.choose(environment, run);
        self.leave(environment, run);
        if run.place.is_none() && *self.placed_by.borrow() != Some(environment.stage_id.clone()) {
            self.driver.choose_place(&self.id, environment, run, None).await?;
            *self.placed_by.borrow_mut() = Some(environment.stage_id.clone());
        }
        self.withdraw(environment, run).await?;
        if let Some(serving) = run.serving.clone().filter(|serving| !run.network_ports.contains_key(&serving.deployment.id)) {
            self.note_network_ports(run, &serving).await?;
        }
        self.keep_offered_ports(environment, run).await?;
        let turn = self.turn(environment, run).await?;
        match (turn, run.serving.clone()) {
            (Turn::Suspended, _) => return self.suspend(environment, run).await,
            (Turn::Stops, Some(serving)) => return self.stop(environment, run, &serving).await,
            (Turn::Sleeps(again), Some(serving)) => return self.sleep_on(environment, run, &serving, again).await,
            (Turn::Starts, Some(serving)) => return self.start_for_connections(environment, run, &serving).await,
            _ => {}
        }
        if run.rolling.is_some() {
            return match self.roll(environment, run, turn == Turn::Deploys).await {
                Ok(next) => Ok(next),
                Err(Failure::Stopped(why)) => Err(why),
                Err(Failure::Final(outcome)) => self.fail(environment, run, outcome).await,
            };
        }
        self.serve(environment, run).await
    }

    /// Watches the pods of its namespace, once that is set up: made, then the agent's binding, then its watches.
    fn watch_pods(&self, place: &Place) {
        let mut pods = self.pods.borrow_mut();
        let driver = &self.driver;
        let namespace = place.namespace(&driver.settings);
        if pods.as_ref().is_some_and(|pods| pods.namespace() == namespace) {
            return;
        }
        let (watches, bindings) = (&driver.watches, Rc::clone(&driver.bindings));
        *pods = Some(Pods::watch(Rc::clone(&driver.cluster), watches, bindings, &namespace, place.pods_of(&driver.machine), Rc::clone(&self.wake)));
    }

    /// Which version is wanted, as a machine decides it.
    fn choose(&self, environment: &PresentEnvironment, run: &mut ClusterRun) {
        let Some(wanted) = &environment.deployment else { return };
        let is = |version: &Option<Version>| version.as_ref().is_some_and(|version| version.deployment.id == wanted.id);
        if is(&run.serving) {
            if run.rolling.is_some() {
                run.give_up();
                // What was given up for what serves is over with it.
                run.last = run.last.take().filter(|last| last.finished_at.is_some());
            }
            if let Some(serving) = run.serving.as_mut().filter(|serving| serving.deployment != *wanted) {
                // Sealed anew, to another key.
                serving.deployment = wanted.clone();
            }
            return;
        }
        if is(&run.rolling) {
            if let Some(rolling) = run.rolling.as_mut().filter(|rolling| rolling.deployment != *wanted) {
                rolling.deployment = wanted.clone();
            }
            return;
        }
        let over = run.last.as_ref().is_some_and(|last| last.deployment_id == wanted.id && last.finished_at.is_some());
        if over || environment.suspended {
            return;
        }
        run.give_up();
        self.held.set(None);
        let at = now();
        run.rolling = Some(Version { deployment: wanted.clone(), since: at });
        run.last = Some(ObservedDeployment {
            deployment_id: wanted.id.clone(),
            status: DeploymentProgress::Applying,
            started_at: instant(at),
            finished_at: None,
            outcome: None,
        });
    }

    /// Versions none of whose pods is there any more are done with, and so are the images pinned for them.
    fn leave(&self, environment: &PresentEnvironment, run: &mut ClusterRun) {
        let Some(pods) = self.pods.borrow().clone().filter(|pods| pods.synced()) else { return };
        let all = pods.all();
        run.leaving.retain(|version| all.iter().any(|pod| deployment_of(pod) == Some(version.deployment.id.as_str())));
        let running = [&run.serving, &run.rolling].into_iter().flatten().chain(&run.leaving);
        let ids: Vec<String> = running.map(|version| version.deployment.id.clone()).collect();
        run.closure_images.retain(|id, _| ids.contains(id));
        run.counters.retain(|id, _| ids.contains(id));
        run.network_ports.retain(|id, _| ids.contains(id));
        // What is asked for may have served here before and roll out again.
        let asked = environment.deployment.as_ref().map(|deployment| &deployment.id);
        run.protocols.retain(|id, _| ids.contains(id) || asked == Some(id));
        run.accesses.retain(|id, _| ids.contains(id));
    }

    async fn fail(&self, environment: &PresentEnvironment, run: &mut ClusterRun, outcome: Outcome) -> Result<Next, String> {
        let asleep = run.asleep.is_some();
        if let Some(rolling) = run.rolling.clone().filter(|_| asleep) {
            // Its connections are led to the activator before what they went to is stopped.
            self.hold(environment, run, &rolling).await?;
        }
        tracing::warn!(
            environment = self.id,
            code = outcome.code,
            detail = outcome.detail.as_deref().unwrap_or_default(),
            "a deployment failed"
        );
        run.give_up();
        self.driver.admission.borrow_mut().settle(&self.id);
        if let Some(last) = &mut run.last {
            last.status = DeploymentProgress::Failed;
            last.finished_at = Some(this_instant());
            last.outcome = Some(outcome);
        }
        if asleep {
            // They waited for this version. It sleeps on, and the next connection starts what serves.
            self.keep(run).await?;
            self.driver.activator.close(&self.id);
        }
        Ok(Next::Now)
    }

    async fn suspend(&self, environment: &PresentEnvironment, run: &mut ClusterRun) -> Result<Next, String> {
        if run.rolling.is_some() {
            run.give_up();
            run.last = run.last.take().filter(|last| last.finished_at.is_some());
        }
        run.admitted = 0;
        self.driver.admission.borrow_mut().release(&self.id);
        run.asleep = None;
        run.waking = None;
        self.sleeping.lead_nowhere();
        // Nothing runs, and everything is kept.
        match run.serving.clone() {
            Some(serving) => self.want(run, &serving, 0, None).await.map_err(|failure| match failure {
                Failure::Stopped(why) => why,
                Failure::Final(outcome) => outcome.detail.unwrap_or(outcome.message),
            })?,
            None => {
                self.rest(Some(environment), run).await?;
                self.admit_to_activator(environment, run).await?;
            }
        }
        self.hold_no_more();
        Ok(Next::Idle)
    }

    async fn serve(&self, environment: &PresentEnvironment, run: &mut ClusterRun) -> Result<Next, String> {
        let Some(serving) = run.serving.clone() else {
            // What a first rollout that failed left goes.
            self.rest(Some(environment), run).await?;
            self.admit_to_activator(environment, run).await?;
            return Ok(Next::Idle);
        };
        if self.scales(environment, run) {
            // Rolled out by an agent from before the sidecar, its pods are replaced once for it.
            self.pin_counter(run, &serving).await?;
            self.keep_offered_ports(environment, run).await?;
        }
        let admitted = self.keep_claim(environment, run, &serving);
        let next = self.lead_back(environment, run, &serving).await?;
        let next = match self.note_waking(run, &serving).await? {
            Some(left) => next.or_after(left),
            None => next,
        };
        match self.want(run, &serving, admitted, None).await {
            Ok(()) => Ok(next),
            Err(Failure::Stopped(why)) => Err(why),
            Err(Failure::Final(outcome)) => {
                self.fail_waking(run, outcome.clone()).await?;
                tracing::error!(environment = self.id, code = outcome.code, detail = outcome.detail, "what serves cannot be applied as it is");
                Ok(Next::Idle)
            }
        }
    }

    /// Claims room for as many instances of what serves as are asked for and there is room for, whether they run or
    /// it sleeps; how many that is.
    pub(super) fn keep_claim(&self, environment: &PresentEnvironment, run: &mut ClusterRun, serving: &Version) -> u32 {
        let wanted = self.replicas(environment, &serving.deployment);
        let claim = run.claim(&serving.deployment, None, wanted);
        // Nobody who runs is ended for there being less room than there was.
        let admitted = match self.driver.room() {
            _ if wanted <= run.admitted => wanted,
            Some(room) => self.driver.admission.borrow().fitting(&self.id, claim, room).max(run.admitted),
            None => run.admitted,
        };
        run.admitted = admitted;
        self.driver.admission.borrow_mut().claim(&self.id, Claim { instances: admitted, ..claim });
        admitted
    }

    pub(super) fn replicas(&self, environment: &PresentEnvironment, deployment: &Deployment) -> u32 {
        if alone(deployment) { 1 } else { environment.replicas }
    }

    // ---- a rollout

    /// One step of the rollout, of a version that connections held while the environment sleeps wait for where
    /// `asleep`.
    async fn roll(&self, environment: &PresentEnvironment, run: &mut ClusterRun, asleep: bool) -> Result<Next, Failure> {
        let Some(rolling) = run.rolling.clone() else { return Ok(Next::Now) };
        let wanted = self.replicas(environment, &rolling.deployment);
        if run.last.as_ref().is_some_and(|last| last.status == DeploymentProgress::Applying) {
            // Of what serves, nothing is started beside it, and what was being started is stopped first.
            let resting = match run.serving.clone().filter(|_| asleep) {
                Some(serving) => self.rests(environment, run, &serving).await?,
                None => true,
            };
            match self.driver.gate() {
                Gate::Unknown => return Ok(Next::Idle),
                Gate::Failed(why) => return Err(Failure::Final(unenforced(why))),
                Gate::Passed(_) if !resting => return Ok(Next::Idle),
                Gate::Passed(_) => {}
            }
            let volumes = self.volumes().await?;
            self.admissible(environment, run, &rolling, wanted, &volumes)?;
            // One that sleeps was kept as it was put to rest.
            let running = run.serving.clone().filter(|_| !asleep);
            if let Some(next) = self.place_rolling(environment, run, &rolling, running.as_ref()).await? {
                return Ok(next);
            }
            // While its volume is still being received, or an offering it claims from does not admit it yet, what runs
            // goes on; the copy wakes it once it verified, and the offering's environment once it admits it.
            let waits = match self.driver.waits_for_copy(&rolling.deployment).await? {
                true => Some(Next::Idle),
                false => self.waits_to_be_admitted(&rolling)?.map(Next::After),
            };
            if let Some(next) = waits {
                match run.serving.clone() {
                    Some(serving) => self.want(run, &serving, if asleep { 0 } else { run.admitted }, None).await?,
                    None => drop(self.rest(Some(environment), run).await?),
                }
                return Ok(next);
            }
            self.materials(environment, run, &rolling).await?;
            // Now that what runs beside its instances is known, and what its ports are.
            self.admit(run, &rolling, wanted)?;
            Self::unrouted_provisioner(environment, run, &rolling)?;
            self.keep_offered_ports(environment, run).await?;
            if let Some(last) = &mut run.last {
                last.status = DeploymentProgress::Progressing;
            }
            // In the record before any pod of it is asked for.
            self.keep(run).await?;
        }
        let serving = run.serving.clone();
        let next = match asleep {
            true => self.let_in(environment, run, &rolling).await?,
            false => self.lead_back(environment, run, &rolling).await?,
        };
        self.want(run, &rolling, wanted, serving.as_ref()).await?;
        let of_it = |pod: &Value| deployment_of(pod) == Some(rolling.deployment.id.as_str());
        if let Some(failure) = self.failed_pod(run.placed()?, &rolling.deployment.id, of_it, None).await {
            return Err(Failure::Final(failure));
        }
        match self.progress(run, &rolling, wanted) {
            Progress::Healthy => {
                run.switch(now());
                run.waking = None;
                if run.asleep.take().is_some() {
                    self.sleeping.sleep.started();
                }
                if let Some(last) = &mut run.last {
                    last.status = DeploymentProgress::Healthy;
                    last.finished_at = Some(this_instant());
                }
                self.driver.admission.borrow_mut().settle(&self.id);
                Ok(Next::Now)
            }
            Progress::Failed(outcome) => Err(Failure::Final(outcome)),
            Progress::Pending if alone(&rolling.deployment) => {
                // A StatefulSet has no deadline of its own.
                let within = Duration::from_secs(rolling.deployment.timeouts.start_seconds) + HEALTHY_FOR;
                let since = Duration::from_millis(u64::try_from(now().saturating_sub(rolling.since)).unwrap_or(0));
                match within.checked_sub(since) {
                    Some(left) => Ok(next.or_after(left)),
                    None => Err(failed(OutcomeCode::RolloutTimeout, "No instance became healthy in time.", self.telling(&rolling))),
                }
            }
            Progress::Pending => Ok(next),
        }
    }

    /// What a version may never run as, or there is no room for.
    fn admissible(
        &self,
        environment: &PresentEnvironment,
        run: &mut ClusterRun,
        rolling: &Version,
        wanted: u32,
        volumes: &[PresentVolume],
    ) -> Result<(), Failure> {
        let deployment = &rolling.deployment;
        for mount in &deployment.mounts {
            // A mount of a volume no answer named yet waits.
            let Some(volume) = volumes.iter().find(|volume| volume.volume_id == mount.volume_id) else {
                return Err(Failure::Stopped(format!("it mounts {}, which no answer named yet", mount.volume_id)));
            };
            if let Some(refused) = volume_refusal(volume) {
                return Err(Failure::Final(refused));
            }
        }
        let architecture = self.driver.architecture();
        if deployment.platform.os != "linux" || deployment.platform.arch != architecture {
            let detail = format!(
                "the version is for {}/{}, and instances run on linux/{architecture}",
                deployment.platform.os, deployment.platform.arch
            );
            return Err(failed(OutcomeCode::AgentUnsupported, "The target does not run this version.", detail));
        }
        if self.driver.runtime_image(&deployment.runtime).is_none() {
            let detail = "its runtime is had in no form this target runs";
            return Err(failed(OutcomeCode::AgentUnsupported, "The target does not run this version.", detail));
        }
        let (_, refused) = routed_ports(environment, deployment, run);
        if let Some((_, why)) = refused.iter().find(|(at, _)| environment.routes[*at].r#use == RouteUse::Address) {
            let message = "The addresses of the app in this stage could not be routed.";
            return Err(failed(OutcomeCode::RoutingUnavailable, message, why.clone()));
        }
        self.admit(run, rolling, wanted)
    }

    /// Claims room for a version that rolls out, or refuses it.
    fn admit(&self, run: &mut ClusterRun, rolling: &Version, wanted: u32) -> Result<(), Failure> {
        let room = self.driver.room().ok_or_else(|| Failure::Stopped("the cluster's nodes are not known yet".to_owned()))?;
        let serving = run.serving.as_ref().map(|serving| &serving.deployment);
        let claim = run.claim(&rolling.deployment, serving, wanted);
        if self.driver.admission.borrow().fitting(&self.id, claim, room) < wanted {
            return Err(Failure::Final(no_room(&claim)));
        }
        run.admitted = wanted;
        self.driver.admission.borrow_mut().claim(&self.id, claim);
        Ok(())
    }

    /// Has the version's closure in the store, and its `closure` image, its sidecar and what it is given of its
    /// namespace pinned.
    async fn materials(&self, environment: &PresentEnvironment, run: &mut ClusterRun, rolling: &Version) -> Result<(), Failure> {
        let driver = &self.driver;
        let declared = self.supplied(rolling).await?;
        run.closure_images.entry(rolling.deployment.id.clone()).or_insert_with(|| driver.agent_image().to_owned());
        self.pin_counter(run, rolling).await?;
        self.note_network_ports(run, rolling).await?;
        run.protocols.entry(rolling.deployment.id.clone()).or_insert_with(|| declared.protocols.clone());
        self.pin_access(environment, run, rolling, declared.access.as_ref()).await
    }

    /// Applies the objects of `version` with `replicas` instances, and the values of `beside`, which still runs
    /// while it is replaced. Nothing is applied while the network check has not passed.
    pub(super) async fn want(&self, run: &ClusterRun, version: &Version, replicas: u32, beside: Option<&Version>) -> Result<(), Failure> {
        if !matches!(self.driver.gate(), Gate::Passed(_)) {
            return Ok(());
        }
        let place = run.placed()?;
        let namespace = place.namespace(&self.driver.settings);
        let owner = self.driver.another_installs(&namespace).await;
        let owner = owner.map_err(|error| Failure::Stopped(format!("{namespace} cannot be read: {}", error.why())))?;
        if let Some(why) = owner {
            return Err(failed(OutcomeCode::ApplyFailed, PUT_IN_PLACE, why));
        }
        let claimants = self.driver.claimants_of(&self.id)?;
        let places: Vec<Place> = claimants.values().cloned().collect();
        let holdings = self.driver.holdings()?;
        let Some(DesiredEnvironment::Present(environment)) = holdings.environment(&self.id).await.map_err(|error| error.to_string())? else {
            return Err(Failure::Stopped("it is asked for no more".to_owned()));
        };
        if let Some(stage) = place.in_stage() {
            self.driver.keep_stage_namespace(&self.id, stage, Some(&environment.names)).await?;
        }
        let to_activator = self.admit_to_activator(&environment, run).await;
        let (objects, slots) = self.render(&environment, run, place, version, replicas, beside, &places).await?;
        let wanted = self.driver.applier.want(&place.scope(), &self.driver.application_kinds(), objects).await;
        wanted.map_err(|error| Failure::Stopped(format!("its objects are not applied: {}", error.why())))?;
        self.watch_pods(place);
        self.admitted(claimants.into_keys().collect(), to_activator);
        let mut since = self.routed_since.borrow_mut();
        for host in slots.iter().filter_map(|(host, slot)| matches!(slot, RouteSlot::Object { .. }).then_some(host)) {
            since.entry(host.clone()).or_insert_with(Instant::now);
        }
        *self.routes.borrow_mut() = slots;
        Ok(())
    }

    /// Everything the environment is in the cluster while `version` runs, with `claimants` those its offering's
    /// policies admit, and how each of its routes is made.
    async fn render(
        &self,
        environment: &PresentEnvironment,
        run: &ClusterRun,
        place: &Place,
        version: &Version,
        replicas: u32,
        beside: Option<&Version>,
        claimants: &[Place],
    ) -> Result<(Vec<(Resource, Value)>, Vec<(String, RouteSlot)>), Failure> {
        let driver = &self.driver;
        let deployment = &version.deployment;
        let namespace = place.namespace(&driver.settings);
        let refused = |detail: String| failed(OutcomeCode::ApplyFailed, PUT_IN_PLACE, detail);
        let image = driver.runtime_image(&deployment.runtime).ok_or_else(|| refused("its runtime is had in no form this target runs".to_owned()))?;
        let values = self.values(deployment).map_err(refused)?;
        let closure_image = run.closure_images.get(&deployment.id).cloned().unwrap_or_else(|| driver.agent_image().to_owned());
        let digest = &deployment.closure.digest;
        let (token_name, token) = token_secret(place, &namespace, digest, &driver.closures.store.token(digest));
        let volumes = self.volumes().await?;
        self.stand(Some(place), &volumes);
        let claims: Vec<ClaimMount> = deployment
            .mounts
            .iter()
            .map(|mount| ClaimMount { claim: claim_name(place, &mount.volume_id), at: mount.at.clone() })
            .collect();
        let kept: Vec<VolumeClaim> = volumes.iter().filter(|volume| claimable(volume)).map(claim_of).collect();
        let mut init = vec![closure_init_container(&closure_image, driver.closures.store.read_base(), digest, &token_name)];
        init.extend(volumes_init_container(&closure_image, &claims));
        let (health, status) = (health_port(&deployment.ports), status_port(&deployment.ports));
        let counted = run.counters.get(&deployment.id);
        let mut agent_ports = Vec::new();
        if let Some(counted) = counted {
            agent_ports.extend(counted.ports.values().copied());
            // Last, so that it adds nothing to what fetching the closure asks of a node.
            init.push(counter_container(&counted.image, &agent_ports, health, status));
            agent_ports.push(status);
        }
        let activator = self.activator_slice(environment, run, version);
        let entry = match deployment.entry.starts_with("oci://") {
            true => deployment.entry.clone(),
            false => format!("{CLOSURE_ROOT}/{}", deployment.entry),
        };
        let arguments = ["run".to_owned(), "--no-input".to_owned(), entry];
        let (routes, mut refused_at) = routed_ports(environment, deployment, run);
        let versions: Vec<&Version> = [Some(version), beside].into_iter().flatten().collect();
        let granted = self.granted(environment, run, &namespace, &versions, claimants).await?;
        let claimed_from = driver.claimed_from(&self.id)?;
        let mut egress = Vec::new();
        if !claimed_from.is_empty() {
            egress.push(json!({ "to": peers(&driver.settings, &claimed_from) }));
            egress.extend(driver.to_activator());
        }
        egress.extend(granted.iter().map(|granted| granted.egress.clone()));
        let withheld = driver.edge.withheld();
        let copied = driver.copied_into_applications();
        let pull = driver.settings.pull_secrets(true, true);
        let rendered = environment_objects(
            &driver.settings,
            &driver.layer,
            &driver.machine,
            &EnvironmentWorkload {
                environment_id: &self.id,
                place,
                deployment_id: &deployment.id,
                image: &image,
                arguments: &arguments,
                values: &values,
                ports: &deployment.ports,
                probe_port: if counted.is_some() { status } else { health },
                agent_ports: &agent_ports,
                resources: &deployment.resources,
                timeouts: &deployment.timeouts,
                replicas,
                single_writer: alone(deployment),
                claims: &claims,
                volumes: &kept,
                init_containers: &init,
                routes: &routes,
                claimed: &run.claimed_entries(environment, &versions),
                egress: &egress,
                access: run.accesses.get(&deployment.id),
                copied: &copied,
                pull_secrets: &pull,
                agent: &driver.agent_place(),
                withheld: &withheld,
                activator: activator.as_ref(),
            },
        );
        let Rendered { mut objects, refused: unrouted } = rendered;
        objects.push((Resource::secrets(), token));
        objects.extend(granted.into_iter().flat_map(|granted| granted.objects));
        if environment.need_offering_id.is_some() {
            let policy = run.offering_policy(place, &driver.settings, &versions, &driver.agent_place(), claimants);
            objects.push((Resource::network_policies(), policy));
        }
        if let Some(beside) = beside.filter(|beside| beside.deployment.id != deployment.id) {
            // What a pod of it reads if it starts again before it is replaced.
            let values = self.values(&beside.deployment).map_err(refused)?;
            objects.push((Resource::secrets(), values_secret(place, &namespace, &beside.deployment.id, &values).1));
            let digest = &beside.deployment.closure.digest;
            objects.push((Resource::secrets(), token_secret(place, &namespace, digest, &driver.closures.store.token(digest)).1));
        }
        for (host, why) in unrouted {
            if let Some(at) = environment.routes.iter().position(|route| host_of(route) == Some(host.as_str())) {
                refused_at.push((at, why));
            }
        }
        let slots = environment
            .routes
            .iter()
            .enumerate()
            .map(|(at, route)| {
                let host = host_of(route).unwrap_or_default().to_owned();
                let slot = match refused_at.iter().find(|(index, _)| *index == at) {
                    Some((_, why)) => RouteSlot::Refused(why.clone()),
                    None if withheld.contains(&host) => RouteSlot::Forwarded,
                    None => object_routing(&objects, &host)
                        .map_or(RouteSlot::Unmade, |(resource, name)| RouteSlot::Object { resource, name }),
                };
                (host, slot)
            })
            .collect();
        Ok((objects, slots))
    }

    /// An instance's whole environment, its sealed values opened.
    fn values(&self, deployment: &Deployment) -> Result<Vec<(String, String)>, String> {
        let session = self.driver.session()?;
        let inputs = match &deployment.inputs {
            None => None,
            Some(sealed) => {
                let sealed_for =
                    SealedFor { target_id: &session.target_id, environment_id: &self.id, deployment_id: &deployment.id };
                let opened = session.keys.open_inputs(&sealed_for, sealed);
                Some(opened.map_err(|error| format!("its values cannot be opened: {error}"))?)
            }
        };
        let mut variables = BTreeMap::new();
        for variable in &deployment.environment {
            let value = match &variable.source {
                VariableSource::Value(of) => Some(of.value.clone()),
                VariableSource::Port(of) => port_of(deployment, &of.port).map(|port| port.to_string()),
                VariableSource::Sealed => inputs
                    .as_ref()
                    .and_then(|inputs| inputs.values.get(&variable.name))
                    .map(|input| input.value.to_string()),
            };
            let value = value.ok_or_else(|| format!("{} has no value", variable.name))?;
            if value.contains('\0') {
                return Err(format!("the value of {} holds a NUL", variable.name));
            }
            variables.insert(variable.name.clone(), value);
        }
        let host = &deployment.host_values;
        let listen = pod_health_listen(&deployment.runtime, health_port(&deployment.ports));
        variables.insert("TELO_CACHE_DIR".to_owned(), format!("{CLOSURE_ROOT}/cache"));
        variables.insert("TELO_HOST_STATE_DIR".to_owned(), STATE_ROOT.to_owned());
        variables.insert("TELO_HOST_HEALTH_LISTEN".to_owned(), listen);
        let templates = [
            ("TELO_HOST_PUBLIC_URL_TEMPLATE", &host.public_url_template),
            ("TELO_HOST_PUBLIC_URL_SECONDARY_TEMPLATE", &host.public_url_secondary_template),
        ];
        for (name, value) in templates {
            if let Some(value) = value {
                variables.insert(name.to_owned(), value.clone());
            }
        }
        Ok(variables.into_iter().collect())
    }

    /// Why one of the pods of a deployment that `of_it` picks failed, with the end of what its app wrote: the pod goes with
    /// its version, and its log with it. `told` is the failure known already, which is not read again.
    pub(super) async fn failed_pod(
        &self,
        place: &Place,
        deployment_id: &str,
        of_it: impl Fn(&Value) -> bool,
        told: Option<&Outcome>,
    ) -> Option<Outcome> {
        let pods = self.pods();
        let (pod, failure) = pods.iter().filter(|pod| of_it(pod)).find_map(|pod| Some((pod, pod_failure(pod)?)))?;
        if failure.code != OutcomeCode::RolloutFailed.as_str() {
            return Some(failure);
        }
        if let Some(told) = told.filter(|told| told.code == failure.code && told.message == failure.message) {
            return Some(told.clone());
        }
        // What it wrote is told without its secrets, or not at all.
        let Some(redactor) = self.driver.redactor_of(&self.id, deployment_id).await else { return Some(failure) };
        let said = match app_ended(pod).and_then(said_of) {
            // Before it is cut, so that no part of a secret is left at the end.
            Some(said) => Some(redactor.redact(said).to_string()),
            None => last_words(&self.driver, place, pod, &redactor).await,
        };
        Some(outcome(OutcomeCode::RolloutFailed, failure.message, said))
    }

    /// The workload of a deployment of its, as the watch last showed it.
    pub(super) fn shown_workload(&self, run: &ClusterRun, deployment: &Deployment) -> Option<Shown> {
        let place = run.place.as_ref()?;
        let resource = if alone(deployment) { Resource::stateful_sets() } else { Resource::deployments() };
        self.driver.applier.shown(&resource, Some(&place.namespace(&self.driver.settings)), &place.app())
    }

    /// How the rollout of `version` stands, by its workload's status; none of its pods failed.
    fn progress(&self, run: &ClusterRun, version: &Version, wanted: u32) -> Progress {
        let deployment = &version.deployment;
        let Some(shown) = self.shown_workload(run, deployment) else { return Progress::Pending };
        let status = &shown.status;
        let count = |name: &str| status[name].as_u64().unwrap_or(0);
        let caught_up = shown.generation.is_some_and(|generation| count("observedGeneration") >= generation);
        let wanted = u64::from(wanted);
        let deadline = status["conditions"].as_array().into_iter().flatten().any(|condition| {
            condition["type"] == "Progressing" && condition["status"] == "False" && condition["reason"] == "ProgressDeadlineExceeded"
        });
        if deadline {
            return Progress::Failed(outcome(OutcomeCode::RolloutTimeout, "No instance became healthy in time.", Some(self.telling(version))));
        }
        let done = match alone(deployment) {
            false => count("updatedReplicas") == wanted && count("availableReplicas") >= wanted && count("replicas") == wanted,
            true => {
                status["updateRevision"] == status["currentRevision"]
                    && count("readyReplicas") >= wanted
                    && count("availableReplicas") >= wanted
            }
        };
        if caught_up && done { Progress::Healthy } else { Progress::Pending }
    }

    /// What its pods say of why a version is not healthy, for an outcome's detail.
    pub(super) fn telling(&self, version: &Version) -> String {
        let pods = self.pods();
        let mine = pods.iter().filter(|pod| deployment_of(pod) == Some(version.deployment.id.as_str()));
        let said = mine.clone().find_map(unschedulable).or_else(|| {
            mine.clone().find_map(|pod| {
                let waiting = &container(pod, APP, false)?["state"]["waiting"];
                let reason = waiting["reason"].as_str()?;
                Some(format!("{reason}: {}", waiting["message"].as_str().unwrap_or_default()).trim_end_matches(": ").to_owned())
            })
        });
        said.unwrap_or_else(|| "no instance answered /readyz in time".to_owned())
    }

    // ---- what is said of it

    fn show(&self, environment: &PresentEnvironment, run: &ClusterRun) {
        let pods = self.pods();
        let place = run.place.as_ref();
        let mut instances: Vec<Instance> = place.map(|place| pods.iter().map(|pod| instance_of(place, pod)).collect()).unwrap_or_default();
        instances.sort_by(|a, b| a.label.cmp(&b.label));
        instances.truncate(INSTANCES);
        let serving = run.serving.as_ref();
        let stopping = self.sleeping.stopping();
        for instance in instances.iter_mut().filter(|instance| stopping && instance.state == InstanceState::Draining) {
            // One that is to stop because nobody uses it answers as before until it does.
            if serving.is_some_and(|version| version.deployment.id == instance.deployment_id) {
                instance.state = InstanceState::Ready;
            }
        }
        let of_serving = |instance: &&Instance| {
            instance.state == InstanceState::Ready && serving.is_some_and(|version| version.deployment.id == instance.deployment_id)
        };
        // What takes the connections of a deployment into its sleep serves already, before it is healthy.
        let asleep = run.asleep.as_ref();
        let taking = asleep.map_or(0, |_| self.sleeping.taking());
        let ready = (instances.iter().filter(of_serving).count() + taking) as u64;
        let sleeps = asleep.is_some() && taking == 0;
        let wanted = match serving {
            Some(version) if !environment.suspended => u64::from(self.replicas(environment, &version.deployment)),
            _ => 0,
        };
        let scaling = serving.filter(|_| !environment.suspended && run.rolling.is_none()).and_then(|version| {
            if u64::from(run.admitted) < wanted {
                return Some(no_room(&run.claim(&version.deployment, None, self.replicas(environment, &version.deployment))));
            }
            let stuck = pods.iter().filter(|pod| deployment_of(pod) == Some(version.deployment.id.as_str()));
            stuck.into_iter().find_map(unschedulable).map(|why| {
                outcome(OutcomeCode::CapacityExceeded, "There is no room for this where the app runs.", Some(why))
            })
        });
        // Asleep, it lacks nothing it is asked for but what its last start could not do.
        let scaling = asleep.map_or(scaling, |asleep| asleep.failure.clone().filter(|_| sleeps));
        // Started at once for want of the setting, it lacks what its start could not do, and nothing else.
        let scaling = run.waking.as_ref().filter(|_| run.rolling.is_none()).map_or(scaling, |waking| waking.failure.clone());
        let view = EnvironmentView {
            state: if environment.suspended { EnvironmentState::Suspended } else { EnvironmentState::Running },
            deployment: run.last.clone(),
            serving: serving.map(|version| Serving {
                deployment_id: version.deployment.id.clone(),
                closure_digest: version.deployment.closure.digest.clone(),
                since: instant(version.since),
            }),
            health: match (serving, wanted, ready) {
                (None, ..) | (_, 0, _) => EnvironmentHealth::Unknown,
                _ if sleeps || stopping => EnvironmentHealth::Healthy,
                (Some(_), wanted, ready) if ready >= wanted => EnvironmentHealth::Healthy,
                (Some(_), ..) if instances.iter().any(|one| one.state != InstanceState::Exited) => EnvironmentHealth::Degraded,
                _ => EnvironmentHealth::Missing,
            },
            replicas: ObservedReplicas { wanted, ready },
            scaled_to_zero: self.driver.activates().then_some(sleeps),
            scaling,
            instances,
            routes: self.observed_routes(environment, run),
        };
        self.driver.note_offered(&self.id, self.offering(environment, run));
        let changed = self.view.borrow().as_ref() != Some(&view);
        if changed {
            *self.view.borrow_mut() = Some(view);
            self.driver.changed();
        }
    }

    /// Each route as its layer took it: apart from whether the application answers.
    fn observed_routes(&self, environment: &PresentEnvironment, run: &ClusterRun) -> Vec<ObservedRoute> {
        let slots = self.routes.borrow();
        let namespace = run.place.as_ref().map(|place| place.namespace(&self.driver.settings));
        let checked_at = this_instant();
        environment
            .routes
            .iter()
            .enumerate()
            .map(|(at, route)| {
                let slot = slots.get(at).map(|(_, slot)| slot.clone()).unwrap_or(RouteSlot::Unmade);
                let (routing, message) = match slot {
                    RouteSlot::Unmade => (RoutingState::Pending, None),
                    RouteSlot::Forwarded => {
                        let host = host_of(route).unwrap_or_default();
                        self.driver.proxy_route_state(host).unwrap_or((RoutingState::Pending, None))
                    }
                    RouteSlot::Refused(why) => (RoutingState::Refused, Some(why)),
                    RouteSlot::Object { resource, name } => {
                        let shown = self.driver.applier.shown(&resource, namespace.as_deref(), &name);
                        let object = serde_json::json!({ "status": shown.map(|shown| shown.status).unwrap_or(Value::Null) });
                        let host = host_of(route).unwrap_or_default();
                        let since = self.routed_since.borrow().get(host).copied();
                        let late = since.is_some_and(|since| since.elapsed() > ROUTE_PROGRAMMED_WITHIN);
                        let layer = &self.driver.layer;
                        health(layer, &verdict(layer, &object), late)
                    }
                };
                ObservedRoute {
                    need: route.need.clone(),
                    port: route.port.clone(),
                    at: route.at.clone(),
                    r#use: route.r#use.clone(),
                    routing,
                    tls: TlsState::Unknown,
                    certificate: None,
                    message: message.map(|message| message.chars().take(telo_agent_protocol::bounds::MESSAGE_CHARACTERS).collect()),
                    checked_at: Some(checked_at.clone()),
                }
            })
            .collect()
    }
}

/// Whether a volume is had as a claim here: one of another storage offering is refused and has none.
fn claimable(volume: &PresentVolume) -> bool {
    volume.offering.as_deref().is_none_or(|offering| offering == CLAIM_OFFERING)
}

/// The claim of a volume as its item asks for it.
fn claim_of(volume: &PresentVolume) -> VolumeClaim {
    VolumeClaim { volume_id: volume.volume_id.clone(), access: volume.access.clone(), size_mib: volume.size_mib }
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn host_of(route: &telo_agent_protocol::Route) -> Option<&str> {
    match &route.at {
        RouteAddress::Host(host) => Some(&host.host),
        _ => None,
    }
}

/// The routed ports of an environment's routes to `deployment`, each by the protocol noted in the record, and the index
/// of each route none can be made of, with why. The port a provisioner is called on is never one of them.
fn routed_ports(
    environment: &PresentEnvironment,
    deployment: &Deployment,
    run: &ClusterRun,
) -> (Vec<RoutedPort>, Vec<(usize, String)>) {
    let provisioners = run.provisioners(&deployment.id);
    let (mut routed, mut refused) = (Vec::new(), Vec::new());
    for (at, route) in environment.routes.iter().enumerate() {
        let Some(port) = deployment.ports.iter().find(|port| port.name == route.port) else {
            refused.push((at, format!("its port {} is none of the version's", route.port)));
            continue;
        };
        if provisioners.contains(&route.port) {
            refused.push((at, PROVISIONER_PORT_UNROUTED.to_owned()));
            continue;
        }
        let host = match &route.at {
            RouteAddress::Host(host) => host.host.clone(),
            // A port of the machine is answered by an edge of the agent's own, which this driver does not run.
            RouteAddress::Port(_) => {
                refused.push((at, "a cluster routes hosts, and answers no port of its own".to_owned()));
                continue;
            }
            RouteAddress::Other(_) => {
                refused.push((at, "an address of a kind this agent does not know".to_owned()));
                continue;
            }
        };
        let certificate = match &route.certificate {
            CertificatePolicy::Acme => CertificateSource::Acme,
            CertificatePolicy::Internal => CertificateSource::Internal,
            CertificatePolicy::External => CertificateSource::External,
            CertificatePolicy::Other(_) => {
                refused.push((at, "a certificate of a kind this agent does not know".to_owned()));
                continue;
            }
        };
        routed.push(RoutedPort { host, port: port.port, protocol: run.protocol(&deployment.id, &port.name), certificate });
    }
    (routed, refused)
}

/// How the app's container of a pod ended last, where it did.
fn app_ended(pod: &Value) -> Option<&Value> {
    let app = container(pod, APP, false)?;
    [&app["state"]["terminated"], &app["lastState"]["terminated"]].into_iter().find(|ended| ended.is_object())
}

/// What an app left for its pod's status as it ended, its secrets in it.
fn said_of(ended: &Value) -> Option<&str> {
    ended["message"].as_str().map(str::trim).filter(|said| !said.is_empty())
}

/// Why a pod of a version that rolls out ends the rollout, where it does; of an app that ended, without what it said.
pub(super) fn pod_failure(pod: &Value) -> Option<Outcome> {
    if let Some(closure) = container(pod, "closure", true) {
        let ended = [&closure["state"]["terminated"], &closure["lastState"]["terminated"]];
        if let Some(ended) = ended.into_iter().find(|ended| ended["exitCode"].as_i64().is_some_and(|code| code != 0)) {
            let said = ended["message"].as_str().unwrap_or_default().trim();
            let detail = format!("its closure was not had (status {}): {said}", ended["exitCode"]);
            return Some(outcome(OutcomeCode::ApplyFailed, PUT_IN_PLACE, Some(detail.trim_end_matches(": ").to_owned())));
        }
    }
    let app = container(pod, APP, false)?;
    let said = app["state"]["waiting"]["message"].as_str().unwrap_or_default();
    // Kubernetes puts it in a namespace a moment after that was made.
    let comes = said.contains(ROOT_CA);
    if let Some(reason) = app["state"]["waiting"]["reason"].as_str().filter(|reason| NEVER_STARTS.contains(reason) && !comes) {
        let detail = format!("{reason}: {said}");
        return Some(outcome(OutcomeCode::InstanceStartFailed, "An instance could not be started.", Some(detail)));
    }
    let ended = app_ended(pod)?;
    let message = match (ended["reason"].as_str(), ended["exitCode"].as_i64()) {
        (Some("OOMKilled"), _) => "The app's instances run out of the memory they are given.".to_owned(),
        (_, Some(0)) => "The app finished by itself before it was healthy; a deployed app keeps running.".to_owned(),
        (_, Some(code)) => format!("The app's instances keep exiting (exit code {code})."),
        _ => "The app's instances keep exiting.".to_owned(),
    };
    Some(outcome(OutcomeCode::RolloutFailed, message, None))
}
