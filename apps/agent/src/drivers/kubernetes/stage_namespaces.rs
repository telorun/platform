//! **The namespace of a stage**, which its apps share: chosen for an app once, before anything of it is made, and
//! written in its record before that (`places.rs`); made and kept as it is to be by whichever of them is looked at;
//! removed with the record of the last. It is found by the stage's id, so a renamed project or stage changes two of
//! its labels and never its name. What one of these does of a stage another never does beside it, and each is the
//! same again after a kill. No Node twin.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use serde_json::{json, Value};
use telo_agent_protocol::{EnvironmentNames, PresentEnvironment};
use tokio::sync::Mutex;

use super::api::{ApiError, Resource};
use super::driver::Kubernetes;
use super::environments::ClusterRun;
use super::objects::{copies, copy_policies, namespace};
use super::places::{is_labelled, slug, stage_namespace, InStage, Place};
use super::{APP_LABEL, COPY_ROLE, INSTALL_LABEL, PROJECT_LABEL, ROLE_LABEL, SCOPE_LABEL, STAGE_ID_LABEL, STAGE_LABEL};
use crate::ledger::{read_document, write_document, Kind, LedgerError};

/// The slugs of a stage and its project, as its namespace's labels say them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Slugs {
    project: String,
    stage: String,
}

impl Slugs {
    fn of(names: &EnvironmentNames) -> Self {
        Self { project: slug(&names.project), stage: slug(&names.stage) }
    }
}

#[derive(Default)]
struct Stage {
    /// Held by whoever chooses it for an app, keeps its namespace or leaves it.
    turn: Rc<Mutex<()>>,
    /// As an item said them last; `None` before one did.
    slugs: Option<Slugs>,
    /// What each of its apps' items said, so that one not read anew since a rename does not say it back.
    said: BTreeMap<String, Slugs>,
}

/// Where each app is that has a record, by its environment's id, and the stages they are in, by theirs.
#[derive(Default)]
pub struct Places {
    of: RefCell<BTreeMap<String, Place>>,
    stages: RefCell<BTreeMap<String, Stage>>,
    /// Whether the Secrets a namespace is given copies of were read.
    copies_read: Cell<bool>,
    /// Why they were not, where a read of them failed and none has succeeded.
    copies_failure: RefCell<Option<String>>,
}

impl Places {
    pub fn get(&self, environment: &str) -> Option<Place> {
        self.of.borrow().get(environment).cloned()
    }

    pub fn keep(&self, environment: &str, place: &Place) {
        self.of.borrow_mut().insert(environment.to_owned(), place.clone());
    }

    pub fn remove(&self, environment: &str) {
        self.of.borrow_mut().remove(environment);
        self.stages.borrow_mut().values_mut().for_each(|stage| drop(stage.said.remove(environment)));
    }

    /// The Secrets were read; whether for the first time.
    pub fn read_copies(&self) -> bool {
        self.copies_failure.borrow_mut().take();
        !self.copies_read.replace(true)
    }

    pub fn copies_failed(&self, why: &str) {
        *self.copies_failure.borrow_mut() = Some(why.to_owned());
    }

    /// Why nothing is kept in a stage's namespace yet, while the Secrets it is given copies of are not read.
    pub fn awaits_copies(&self) -> Option<String> {
        let failure = || self.copies_failure.borrow().clone().unwrap_or_else(|| "none was tried yet".to_owned());
        (!self.copies_read.get()).then(|| format!("the Secrets its namespace is given copies of are not read: {}", failure()))
    }

    fn turn(&self, stage_id: &str) -> Rc<Mutex<()>> {
        Rc::clone(&self.stages.borrow_mut().entry(stage_id.to_owned()).or_default().turn)
    }

    /// The slugs of a stage, once an item of `environment`'s said `names`.
    fn slugs(&self, stage_id: &str, environment: &str, names: Option<&EnvironmentNames>) -> Option<Slugs> {
        let mut stages = self.stages.borrow_mut();
        let stage = stages.entry(stage_id.to_owned()).or_default();
        if let Some(slugs) = names.map(Slugs::of).filter(|slugs| stage.said.get(environment) != Some(slugs)) {
            stage.said.insert(environment.to_owned(), slugs.clone());
            stage.slugs = Some(slugs);
        }
        stage.slugs.clone()
    }

    /// The namespace the apps of a stage are in, as their records say.
    fn namespace_of_stage(&self, stage_id: &str) -> Option<String> {
        let places = self.of.borrow();
        places.values().filter_map(Place::in_stage).find(|stage| stage.stage_id == stage_id).map(|stage| stage.namespace.clone())
    }

}

/// Whether a namespace is being deleted.
fn is_going(namespace: &Value) -> bool {
    namespace["metadata"]["deletionTimestamp"].is_string()
}

impl Kubernetes {
    /// Whether a namespace is there, this install's, and not being deleted.
    pub(super) async fn stands(&self, name: &str) -> Result<bool, String> {
        let there = self.cluster.read(&Resource::namespaces(), None, name).await;
        let there = there.map_err(|error| format!("{name} cannot be read: {}", error.why()))?;
        Ok(there.is_some_and(|there| self.settings.foreign(&there).is_none() && !is_going(&there)))
    }

    /// Whether a stage's namespace is being deleted, as the last app's record that named it went.
    pub(super) async fn is_going(&self, stage: &InStage) -> Result<bool, String> {
        let there = self.cluster.read(&Resource::namespaces(), None, &stage.namespace).await;
        let there = there.map_err(|error| format!("{} cannot be read: {}", stage.namespace, error.why()))?;
        Ok(there.is_some_and(|there| is_going(&there)))
    }

    /// The namespace of a stage there is: the one its apps' records name, else the one labelled with its id.
    async fn stage_there(&self, stage_id: &str) -> Result<Option<String>, String> {
        if let Some(namespace) = self.places.namespace_of_stage(stage_id) {
            return Ok(Some(namespace));
        }
        let selector = format!("{STAGE_ID_LABEL}={stage_id},{INSTALL_LABEL}={}", self.settings.install);
        let listed = self.cluster.list_metadata(&Resource::namespaces(), None, &selector).await;
        let listed = listed.map_err(|error| format!("the namespace of stage {stage_id} cannot be looked for: {}", error.why()))?.items;
        let found = listed.iter().find(|namespace| !is_going(namespace)).or(listed.first());
        Ok(found.and_then(|namespace| namespace["metadata"]["name"].as_str()).map(str::to_owned))
    }

    /// Whether the ledger's record of an app but `environment`'s names this namespace: asked before one is removed.
    /// Memory does not say: a record whose write was answered an error may be written or not.
    async fn recorded_in(&self, namespace: &str, environment: &str) -> Result<bool, String> {
        let holdings = self.holdings()?;
        let ledger = holdings.ledger();
        let unread = |error: LedgerError| error.to_string();
        for id in ledger.ids(Kind::Run).await.map_err(unread)? {
            if id == environment {
                continue;
            }
            let run: Option<ClusterRun> = read_document(ledger, Kind::Run, &id).await.map_err(unread)?;
            if run.and_then(|run| run.place).as_ref().and_then(Place::in_stage).is_some_and(|stage| stage.namespace == namespace) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether a namespace of the agent's holds a claim that `scope` keeps, or with none any at all, which nobody deletes.
    async fn holds_claim(&self, namespace: &str, scope: Option<&str>) -> Result<bool, String> {
        let selector = scope.map_or(SCOPE_LABEL.to_owned(), |scope| format!("{SCOPE_LABEL}={scope}"));
        let read = async {
            self.bindings.ensure(namespace).await?;
            self.cluster.list_metadata(&Resource::persistent_volume_claims(), Some(namespace), &selector).await
        };
        let listed = read.await.map_err(|error: ApiError| format!("the claims of {namespace} cannot be read: {}", error.why()))?;
        Ok(listed.items.iter().any(|claim| !is_going(claim)))
    }

    /// Chooses where an app that no record places is, for its life, and writes it in its record before anything of it is
    /// made: where its volumes are kept already, else in a namespace of its own where the chart or the control plane is
    /// from before stages had namespaces, or where its version asks for namespace access, else in its stage's. Whether
    /// that is decided: `asks_access` is `None` while nothing says what its version asks for.
    pub(super) async fn choose_place(
        &self,
        id: &str,
        environment: &PresentEnvironment,
        run: &mut ClusterRun,
        asks_access: Option<bool>,
    ) -> Result<bool, String> {
        let names = &environment.names;
        let own = Place::Own(names.label.clone());
        let stage_id = environment.stage_id.as_ref().filter(|id| is_labelled(id));
        let turn = stage_id.map(|stage_id| self.places.turn(stage_id));
        let _turn = match &turn {
            Some(turn) => Some(turn.lock().await),
            None => None,
        };
        let in_stage = |namespace: String, stage_id: &String| {
            Place::Stage(InStage { app: names.label.clone(), namespace, stage_id: stage_id.clone() })
        };
        let place = if self.stands(&own.namespace(&self.settings)).await? {
            own
        } else {
            let there = match stage_id {
                Some(stage_id) => self.stage_there(stage_id).await?,
                None => None,
            };
            let keeps = match &there {
                Some(namespace) if self.stands(namespace).await? => self.holds_claim(namespace, Some(&own.scope())).await?,
                _ => false,
            };
            match (stage_id, there) {
                (Some(stage_id), Some(there)) if keeps => in_stage(there, stage_id),
                (None, _) => own,
                _ if !self.settings.stage_namespaces => own,
                (Some(stage_id), there) => match asks_access {
                    None => return Ok(false),
                    Some(true) => own,
                    Some(false) => {
                        let name = || stage_namespace(&self.settings, &names.project, &names.stage, stage_id);
                        in_stage(there.unwrap_or_else(name), stage_id)
                    }
                },
            }
        };
        run.place = Some(place.clone());
        let written = write_document(self.holdings()?.ledger(), Kind::Run, id, run).await;
        if let Err(error) = written {
            // It may be written all the same, and a neighbour placed meanwhile names the namespace no other way.
            self.places.keep(id, &place);
            run.place = None;
            return Err(error.to_string());
        }
        self.places.keep(id, &place);
        self.faults.reached("place.recorded").await;
        // Who claims from it, and what it claims from, name it in their policies.
        self.wake_environments();
        Ok(true)
    }

    /// Has a stage's namespace there as it is to be, with what all its apps share: its policies and the copies of the
    /// agent's Secrets. `names` is what the item of a present app says.
    pub(super) async fn keep_stage_namespace(&self, id: &str, stage: &InStage, names: Option<&EnvironmentNames>) -> Result<(), String> {
        if let Some(why) = self.places.awaits_copies() {
            // Kept without them, it would lose those another app's instances are pulled by: one that is there stays as it is.
            if !self.stands(&stage.namespace).await? {
                return Err(why);
            }
            let known = self.applier.know(&stage.namespace, &self.application_kinds()).await;
            return known.map_err(|error| format!("what is in {} is not known: {}", stage.namespace, error.why()));
        }
        let turn = self.places.turn(&stage.stage_id);
        let _turn = turn.lock().await;
        let slugs = match self.places.slugs(&stage.stage_id, id, names) {
            Some(slugs) => slugs,
            None => self.slugs_there(id, stage).await?,
        };
        let name = stage.namespace.as_str();
        let mut wanted = namespace(&self.settings, name, &self.machine, "environment", None);
        let labels = [(PROJECT_LABEL, &slugs.project), (STAGE_LABEL, &slugs.stage), (STAGE_ID_LABEL, &stage.stage_id)];
        labels.into_iter().for_each(|(label, value)| wanted["metadata"]["labels"][label] = json!(value));
        let mut objects = vec![(Resource::namespaces(), wanted)];
        objects.extend(copies(name, &self.copied_into_applications()));
        objects.extend(copy_policies(name, &self.agent_place()));
        let kept = self.applier.want(&stage.scope(), &self.application_kinds(), objects).await;
        kept.map(drop).map_err(|error| format!("the namespace {name} is not kept: {}", error.why()))
    }

    /// The slugs a stage's namespace is labelled with, where no item says them: every app of it is gone but its volumes.
    async fn slugs_there(&self, id: &str, stage: &InStage) -> Result<Slugs, String> {
        let there = self.cluster.read(&Resource::namespaces(), None, &stage.namespace).await;
        let there = there.map_err(|error| format!("{} cannot be read: {}", stage.namespace, error.why()))?;
        let label = |name: &str| there.as_ref()?["metadata"]["labels"][name].as_str().map(str::to_owned);
        if let (Some(project), Some(stage)) = (label(PROJECT_LABEL), label(STAGE_LABEL)) {
            return Ok(Slugs { project, stage });
        }
        let names = self.holdings()?.environments.get(id).and_then(|head| head.names);
        names.as_ref().map(Slugs::of).ok_or_else(|| format!("what the stage of {} is called is not known", stage.namespace))
    }

    /// An app is gone from its stage's namespace, and no volume of it is kept: its objects go, then the namespace where
    /// no other record names it and it holds no claim of an app this agent has no record of, then its own record.
    pub(super) async fn leave_stage_namespace(&self, id: &str, place: &Place, stage: &InStage) -> Result<(), String> {
        let turn = self.places.turn(&stage.stage_id);
        let _turn = turn.lock().await;
        let name = stage.namespace.as_str();
        if self.stands(name).await? {
            let failed = |error: ApiError| format!("its objects in {name} are not removed: {}", error.why());
            self.applier.know(name, &self.application_kinds()).await.map_err(failed)?;
            self.applier.forget(&place.scope()).await.map_err(failed)?;
            // Of a copy whose agent ended as it ran.
            let (jobs, selector) = (Resource::jobs(), format!("{ROLE_LABEL}={COPY_ROLE},{APP_LABEL}={}", stage.app));
            let listed = self.cluster.list_metadata(&jobs, Some(name), &selector).await.map_err(failed)?;
            for job in listed.items.iter().filter_map(|job| job["metadata"]["name"].as_str()) {
                self.cluster.delete(&jobs, Some(name), job, None).await.map_err(failed)?;
            }
            self.faults.reached("place.left").await;
            if !self.recorded_in(name, id).await? && !self.holds_claim(name, None).await? {
                self.applier.forget(&stage.scope()).await.map_err(failed)?;
                self.faults.reached("place.namespace_removed").await;
            }
        }
        self.holdings()?.ledger().remove(Kind::Run, id).await.map_err(|error| error.to_string())?;
        self.places.remove(id);
        Ok(())
    }
}
