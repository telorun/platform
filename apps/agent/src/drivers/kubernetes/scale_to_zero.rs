//! **An environment that scales to zero in a cluster**: the turn `crate::scale_to_zero` decides, made true. Its
//! Service and Kubernetes' own slices of it are never touched. To sleep, the slice `app-activator` leads its
//! connections to the agent's pod beside them, and then its workload is set to 0; to wake, the workload is set back
//! and, once a pod is ready, what is held is carried there and the slice goes. How long nobody connected is what the
//! sidecar in each of its pods says (`connection_counter.rs`). The agent's own calls of an offering's provisioner start
//! it and are a use of it, and need no slice: they go to a pod. No Node twin.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use serde_json::Value;
use telo_agent_protocol::{Deployment, Outcome, PresentEnvironment};
use telorun_deploy_protocol::OutcomeCode;
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio::time::{timeout, Instant};

use super::api::Resource;
use super::connection_counter::{idle_seconds, status_port};
use super::driver::Gate;
use super::environments::{alone, no_room, unenforced, ClusterEnvironment, ClusterRun, Counted, Failure, Next};
use super::objects::{activator_slice, scope_of_label, ACTIVATOR_SLICE, APP};
use super::pods::{deployment_of, name_of, ready};
use crate::bounds::{ACTIVATOR_DIAL_WITHIN, ACTIVATOR_LINGERS, HEALTHY_FOR, IDLE_SHORT_OF, WAKE_PAUSE};
use crate::driver::outcome;
use crate::machine::run::Version;
use crate::scale_to_zero::activator::Leads;
use crate::scale_to_zero::sleep::{Sleep, Standing, Turn};
use crate::instants::{left, now};
use crate::scale_to_zero::{start_failure, Asleep, Timing, Waking};

/// What is kept of an environment's sleep beside its record, for as long as the agent runs.
pub struct Sleeping {
    pub sleep: Sleep,
    /// Where the activator listens for it, by its ports' names, for as long as its slice leads there.
    held: RefCell<Option<BTreeMap<String, SocketAddr>>>,
    /// The slice as it was applied last ahead of everything else.
    led: RefCell<Option<Value>>,
    /// Its instances are being stopped because nobody uses it.
    stopping: Cell<bool>,
    /// How many instances take what was held while it sleeps still, and which were seen to accept a connection.
    taking: Cell<usize>,
    accepting: RefCell<Vec<String>>,
    /// The deployment that serves, and the port its sidecars answer at.
    counted: RefCell<Option<(String, u16)>>,
    /// Whether a slice an earlier agent left was looked for.
    looked: Cell<bool>,
    /// When its connections were last led to its instances again.
    let_go: Cell<Option<Instant>>,
}

impl Sleeping {
    pub fn new(timing: Timing) -> Self {
        Self {
            sleep: Sleep::new(timing),
            held: RefCell::default(),
            led: RefCell::default(),
            stopping: Cell::new(false),
            taking: Cell::new(0),
            accepting: RefCell::default(),
            counted: RefCell::default(),
            looked: Cell::new(false),
            let_go: Cell::new(None),
        }
    }

    pub fn stopping(&self) -> bool {
        self.stopping.get()
    }

    pub fn taking(&self) -> usize {
        self.taking.get()
    }

    /// Its slice is wanted no more.
    pub fn lead_nowhere(&self) {
        self.held.borrow_mut().take();
        self.led.borrow_mut().take();
        self.taking.set(0);
        self.stopping.set(false);
    }
}

/// Whether a pod ended for good, which one that was evicted is until something removes it.
fn ended(pod: &Value) -> bool {
    matches!(pod["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))
}

/// Whether a pod runs or is to: it did not end, and nobody asked it to.
pub(super) fn lives(pod: &Value) -> bool {
    !pod["metadata"]["deletionTimestamp"].is_string() && !ended(pod)
}

pub(super) fn address_of(pod: &Value) -> Option<IpAddr> {
    pod["status"]["podIP"].as_str()?.parse().ok()
}

pub(super) fn runs(pod: &Value, deployment: &Deployment) -> bool {
    deployment_of(pod) == Some(deployment.id.as_str())
}

impl ClusterEnvironment {
    /// What its turn is, with the record as that asks.
    pub(super) async fn turn(&self, environment: &PresentEnvironment, run: &mut ClusterRun) -> Result<Turn, String> {
        let serving = run.serving.clone();
        let counted = serving.as_ref().filter(|serving| run.counters.contains_key(&serving.deployment.id));
        *self.sleeping.counted.borrow_mut() =
            counted.map(|serving| (serving.deployment.id.clone(), status_port(&serving.deployment.ports)));
        let wakeable = match &serving {
            Some(_) if counted.is_some() => true,
            Some(serving) => {
                !self.driver.declared(&serving.deployment.closure).await?.wakeable.is_empty()
            }
            None => false,
        };
        let gate = self.driver.gate();
        // One that writes alone is there until its pod is gone.
        let writes_alone = serving.as_ref().is_some_and(|serving| alone(&serving.deployment));
        let remains = match gate {
            Gate::Failed(_) => false,
            _ => !self.knows_pods() || self.pods().iter().any(|pod| lives(pod) || (writes_alone && !ended(pod))),
        };
        let standing = Standing {
            in_force: self.scales(environment, run),
            wakeable,
            suspended: environment.suspended,
            asleep: run.asleep.is_some(),
            rolling: run.rolling.is_some(),
            remains,
            // What nothing can be scheduled for yet waits until it is known whether anything can.
            asked: gate != Gate::Unknown && (self.driver.activator.asked(&self.id) || self.driver.callers.calls(&self.id)),
        };
        let turn = self.sleeping.sleep.turn(standing, Instant::now());
        if turn != Turn::Stops {
            self.sleeping.stopping.set(false);
        }
        if !matches!(turn, Turn::Starts | Turn::Deploys) {
            self.sleeping.taking.set(0);
            self.sleeping.accepting.borrow_mut().clear();
        }
        if turn == Turn::Runs {
            if run.asleep.take().is_some() {
                // Not started for a connection, so nothing says when it is ready but its pods.
                if !self.serving_ready(&serving) {
                    run.waking = Some(Waking { since: now(), failure: None });
                }
                self.keep(run).await?;
                // From here on it may be quiet, and nothing else need ask for another step.
                self.sleeping.sleep.turn(Standing { asleep: false, asked: false, ..standing }, Instant::now());
            }
            if let Some(serving) = &serving {
                self.take_over(environment, run, serving).await?;
            }
        }
        // The start is over once an instance is healthy, not once it is ready: one that is and ends is a start that failed.
        let over = turn != Turn::Runs || self.serving_healthy(run, &serving);
        if over && run.waking.take().is_some() {
            self.keep(run).await?;
        }
        Ok(turn)
    }

    /// Whether a pod of what serves is ready.
    fn serving_ready(&self, serving: &Option<Version>) -> bool {
        let Some(serving) = serving else { return false };
        self.pods().iter().any(|pod| lives(pod) && runs(pod, &serving.deployment) && ready(pod).is_some())
    }

    /// Whether a pod of what serves is ready and its workload says one has been for long enough.
    fn serving_healthy(&self, run: &ClusterRun, serving: &Option<Version>) -> bool {
        let Some(version) = serving.as_ref().filter(|_| self.serving_ready(serving)) else { return false };
        let resource = if alone(&version.deployment) { Resource::stateful_sets() } else { Resource::deployments() };
        let shown = self.driver.applier.shown(&resource, Some(&self.namespace(run)), APP);
        shown.is_some_and(|shown| {
            let count = |name: &str| shown.status[name].as_u64().unwrap_or(0);
            shown.generation.is_some_and(|generation| count("observedGeneration") >= generation) && count("availableReplicas") > 0
        })
    }

    /// Tells why the pods started at once do not come up: how one failed, or that `startSeconds` passed. The start
    /// goes on. How long until it is late, where it is not yet and nothing failed.
    pub(super) async fn note_waking(&self, run: &mut ClusterRun, serving: &Version) -> Result<Option<Duration>, String> {
        // Until its pods are known, none of them is known not to be ready.
        let Some(waking) = run.waking.clone().filter(|_| self.knows_pods()) else { return Ok(None) };
        let mine = |pod: &Value| lives(pod) && runs(pod, &serving.deployment);
        let failed = self.failed_pod(&self.namespace(run), &serving.deployment.id, mine, waking.failure.as_ref()).await;
        // One that is ready in time has as long to be healthy.
        let settling = if self.serving_ready(&Some(serving.clone())) { HEALTHY_FOR } else { Duration::ZERO };
        let within = Duration::from_secs(serving.deployment.timeouts.start_seconds) + settling;
        let (failure, remaining) = match failed {
            Some(failure) => (Some(failure), None),
            None if waking.failure.is_some() => (None, None),
            None => match left(waking.since, within) {
                Some(remaining) => (None, Some(remaining)),
                None => {
                    let late = outcome(OutcomeCode::RolloutTimeout, "The app's instances did not become ready in time.", Some(self.telling(serving)));
                    (Some(late), None)
                }
            },
        };
        if let Some(failure) = failure {
            self.fail_waking(run, failure).await?;
        }
        Ok(remaining)
    }

    /// Records the failure of the start under way, if there is one and it is another.
    pub(super) async fn fail_waking(&self, run: &mut ClusterRun, failure: Outcome) -> Result<(), String> {
        let failure = start_failure(failure);
        match &mut run.waking {
            Some(waking) if waking.failure.as_ref() != Some(&failure) => {
                tracing::warn!(environment = self.id, code = failure.code, "its instances could not be started");
                // Only the first failure wakes the task: another, and the restart pause stays what it is.
                if waking.failure.replace(failure).is_none() {
                    // What is held for it is closed by the next step.
                    self.woken();
                }
                self.keep(run).await
            }
            _ => Ok(()),
        }
    }

    /// Takes the slice of an agent that ended while it led this environment there, asleep not yet or no more, so
    /// that no connection goes to a pod that is gone.
    async fn take_over(&self, environment: &PresentEnvironment, run: &mut ClusterRun, serving: &Version) -> Result<(), String> {
        if self.sleeping.looked.get() || run.activator_ports.is_empty() || !self.driver.activates() {
            return Ok(());
        }
        let (slices, namespace) = (Resource::endpoint_slices(), self.namespace(run));
        let there = self.driver.cluster.read(&slices, Some(&namespace), ACTIVATOR_SLICE).await;
        let there = there.map_err(|error| format!("EndpointSlice {ACTIVATOR_SLICE} of {namespace} cannot be read: {}", error.why()))?;
        self.sleeping.looked.set(true);
        if there.is_some() {
            self.hold(environment, run, serving).await?;
        }
        Ok(())
    }

    pub(super) fn namespace(&self, run: &ClusterRun) -> String {
        self.driver.settings.app_namespace(run.label.as_deref().unwrap_or_default())
    }

    /// Pins the sidecar of a version a connection can start, where it has none.
    pub(super) async fn pin_counter(&self, run: &mut ClusterRun, version: &Version) -> Result<(), String> {
        let deployment = &version.deployment;
        if run.counters.contains_key(&deployment.id) {
            return Ok(());
        }
        let declared = self.driver.declared(&deployment.closure).await?;
        if declared.wakeable.is_empty() {
            return Ok(());
        }
        let ports = deployment.ports.iter().filter(|port| declared.wakeable.contains(&port.name)).map(|port| (port.name.clone(), port.port));
        let counted = Counted { image: self.driver.agent_image().to_owned(), ports: ports.collect() };
        run.counters.insert(deployment.id.clone(), counted);
        Ok(())
    }

    // ---- where its connections go

    /// Its slice while they are held, as `version` names its ports; `None` while they are not, or it has none.
    pub(super) fn activator_slice(&self, environment: &PresentEnvironment, run: &ClusterRun, version: &Version) -> Option<Value> {
        let held = self.sleeping.held.borrow();
        let held = held.as_ref()?;
        let address = held.values().next()?.ip();
        let served = held.iter().flat_map(|(name, at)| run.served_at(environment, version, name).into_iter().map(|port| (port, at.port())));
        let led = served.collect();
        activator_slice(&self.namespace(run), &self.driver.own_namespace, self.driver.own_pod(), address, &led)
    }

    /// Holds its connections: the activator listens for it, its claimants are admitted there, and its slice leads there
    /// before anything else of it is changed.
    pub(super) async fn hold(&self, environment: &PresentEnvironment, run: &mut ClusterRun, version: &Version) -> Result<(), String> {
        let at = self.driver.activate(&self.id, environment, run).await?;
        self.driver.activator.hold(&self.id);
        self.sleeping.looked.set(true);
        self.sleeping.taking.set(0);
        *self.sleeping.held.borrow_mut() = Some(at);
        if let Err(why) = self.admit_to_activator(environment, run).await {
            if run.asleep.is_none() {
                return Err(why);
            }
            // Led there already, and whoever was admitted is.
            tracing::warn!(environment = self.id, why, "whoever claims from what sleeps is not admitted anew");
        }
        let slice = self.activator_slice(environment, run, version);
        if slice.is_none() || *self.sleeping.led.borrow() == slice {
            return Ok(());
        }
        let namespace = self.namespace(run);
        let owner = self.driver.another_installs(&namespace).await;
        if let Some(why) = owner.map_err(|error| format!("{namespace} cannot be read: {}", error.why()))? {
            return Err(why);
        }
        let scope = scope_of_label(run.label.as_deref().unwrap_or_default());
        if let Some(object) = slice.clone() {
            let led = self.driver.applier.apply_first(&scope, Resource::endpoint_slices(), object).await;
            led.map_err(|error| format!("its connections are not led to the activator: {}", error.why()))?;
        }
        *self.sleeping.led.borrow_mut() = slice;
        Ok(())
    }

    /// Carries what is held to these pods; the slice goes with the next objects that are applied.
    fn let_go(&self, run: &ClusterRun, pods: &[Value]) {
        let mut leads = Leads::new();
        for pod in pods {
            let counted = deployment_of(pod).and_then(|id| run.counters.get(id));
            let (Some(address), Some(counted)) = (address_of(pod), counted) else { continue };
            for (name, port) in &counted.ports {
                leads.entry(name.clone()).or_default().push(SocketAddr::new(address, *port));
            }
        }
        self.driver.activator.lead(&self.id, leads);
        if self.sleeping.held.borrow_mut().take().is_some() {
            self.sleeping.let_go.set(Some(Instant::now()));
        }
        self.sleeping.led.borrow_mut().take();
    }

    /// Listens for it no more. What is carried to an instance goes on.
    pub(super) fn hold_no_more(&self) {
        self.sleeping.lead_nowhere();
        self.driver.activator.shut(&self.id);
    }

    /// It runs: what is still held goes to its instances once one is ready, and the activator listens for it no more
    /// a while after it scales to zero no longer.
    pub(super) async fn lead_back(&self, environment: &PresentEnvironment, run: &mut ClusterRun, version: &Version) -> Result<Next, String> {
        if self.sleeping.held.borrow().is_some() {
            let ready: Vec<Value> = self.pods().into_iter().filter(|pod| lives(pod) && ready(pod).is_some()).collect();
            let failed = run.waking.as_ref().is_some_and(|waking| waking.failure.is_some());
            if ready.is_empty() && !failed {
                self.hold(environment, run, version).await?;
                return Ok(Next::Idle);
            }
            self.let_go(run, &ready);
        }
        if self.scales(environment, run) {
            return Ok(Next::Idle);
        }
        let Some(since) = self.sleeping.let_go.get() else { return Ok(Next::Idle) };
        // Who routes there learns that the slice went a moment after it did.
        match ACTIVATOR_LINGERS.checked_sub(since.elapsed()).filter(|left| !left.is_zero()) {
            Some(left) => Ok(Next::After(left)),
            None => {
                self.sleeping.let_go.set(None);
                self.driver.activator.shut(&self.id);
                Ok(Next::Idle)
            }
        }
    }

    /// Lets the connections held while it sleeps in to the instances of `version` that take them, however short they
    /// have been ready; while none does they are held.
    pub(super) async fn let_in(&self, environment: &PresentEnvironment, run: &mut ClusterRun, version: &Version) -> Result<Next, String> {
        let (taking, refusing) = self.takers(run, version).await;
        if taking.is_empty() {
            self.hold(environment, run, version).await?;
        } else {
            self.let_go(run, &taking);
        }
        self.sleeping.taking.set(taking.len());
        Ok(if refusing { Next::After(WAKE_PAUSE) } else { Next::Idle })
    }

    /// The pods of a version that are ready and accept a connection, and whether one is ready that does not.
    async fn takers(&self, run: &ClusterRun, version: &Version) -> (Vec<Value>, bool) {
        let deployment = &version.deployment;
        let ports = run.counters.get(&deployment.id).map(|counted| &counted.ports);
        let port = ports.and_then(|ports| {
            let main = deployment.main_port.as_ref().and_then(|name| ports.get(name));
            // Then one that connections are held for, ahead of one only the agent calls.
            let held = || self.sleeping.held.borrow().iter().flat_map(|held| held.keys()).find_map(|name| ports.get(name));
            main.or_else(held).or_else(|| ports.values().next())
        });
        let (mut taking, mut refusing) = (Vec::new(), false);
        for pod in self.pods() {
            if !lives(&pod) || !runs(&pod, deployment) || ready(&pod).is_none() {
                continue;
            }
            let name = name_of(&pod).to_owned();
            let accepts = match (port, address_of(&pod)) {
                _ if self.sleeping.accepting.borrow().contains(&name) => true,
                (None, _) => true,
                (Some(port), Some(address)) => {
                    matches!(timeout(ACTIVATOR_DIAL_WITHIN, TcpStream::connect((address, *port))).await, Ok(Ok(_)))
                }
                (Some(_), None) => false,
            };
            if accepts {
                self.sleeping.accepting.borrow_mut().push(name);
                taking.push(pod);
            } else {
                refusing = true;
            }
        }
        (taking, refusing)
    }

    // ---- whether it is used

    /// Whether anybody has connected to it since its quiet began, or is connected now, as its sidecars and the
    /// activator say. Where that cannot be told, it is used.
    async fn used(&self) -> bool {
        // Before they are asked, so that what they say of the same moment is never shorter.
        let quiet = self.sleeping.sleep.quiet_for(Instant::now()).unwrap_or_default();
        // Both are asked: a call that came and went counts from when it did.
        if self.driver.activator.carries(&self.id) | self.driver.callers.used(&self.id) {
            return true;
        }
        let Some((deployment, port)) = self.sleeping.counted.borrow().clone() else { return true };
        let mut asked = JoinSet::new();
        for pod in self.pods().iter().filter(|pod| lives(pod) && deployment_of(pod) == Some(deployment.as_str())) {
            // One with no address yet was connected to by nobody.
            let Some(address) = address_of(pod) else { continue };
            let (http, pod) = (self.driver.http.clone(), name_of(pod).to_owned());
            asked.spawn_local(async move { (pod, idle_seconds(&http, SocketAddr::new(address, port)).await) });
        }
        let mut least = None;
        while let Some(answer) = asked.join_next().await {
            match answer {
                Ok((_, Ok(idle))) => least = Some(least.map_or(idle, |least: u64| least.min(idle))),
                Ok((pod, Err(why))) => {
                    tracing::info!(environment = self.id, pod, why, "whether an instance is used cannot be told: it is taken to be");
                    return true;
                }
                Err(error) => {
                    tracing::error!(environment = self.id, %error, "an instance was not asked whether it is used");
                    return true;
                }
            }
        }
        least.is_none_or(|least| least == 0 || Duration::from_secs(least.saturating_add(IDLE_SHORT_OF)) <= quiet)
    }

    /// Looks whether it is used, where that matters, and has it go to sleep once it was not for long enough.
    pub(super) async fn look(&self) {
        if !self.sleeping.sleep.watched() {
            return;
        }
        let used = self.used().await;
        if self.sleeping.sleep.looked(used, Instant::now()) {
            self.woken();
        }
    }

    // ---- its turns

    /// Nobody uses it: its connections are held, then its workload is set to 0, then its record says it sleeps.
    pub(super) async fn stop(&self, environment: &PresentEnvironment, run: &mut ClusterRun, serving: &Version) -> Result<Next, String> {
        if !self.sleeping.stopping() {
            let held = match self.driver.gate() {
                Gate::Passed(_) => self.hold(environment, run, serving).await,
                _ => Err("nothing is changed on this cluster until its network is known to enforce NetworkPolicy".to_owned()),
            };
            if let Err(why) = held {
                tracing::warn!(environment = self.id, why, "it is not used, and goes on running");
                self.sleeping.sleep.looked(true, Instant::now());
                return Ok(Next::Now);
            }
            // One opened since it was last looked at, before the slice led it to the activator, is not cut.
            if self.used().await {
                self.sleeping.sleep.looked(true, Instant::now());
                return Ok(Next::Now);
            }
            self.sleeping.stopping.set(true);
        }
        self.keep_claim(environment, run, serving);
        self.scale(run, serving, 0).await?;
        if !self.knows_pods() || !self.pods().iter().all(ended) {
            return Ok(Next::Idle);
        }
        run.asleep = Some(Asleep::default());
        self.keep(run).await?;
        self.sleeping.stopping.set(false);
        tracing::info!(environment = self.id, "nobody used it, and it sleeps until somebody connects");
        Ok(Next::Now)
    }

    /// It sleeps: whatever is there of it is stopped, and its connections are held.
    pub(super) async fn sleep_on(
        &self,
        environment: &PresentEnvironment,
        run: &mut ClusterRun,
        serving: &Version,
        again: Option<Duration>,
    ) -> Result<Next, String> {
        if let Err(why) = self.hold(environment, run, serving).await {
            // The slice is among its objects too, applied with what it may lack.
            tracing::warn!(environment = self.id, why, "connections to what sleeps are not held yet");
        }
        self.keep_claim(environment, run, serving);
        self.scale(run, serving, 0).await?;
        Ok(again.map_or(Next::Idle, Next::After))
    }

    /// Has nothing of what serves run, its connections held, before a deployment starts in its place; whether
    /// nothing does.
    pub(super) async fn rests(&self, environment: &PresentEnvironment, run: &mut ClusterRun, serving: &Version) -> Result<bool, String> {
        self.sleep_on(environment, run, serving, None).await?;
        let resource = if alone(&serving.deployment) { Resource::stateful_sets() } else { Resource::deployments() };
        let shown = self.driver.applier.shown(&resource, Some(&self.namespace(run)), APP);
        // Its controller knows of the 0 and has made no pod the watch did not show yet.
        let at_zero = shown.is_none_or(|shown| {
            let count = |name: &str| shown.status[name].as_u64().unwrap_or(0);
            shown.generation.is_none_or(|generation| count("observedGeneration") >= generation) && count("replicas") == 0
        });
        Ok(at_zero && self.knows_pods() && !self.pods().iter().any(lives))
    }

    /// Starts what serves for the connections held, which its first ready instance takes.
    pub(super) async fn start_for_connections(
        &self,
        environment: &PresentEnvironment,
        run: &mut ClusterRun,
        serving: &Version,
    ) -> Result<Next, String> {
        let within = Duration::from_secs(serving.deployment.timeouts.start_seconds);
        let taken = self.sleeping.sleep.starting_for(Instant::now()).unwrap_or_default();
        let late = |detail: String| outcome(OutcomeCode::RolloutTimeout, "The app's instances did not become ready in time.", Some(detail));
        let failure = match self.starting(environment, run, serving).await {
            Ok(next @ Next::Now) => return Ok(next),
            Ok(next) => match within.checked_sub(taken).filter(|left| !left.is_zero()) {
                Some(left) => return Ok(next.or_after(left)),
                None => late(self.telling(serving)),
            },
            Err(Failure::Final(failure)) => failure,
            // What cannot be done now is tried again, for as long as a start may take.
            Err(Failure::Stopped(why)) if taken >= within => late(why),
            Err(Failure::Stopped(why)) => return Err(why),
        };
        let failure = start_failure(failure);
        tracing::warn!(
            environment = self.id,
            code = failure.code,
            detail = failure.detail.as_deref().unwrap_or_default(),
            "it could not be started for a connection"
        );
        run.asleep = Some(Asleep { failure: Some(failure) });
        self.keep(run).await?;
        self.sleeping.sleep.failed(Instant::now());
        // Whoever finds its connection closed finds why told.
        self.driver.activator.close(&self.id);
        Ok(Next::Now)
    }

    /// One step of a start for connections: as many instances as are asked for, until the first is ready.
    async fn starting(&self, environment: &PresentEnvironment, run: &mut ClusterRun, serving: &Version) -> Result<Next, Failure> {
        if let Gate::Failed(why) = self.driver.gate() {
            return Err(Failure::Final(unenforced(why)));
        }
        let admitted = self.keep_claim(environment, run, serving);
        if admitted == 0 {
            let wanted = self.replicas(environment, &serving.deployment);
            return Err(Failure::Final(no_room(&run.claim(&serving.deployment, None, wanted))));
        }
        let next = self.let_in(environment, run, serving).await?;
        if self.sleeping.taking() > 0 {
            // A start for connections asks for no more than being ready.
            run.asleep = None;
            self.keep(run).await?;
            self.sleeping.sleep.started();
            return Ok(Next::Now);
        }
        self.want(run, serving, admitted, None).await?;
        let mine = |pod: &Value| lives(pod) && runs(pod, &serving.deployment);
        let told = run.waking.as_ref().and_then(|waking| waking.failure.as_ref());
        let failed = self.failed_pod(&self.namespace(run), &serving.deployment.id, mine, told).await;
        match failed {
            Some(failure) => Err(Failure::Final(failure)),
            None => Ok(next),
        }
    }

    /// Its objects with so many instances, where what fails is tried again.
    async fn scale(&self, run: &ClusterRun, version: &Version, replicas: u32) -> Result<(), String> {
        self.want(run, version, replicas, None).await.map_err(|failure| match failure {
            Failure::Stopped(why) => why,
            Failure::Final(outcome) => outcome.detail.unwrap_or(outcome.message),
        })
    }
}
