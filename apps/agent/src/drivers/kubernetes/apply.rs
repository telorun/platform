//! Objects applied server-side as `telo-agent`, and only where something changed: an object is applied when the
//! hash of what is wanted of it differs from its `deploy.telo.run/applied-hash`, or when a watch shows it deleted
//! or taken over (the fields `telo-agent` applied are no longer all its own). What the watches show is kept, so
//! `want` compares against that and writes nothing where nothing drifted, and a watch that starts again lists what
//! it watches and applies what drifted meanwhile. What carries a scope's label and is no longer wanted is pruned.
//! An apply is answered on another connection than its watch, so a watch still shows, after it, what was there before
//! it: that is passed over until the watch shows the version the apply was answered. Versions are compared for being
//! the same and never for order, which not every Kubernetes the agent runs on promises.
//!
//! Cluster-scoped kinds (namespaces) are watched across the cluster, by the machine's label; nothing namespaced is.
//! A namespace an object is wanted in is set up in order before anything in it is: the namespace as it is wanted
//! (`restricted`), the agent's RoleBinding there (`bindings.rs`), then a watch of each kind its scope keeps there.
//! A (namespace, kind) not watched cannot be wanted. A refusal in one of the agent's namespaces puts its binding
//! there again and tries once more. A namespace the agent is given (`keep_in_given`, its own) is neither wanted nor
//! bound: what is kept there stands on the rights the chart's Role gives it. No Node twin.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::{Rc, Weak};

use serde_json::{json, Value};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::api::{applied_fields, ApiError, Cluster, Event, EventKind, Resource};
use super::bindings::Bindings;
use super::cluster_relay::{MANAGED_BY_LABEL, MANAGER};
use super::watches::WatchConnections;
use super::{APPLIED_HASH, MACHINE_LABEL, SCOPE_LABEL};
use crate::control_plane::Backoff;
use crate::Work;

/// An object, by what it is and where.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub api_version: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
}

impl Key {
    fn of(object: &Value) -> Self {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let metadata = &object["metadata"];
        Self {
            api_version: text(&object["apiVersion"]),
            kind: text(&object["kind"]),
            namespace: metadata["namespace"].as_str().map(str::to_owned),
            name: text(&metadata["name"]),
        }
    }

    fn namespace(name: &str) -> Self {
        let resource = Resource::namespaces();
        Self { api_version: resource.api_version, kind: resource.kind, namespace: None, name: name.to_owned() }
    }
}

/// An object as a watch last showed it.
#[derive(Debug, Clone)]
struct Seen {
    hash: Option<String>,
    /// What `telo-agent` applied of it, by the server's account.
    owned: Option<Value>,
    scope: Option<String>,
    resource: Resource,
    /// `metadata.generation`, which its controller's `status.observedGeneration` catches up with.
    generation: Option<u64>,
    /// What its controllers say of it.
    status: Value,
}

/// What a watch last showed of an object's state: its generation and its status.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub generation: Option<u64>,
    pub status: Value,
}

#[derive(Debug, Clone)]
struct Wanted {
    resource: Resource,
    hash: String,
    object: Value,
}

/// A watch: of a cluster-scoped kind (no namespace), or of one kind in one namespace.
type Watched = (Option<String>, Resource);

#[derive(Default)]
struct State {
    seen: BTreeMap<Key, Seen>,
    wanted: BTreeMap<String, BTreeMap<Key, Wanted>>,
    /// What `telo-agent` owned of each object right after it applied it, or when it first found it as wanted.
    applied: BTreeMap<Key, Value>,
    /// Being applied now: what a watch says of them meanwhile is no drift.
    applying: BTreeMap<Key, Applying>,
    /// The version of each object its watch showed last, of those passed over too.
    showed: BTreeMap<Key, String>,
    /// The version the agent's last apply of an object was answered, while its watch did not show it yet: whatever it
    /// shows of the object before that is older.
    awaited: BTreeMap<Key, String>,
    synced: BTreeSet<Watched>,
}

/// What an object's watch showed while it is being applied, and last before that.
#[derive(Default)]
struct Applying {
    /// How many applies of it wait for their answer.
    requests: usize,
    versions: BTreeSet<String>,
    /// It was listed anew, and nobody can tell whether before or after the apply.
    listed: bool,
}

/// What one convergence wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Converged {
    pub applied: usize,
    pub pruned: usize,
}

pub struct Applier {
    cluster: Rc<Cluster>,
    machine: String,
    watches: Rc<WatchConnections>,
    bindings: Rc<Bindings>,
    /// The cluster-scoped kinds an object wanted may be, each watched across the cluster.
    cluster_kinds: Vec<Resource>,
    state: RefCell<State>,
    synced: Notify,
    /// Notified of every event a watch shows.
    observed: Notify,
    /// The watches of each namespace set up, by kind.
    namespaced: RefCell<BTreeMap<String, BTreeMap<Resource, JoinHandle<()>>>>,
    /// Namespaces the agent does not make, where the rights its roles give it there are enough: none of them is
    /// wanted or bound, and objects are kept in them as in its own.
    given: RefCell<BTreeSet<String>>,
    me: Weak<Applier>,
}

/// The watches of an applier, which end when it is dropped.
pub struct Watching {
    watches: Vec<JoinHandle<()>>,
    applier: Weak<Applier>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        for watch in &self.watches {
            watch.abort();
        }
        if let Some(applier) = self.applier.upgrade() {
            for (_, watches) in std::mem::take(&mut *applier.namespaced.borrow_mut()) {
                watches.values().for_each(JoinHandle::abort);
            }
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes);
    digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// An object with the labels of its machine and scope, and the hash of all of it as an annotation.
pub fn stamped(machine: &str, scope: &str, mut object: Value) -> (String, Value) {
    let metadata = &mut object["metadata"];
    if !metadata["labels"].is_object() {
        metadata["labels"] = json!({});
    }
    metadata["labels"][MACHINE_LABEL] = json!(machine);
    metadata["labels"][SCOPE_LABEL] = json!(scope);
    if let Some(annotations) = metadata["annotations"].as_object_mut() {
        annotations.remove(APPLIED_HASH);
        if annotations.is_empty() {
            metadata.as_object_mut().map(|metadata| metadata.remove("annotations"));
        }
    }
    let hash = sha256_hex(object.to_string().as_bytes());
    let metadata = &mut object["metadata"];
    if !metadata["annotations"].is_object() {
        metadata["annotations"] = json!({});
    }
    metadata["annotations"][APPLIED_HASH] = json!(hash);
    (hash, object)
}

/// A selector of the agent's own objects of a kind. Kubernetes writes a Service's labels on the EndpointSlices it
/// makes for it, the agent's among them: those are never the agent's to prune, so its own are told by who manages them.
pub fn own(resource: &Resource, selector: String) -> String {
    match *resource == Resource::endpoint_slices() {
        true => format!("{selector},{MANAGED_BY_LABEL}={MANAGER}"),
        false => selector,
    }
}

/// Whether what is wanted of an object is to be applied, against what a watch last showed of it.
fn drifted(wanted: &Wanted, seen: Option<&Seen>, applied: Option<&Value>) -> bool {
    match seen {
        None => true,
        Some(seen) => {
            seen.hash.as_deref() != Some(wanted.hash.as_str())
                || applied.is_some_and(|applied| seen.owned.as_ref() != Some(applied))
        }
    }
}

impl Applier {
    pub fn new(
        cluster: Rc<Cluster>,
        machine: &str,
        watches: Rc<WatchConnections>,
        bindings: Rc<Bindings>,
        cluster_kinds: Vec<Resource>,
    ) -> Rc<Self> {
        Rc::new_cyclic(|me| Self {
            cluster,
            machine: machine.to_owned(),
            watches,
            bindings,
            cluster_kinds,
            state: RefCell::default(),
            synced: Notify::new(),
            observed: Notify::new(),
            namespaced: RefCell::default(),
            given: RefCell::default(),
            me: Weak::clone(me),
        })
    }

    /// Keeps objects in `namespace` too, a namespace the agent does not make (its own, where the chart's Role gives
    /// it rights): it is neither wanted nor bound.
    pub fn keep_in_given(&self, namespace: &str) {
        self.given.borrow_mut().insert(namespace.to_owned());
    }

    /// What the watches last showed of an object, `None` where they show none.
    pub fn shown(&self, resource: &Resource, namespace: Option<&str>, name: &str) -> Option<Shown> {
        let key = Key {
            api_version: resource.api_version.clone(),
            kind: resource.kind.clone(),
            namespace: namespace.map(str::to_owned),
            name: name.to_owned(),
        };
        let state = self.state.borrow();
        let seen = state.seen.get(&key)?;
        Some(Shown { generation: seen.generation, status: seen.status.clone() })
    }

    /// Resolves once a watch showed anything since it was last awaited.
    pub async fn changed(&self) {
        self.observed.notified().await;
    }

    /// Watches every cluster-scoped kind, from a list of it on, for as long as what it answers is kept; a
    /// namespace's kinds are watched once it is set up.
    pub fn watch(self: &Rc<Self>) -> Watching {
        let watches = self
            .cluster_kinds
            .iter()
            .map(|resource| tokio::task::spawn_local(Rc::clone(self).keep_watching(None, resource.clone())));
        Watching { watches: watches.collect(), applier: Rc::downgrade(self) }
    }

    fn selector(&self, resource: &Resource) -> String {
        own(resource, format!("{MACHINE_LABEL}={},{SCOPE_LABEL}", self.machine))
    }

    async fn keep_watching(self: Rc<Self>, namespace: Option<String>, resource: Resource) {
        let mut backoff = Backoff::default();
        let slot = self.watches.take();
        let within = namespace.as_deref();
        // A watch's first list is set up by `want`, which converges what it lists itself.
        let mut first = true;
        loop {
            let listed = match self.cluster.list(&resource, within, &self.selector(&resource)).await {
                Ok(listed) => listed,
                Err(error) => {
                    tracing::warn!(kind = resource.kind, namespace = within, why = error.why(), "objects of a kind cannot be listed");
                    self.refused(within, &error).await;
                    tokio::time::sleep(backoff.next(None)).await;
                    continue;
                }
            };
            self.saw_all(within, &resource, &listed.items);
            // What changed while nothing watched is put back now.
            if !std::mem::take(&mut first) {
                self.repair(|wanted| wanted.resource == resource && Key::of(&wanted.object).namespace.as_deref() == within)
                    .await;
            }
            let mut version = listed.resource_version;
            loop {
                let mut watch = match slot.cluster().watch_in(&resource, within, &self.selector(&resource), &version).await {
                    Ok(watch) => watch,
                    Err(error) if error.is_gone() => break,
                    Err(error) => {
                        tracing::warn!(kind = resource.kind, namespace = within, why = error.why(), "objects of a kind cannot be watched");
                        self.refused(within, &error).await;
                        tokio::time::sleep(backoff.next(None)).await;
                        continue;
                    }
                };
                backoff.reset();
                let mut gone = false;
                while let Some(event) = watch.next().await {
                    match event {
                        Ok(event) => {
                            if let Some(at) = event.object["metadata"]["resourceVersion"].as_str() {
                                version = at.to_owned();
                            }
                            self.observe(&resource, event).await;
                        }
                        Err(error) if error.is_gone() => {
                            gone = true;
                            break;
                        }
                        Err(error) => {
                            tracing::warn!(kind = resource.kind, namespace = within, why = error.why(), "a watch ended");
                            self.refused(within, &error).await;
                            break;
                        }
                    }
                }
                if gone {
                    break;
                }
            }
        }
    }

    /// A refusal in a namespace of the agent's puts its binding there again; whether it did.
    async fn refused(&self, namespace: Option<&str>, error: &ApiError) -> bool {
        let given = namespace.is_some_and(|namespace| self.given.borrow().contains(namespace));
        match namespace.filter(|_| error.is_forbidden() && !given) {
            Some(namespace) => self.bindings.repair(namespace).await,
            None => false,
        }
    }

    fn version_of(object: &Value) -> String {
        object["metadata"]["resourceVersion"].as_str().unwrap_or_default().to_owned()
    }

    fn seen_of(resource: &Resource, object: &Value) -> Seen {
        let metadata = &object["metadata"];
        Seen {
            hash: metadata["annotations"][APPLIED_HASH].as_str().map(str::to_owned),
            owned: applied_fields(object),
            scope: metadata["labels"][SCOPE_LABEL].as_str().map(str::to_owned),
            resource: resource.clone(),
            generation: metadata["generation"].as_u64(),
            status: object.get("status").cloned().unwrap_or(Value::Null),
        }
    }

    fn saw_all(&self, namespace: Option<&str>, resource: &Resource, items: &[Value]) {
        let mut state = self.state.borrow_mut();
        state.seen.retain(|key, seen| seen.resource != *resource || key.namespace.as_deref() != namespace);
        let among = |key: &Key| {
            key.api_version == resource.api_version && key.kind == resource.kind && key.namespace.as_deref() == namespace
        };
        // The watch goes on from the list, and shows nothing again that is in it.
        state.showed.retain(|key, _| !among(key));
        state.awaited.retain(|key, _| !among(key));
        state.applying.iter_mut().filter(|(key, _)| among(key)).for_each(|(_, applying)| applying.listed = true);
        for item in items {
            let mut item = item.clone();
            // A list's items carry neither.
            item["apiVersion"] = json!(resource.api_version);
            item["kind"] = json!(resource.kind);
            let key = Key::of(&item);
            state.showed.insert(key.clone(), Self::version_of(&item));
            state.seen.insert(key, Self::seen_of(resource, &item));
        }
        state.synced.insert((namespace.map(str::to_owned), resource.clone()));
        drop(state);
        self.synced.notify_waiters();
        self.observed.notify_one();
    }

    async fn observe(&self, resource: &Resource, event: Event) {
        let mut object = event.object;
        object["apiVersion"] = json!(resource.api_version);
        object["kind"] = json!(resource.kind);
        let key = Key::of(&object);
        if event.kind == EventKind::Bookmark {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            let version = Self::version_of(&object);
            if let Some(applying) = state.applying.get_mut(&key) {
                applying.versions.insert(version.clone());
            }
            match event.kind {
                EventKind::Deleted => drop(state.showed.remove(&key)),
                _ => drop(state.showed.insert(key.clone(), version.clone())),
            }
            if state.awaited.get(&key).is_some_and(|awaited| *awaited != version) {
                return;
            }
            state.awaited.remove(&key);
            match event.kind {
                EventKind::Bookmark => {}
                EventKind::Added | EventKind::Modified => {
                    drop(state.seen.insert(key.clone(), Self::seen_of(resource, &object)))
                }
                EventKind::Deleted => drop(state.seen.remove(&key)),
            }
        }
        self.observed.notify_one();
        let deleted_namespace = event.kind == EventKind::Deleted && *resource == Resource::namespaces();
        if deleted_namespace && !self.is_wanted(&key) {
            self.stop(&key.name);
            return;
        }
        self.repair(|wanted| Key::of(&wanted.object) == key).await;
    }

    fn is_wanted(&self, key: &Key) -> bool {
        self.state.borrow().wanted.values().any(|of| of.contains_key(key))
    }

    /// Nothing of a namespace is watched any more.
    fn stop(&self, namespace: &str) {
        if let Some(watches) = self.namespaced.borrow_mut().remove(namespace) {
            watches.values().for_each(JoinHandle::abort);
        }
        let mut state = self.state.borrow_mut();
        state.synced.retain(|(within, _)| within.as_deref() != Some(namespace));
        state.seen.retain(|key, _| key.namespace.as_deref() != Some(namespace));
        state.showed.retain(|key, _| key.namespace.as_deref() != Some(namespace));
        state.awaited.retain(|key, _| key.namespace.as_deref() != Some(namespace));
        drop(state);
        // Whoever waits for what was watched there waits for nothing any more.
        self.synced.notify_waiters();
    }

    /// Applies what is wanted and drifted among those `which` selects. A namespace not set up yet is its set-up's
    /// to make, so that its binding and its watches follow it in order.
    async fn repair(&self, which: impl Fn(&Wanted) -> bool) {
        let drifted: Vec<Wanted> = {
            let state = self.state.borrow();
            let namespaced = self.namespaced.borrow();
            let all = state.wanted.values().flat_map(|of| of.iter());
            all.filter(|(key, wanted)| {
                let unset = wanted.resource == Resource::namespaces() && !namespaced.contains_key(&key.name);
                which(wanted)
                    && !unset
                    && !state.applying.contains_key(*key)
                    && drifted(wanted, state.seen.get(*key), state.applied.get(*key))
            })
            .map(|(_, wanted)| wanted.clone())
            .collect()
        };
        for wanted in drifted {
            if let Err(error) = self.apply_one(&wanted).await {
                tracing::warn!(kind = wanted.resource.kind, why = error.why(), "a drifted object is not applied again");
            }
        }
    }

    async fn apply_one(&self, wanted: &Wanted) -> Result<(), ApiError> {
        let key = Key::of(&wanted.object);
        {
            let mut state = self.state.borrow_mut();
            let showed = state.showed.get(&key).cloned();
            let applying = state.applying.entry(key.clone()).or_default();
            applying.requests += 1;
            applying.versions.extend(showed);
        }
        let mut applied = self.cluster.apply(&wanted.resource, &wanted.object).await;
        if let Err(error) = &applied {
            if self.refused(key.namespace.as_deref(), error).await {
                applied = self.cluster.apply(&wanted.resource, &wanted.object).await;
            }
        }
        let mut state = self.state.borrow_mut();
        let version = applied.as_ref().map(Self::version_of).unwrap_or_default();
        // An apply that changed nothing is answered the version there was, which is not shown again.
        let shown = state.showed.get(&key) == Some(&version);
        // Whether the watch showed something later than this apply already, or may have.
        let overtaken = state.applying.get_mut(&key).is_some_and(|applying| {
            applying.requests -= 1;
            !shown && (applying.listed || applying.versions.contains(&version))
        });
        if state.applying.get(&key).is_some_and(|applying| applying.requests == 0) {
            state.applying.remove(&key);
        }
        let applied = applied?;
        let seen = Self::seen_of(&wanted.resource, &applied);
        match &seen.owned {
            Some(owned) => drop(state.applied.insert(key.clone(), owned.clone())),
            None => drop(state.applied.remove(&key)),
        }
        if !overtaken {
            state.seen.insert(key.clone(), seen);
            if !shown {
                state.awaited.insert(key.clone(), version);
            }
        }
        drop(state);
        if let Some(me) = self.me.upgrade().filter(|_| overtaken) {
            // Somebody else's change among what was shown is put back now: no event of it comes again.
            tokio::task::spawn_local(async move { me.repair(|of| Key::of(&of.object) == key).await });
        }
        if wanted.resource == Resource::namespaces() {
            // Made anew, it holds no binding of the agent's; set up before, what was in it went with it.
            let name = wanted.object["metadata"]["name"].as_str().unwrap_or_default().to_owned();
            self.bindings.apply(&name).await?;
            if self.namespaced.borrow().contains_key(&name) {
                let again: Work<'_, ()> =
                    Box::pin(self.repair(move |of| of.object["metadata"]["namespace"].as_str() == Some(name.as_str())));
                again.await;
            }
        }
        Ok(())
    }

    /// Resolves once every watch of `namespaces`, and of every cluster-scoped kind, listed what it watches.
    async fn synced_for(&self, namespaces: &BTreeSet<String>) {
        loop {
            let notified = self.synced.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let all = {
                let state = self.state.borrow();
                let namespaced = self.namespaced.borrow();
                let cluster = self.cluster_kinds.iter().all(|resource| state.synced.contains(&(None, resource.clone())));
                let inside = namespaces.iter().all(|namespace| {
                    namespaced.get(namespace).into_iter().flat_map(|watches| watches.keys()).all(|resource| {
                        state.synced.contains(&(Some(namespace.clone()), resource.clone()))
                    })
                });
                cluster && inside
            };
            if all {
                return;
            }
            notified.await;
        }
    }

    /// Sets a namespace up for `kinds` to be kept in it: the namespace as it is wanted, the agent's binding, then a
    /// watch of each kind, listed before this answers. How many wanted objects it applied: the namespace, or none.
    async fn set_up(&self, namespace: &str, kinds: &[Resource]) -> Result<usize, ApiError> {
        let unwatched: Vec<Resource> = {
            let namespaced = self.namespaced.borrow();
            let watched = namespaced.get(namespace);
            kinds.iter().filter(|kind| watched.is_none_or(|watched| !watched.contains_key(*kind))).cloned().collect()
        };
        if unwatched.is_empty() {
            return Ok(0);
        }
        self.synced_for(&BTreeSet::new()).await;
        let given = self.given.borrow().contains(namespace);
        let applied = match given {
            true => 0,
            false => self.namespace_set_up(namespace).await?,
        };
        self.watch_in(namespace, unwatched);
        self.synced_for(&BTreeSet::from([namespace.to_owned()])).await;
        Ok(applied)
    }

    fn watch_in(&self, namespace: &str, kinds: Vec<Resource>) {
        let Some(me) = self.me.upgrade() else { return };
        let mut namespaced = self.namespaced.borrow_mut();
        let watches = namespaced.entry(namespace.to_owned()).or_default();
        for kind in kinds {
            let watching = Rc::clone(&me).keep_watching(Some(namespace.to_owned()), kind.clone());
            watches.entry(kind).or_insert_with(|| tokio::task::spawn_local(watching));
        }
    }

    /// Has a kind watched in a namespace the agent is given, and answers without waiting whether everything watched
    /// there is known: until then a scope kept there cannot be told from what an earlier agent left, and
    /// [`changed`](Self::changed) says when it is.
    pub fn knows_given(&self, namespace: &str, kind: &Resource) -> bool {
        self.watch_in(namespace, vec![kind.clone()]);
        let (state, namespaced) = (self.state.borrow(), self.namespaced.borrow());
        let known = |kind: &Resource| state.synced.contains(&(Some(namespace.to_owned()), kind.clone()));
        namespaced.get(namespace).is_some_and(|watches| watches.keys().all(known))
    }

    /// Has `kinds` watched in a namespace of the agent's that is there, whether a scope wants it or not, and known once
    /// this answers: what an earlier agent left there of a scope can be forgotten only then.
    pub async fn know(&self, namespace: &str, kinds: &[Resource]) -> Result<(), ApiError> {
        self.bindings.ensure(namespace).await?;
        self.watch_in(namespace, kinds.to_vec());
        self.synced_for(&BTreeSet::from([namespace.to_owned()])).await;
        Ok(())
    }

    /// The namespace as it is wanted and the agent's binding there: whether the namespace was applied.
    async fn namespace_set_up(&self, namespace: &str) -> Result<usize, ApiError> {
        let key = Key::namespace(namespace);
        let (wanted, drifting) = {
            let state = self.state.borrow();
            let wanted = state.wanted.values().find_map(|of| of.get(&key)).cloned();
            let drifting = wanted.as_ref().is_some_and(|wanted| {
                !state.applying.contains_key(&key) && drifted(wanted, state.seen.get(&key), state.applied.get(&key))
            });
            (wanted, drifting)
        };
        let Some(wanted) = wanted else {
            return Err(ApiError::Unavailable(format!("{namespace} is wanted by no scope, so nothing is kept in it")));
        };
        match drifting {
            true => self.apply_one(&wanted).await.map(|()| 1),
            false => self.bindings.ensure(namespace).await.map(|()| 0),
        }
    }

    /// Makes `objects` what `scope` is: each applied where it drifted, and what else carries the scope pruned. A
    /// namespaced object's kind is among `kinds`, the kinds the scope keeps in its namespaces, each watched there.
    pub async fn want(&self, scope: &str, kinds: &[Resource], objects: Vec<(Resource, Value)>) -> Result<Converged, ApiError> {
        let mut wanted = BTreeMap::new();
        let mut namespaces = BTreeSet::new();
        for (resource, object) in objects {
            let watched = match resource.namespaced {
                true => kinds.contains(&resource),
                false => self.cluster_kinds.contains(&resource),
            };
            if !watched {
                return Err(ApiError::Unavailable(format!("{} is not watched where it is wanted, so it cannot be kept", resource.kind)));
            }
            let (hash, object) = stamped(&self.machine, scope, object);
            let key = Key::of(&object);
            if resource.namespaced {
                let namespace = key.namespace.clone();
                namespaces.insert(namespace.ok_or_else(|| ApiError::Unavailable(format!("a {} names no namespace", resource.kind)))?);
            }
            wanted.insert(key, Wanted { resource, hash, object });
        }
        self.state.borrow_mut().wanted.insert(scope.to_owned(), wanted);
        let mut set_up = 0;
        for namespace in &namespaces {
            set_up += self.set_up(namespace, kinds).await?;
        }
        let converged = self.converge(scope).await?;
        Ok(Converged { applied: converged.applied + set_up, ..converged })
    }

    /// Applies one object of `scope` ahead of all else of it, whether its namespace is watched yet or not. The next
    /// [`want`](Self::want) of the scope names it too, or prunes it.
    pub async fn apply_first(&self, scope: &str, resource: Resource, object: Value) -> Result<(), ApiError> {
        let (hash, object) = stamped(&self.machine, scope, object);
        self.apply_one(&Wanted { resource, hash, object }).await
    }

    /// Removes one object of `scope` ahead of all else of it, which wants it no more, where a watch shows it or none
    /// says yet whether it is there.
    pub async fn remove_first(&self, scope: &str, resource: &Resource, namespace: &str, name: &str) -> Result<(), ApiError> {
        let key = Key {
            api_version: resource.api_version.clone(),
            kind: resource.kind.clone(),
            namespace: Some(namespace.to_owned()),
            name: name.to_owned(),
        };
        let gone = {
            let mut state = self.state.borrow_mut();
            if let Some(wanted) = state.wanted.get_mut(scope) {
                wanted.remove(&key);
            }
            state.synced.contains(&(key.namespace.clone(), resource.clone())) && !state.seen.contains_key(&key)
        };
        if gone {
            return Ok(());
        }
        self.delete(&key, resource).await?;
        let mut state = self.state.borrow_mut();
        state.seen.remove(&key);
        state.applied.remove(&key);
        Ok(())
    }

    /// Wants nothing of `scope` any more: everything that carries it is removed.
    pub async fn forget(&self, scope: &str) -> Result<Converged, ApiError> {
        self.state.borrow_mut().wanted.remove(scope);
        self.converge(scope).await
    }

    /// Deletes an object, once more after its namespace's binding was put again where that was refused.
    async fn delete(&self, key: &Key, resource: &Resource) -> Result<(), ApiError> {
        let namespace = key.namespace.as_deref();
        match self.cluster.delete(resource, namespace, &key.name, None).await {
            Err(error) if self.refused(namespace, &error).await => self.cluster.delete(resource, namespace, &key.name, None).await,
            done => done,
        }
    }

    async fn converge(&self, scope: &str) -> Result<Converged, ApiError> {
        let namespaces: BTreeSet<String> = {
            let state = self.state.borrow();
            let wanted = state.wanted.get(scope).into_iter().flat_map(|of| of.keys());
            let seen = state.seen.iter().filter(|(_, seen)| seen.scope.as_deref() == Some(scope)).map(|(key, _)| key);
            wanted.chain(seen).filter_map(|key| key.namespace.clone()).collect()
        };
        self.synced_for(&namespaces).await;
        let (pruned, applied): (Vec<(Key, Resource)>, Vec<Wanted>) = {
            let mut state = self.state.borrow_mut();
            let empty = BTreeMap::new();
            let wanted = state.wanted.get(scope).unwrap_or(&empty);
            let mut pruned: Vec<(Key, Resource)> = state
                .seen
                .iter()
                .filter(|(key, seen)| seen.scope.as_deref() == Some(scope) && !wanted.contains_key(*key))
                .map(|(key, seen)| (key.clone(), seen.resource.clone()))
                .collect();
            // What is in a namespace that goes, goes with it; the namespace last.
            let going: BTreeSet<String> =
                pruned.iter().filter(|(_, resource)| *resource == Resource::namespaces()).map(|(key, _)| key.name.clone()).collect();
            pruned.retain(|(key, _)| key.namespace.as_ref().is_none_or(|namespace| !going.contains(namespace)));
            pruned.sort_by_key(|(_, resource)| *resource == Resource::namespaces());
            let mut adopted = Vec::new();
            let mut drifting: Vec<Wanted> = Vec::new();
            for (key, wanted) in wanted {
                let seen = state.seen.get(key);
                if drifted(wanted, seen, state.applied.get(key)) {
                    drifting.push(wanted.clone());
                } else if let Some(owned) = seen.and_then(|seen| seen.owned.clone()) {
                    adopted.push((key.clone(), owned));
                }
            }
            for (key, owned) in adopted {
                state.applied.entry(key).or_insert(owned);
            }
            // A namespace before what is in it, and what runs last: its pods are made with all of theirs there.
            let workloads = [Resource::deployments(), Resource::stateful_sets()];
            drifting.sort_by_key(|wanted| (wanted.resource != Resource::namespaces(), workloads.contains(&wanted.resource)));
            (pruned, drifting)
        };
        let mut converged = Converged::default();
        // Pruned first: a workload of another kind goes before its successor is made, so that one that writes
        // alone is never two.
        for (key, resource) in &pruned {
            self.delete(key, resource).await?;
            {
                let mut state = self.state.borrow_mut();
                state.seen.remove(key);
                state.applied.remove(key);
            }
            if *resource == Resource::namespaces() {
                self.stop(&key.name);
            }
            converged.pruned += 1;
        }
        for wanted in &applied {
            self.apply_one(wanted).await?;
            converged.applied += 1;
        }
        Ok(converged)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::bindings::{Subject, BINDING};
    use super::super::fake_cluster::FakeCluster;
    use super::*;

    const ROLE: &str = "telo-agent-namespace";

    fn kinds() -> Vec<Resource> {
        vec![Resource::deployments(), Resource::services()]
    }

    fn applier_of(fake: &FakeCluster) -> Rc<Applier> {
        let cluster = fake.cluster();
        let subject = Subject { namespace: "telo-agent".into(), name: "telo-agent".into() };
        let bindings = Bindings::new(Rc::clone(&cluster), subject, ROLE, Some("m1"), |name| name.starts_with("telo-app-"));
        Applier::new(Rc::clone(&cluster), "m1", WatchConnections::new(&cluster), bindings, vec![Resource::namespaces()])
    }

    fn objects(replicas: u32) -> Vec<(Resource, Value)> {
        vec![
            (
                Resource::namespaces(),
                json!({ "apiVersion": "v1", "kind": "Namespace", "metadata": { "name": "telo-app-shop" } }),
            ),
            (
                Resource::deployments(),
                json!({ "apiVersion": "apps/v1", "kind": "Deployment", "metadata": { "name": "app", "namespace": "telo-app-shop" }, "spec": { "replicas": replicas } }),
            ),
            (
                Resource::services(),
                json!({ "apiVersion": "v1", "kind": "Service", "metadata": { "name": "app", "namespace": "telo-app-shop" }, "spec": { "ports": [{ "port": 8080 }] } }),
            ),
        ]
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what} did not come about");
    }

    fn patches(fake: &FakeCluster) -> Vec<String> {
        fake.writes().into_iter().filter(|write| write.starts_with("PATCH")).collect()
    }

    #[tokio::test]
    async fn an_object_is_applied_once_and_an_idle_cluster_is_written_to_no_more() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                let applier = applier_of(&fake);
                let watching = applier.watch();
                assert_eq!(applier.want("app-shop", &kinds(), objects(2)).await.unwrap(), Converged { applied: 3, pruned: 0 });
                let deployment = fake.object(&Resource::deployments(), Some("telo-app-shop"), "app").unwrap();
                assert_eq!(deployment["metadata"]["labels"][SCOPE_LABEL], "app-shop");
                assert!(deployment["metadata"]["annotations"][APPLIED_HASH].is_string());
                fake.clear_writes();
                for _ in 0..3 {
                    assert_eq!(applier.want("app-shop", &kinds(), objects(2)).await.unwrap(), Converged::default());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert_eq!(fake.writes(), Vec::<String>::new());
                // Another start finds every object as it was applied, by its hash.
                drop(watching);
                let started = applier_of(&fake);
                let _watching = started.watch();
                assert_eq!(started.want("app-shop", &kinds(), objects(2)).await.unwrap(), Converged::default());
                assert_eq!(fake.writes(), Vec::<String>::new());
            })
            .await;
    }

    #[tokio::test]
    async fn a_namespace_set_up_writes_each_of_its_objects_once() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                let applier = applier_of(&fake);
                let _watching = applier.watch();
                applier.want("app-shop", &kinds(), objects(2)).await.unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert_eq!(
                    patches(&fake),
                    [
                        "PATCH /api/v1/namespaces/telo-app-shop",
                        "PATCH /apis/rbac.authorization.k8s.io/v1/namespaces/telo-app-shop/rolebindings/agent",
                        "PATCH /api/v1/namespaces/telo-app-shop/services/app",
                        // What runs, once all it runs with is there.
                        "PATCH /apis/apps/v1/namespaces/telo-app-shop/deployments/app",
                    ]
                );
            })
            .await;
    }

    #[tokio::test]
    async fn what_changed_alone_is_applied_and_what_is_wanted_no_more_is_pruned() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                let applier = applier_of(&fake);
                let _watching = applier.watch();
                applier.want("app-shop", &kinds(), objects(2)).await.unwrap();
                fake.clear_writes();
                assert_eq!(applier.want("app-shop", &kinds(), objects(3)).await.unwrap(), Converged { applied: 1, pruned: 0 });
                assert_eq!(
                    patches(&fake),
                    vec!["PATCH /apis/apps/v1/namespaces/telo-app-shop/deployments/app".to_owned()]
                );
                let mut fewer = objects(3);
                fewer.pop();
                assert_eq!(applier.want("app-shop", &kinds(), fewer).await.unwrap(), Converged { applied: 0, pruned: 1 });
                assert!(fake.object(&Resource::services(), Some("telo-app-shop"), "app").is_none());
                // What is in the namespace goes with it.
                assert_eq!(applier.forget("app-shop").await.unwrap().pruned, 1);
                assert!(fake.object(&Resource::namespaces(), None, "telo-app-shop").is_none());
                assert!(fake.object(&Resource::deployments(), Some("telo-app-shop"), "app").is_none());
            })
            .await;
    }

    #[tokio::test]
    async fn an_object_deleted_or_taken_over_is_applied_again_on_the_next_watch_event() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                let applier = applier_of(&fake);
                let _watching = applier.watch();
                applier.want("app-shop", &kinds(), objects(2)).await.unwrap();
                fake.clear_writes();
                fake.remove(&Resource::services(), Some("telo-app-shop"), "app");
                until("the Service applied again", || {
                    fake.object(&Resource::services(), Some("telo-app-shop"), "app").is_some()
                })
                .await;
                assert_eq!(patches(&fake).len(), 1);
                fake.clear_writes();
                fake.edit(&Resource::deployments(), Some("telo-app-shop"), "app", |deployment| {
                    deployment["spec"]["replicas"] = json!(9)
                });
                until("the Deployment applied again", || {
                    fake.object(&Resource::deployments(), Some("telo-app-shop"), "app").unwrap()["spec"]["replicas"]
                        == 2
                })
                .await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert_eq!(patches(&fake).len(), 1);
                // A namespace deleted takes what is in it, and all of it is put back.
                fake.clear_writes();
                fake.remove(&Resource::namespaces(), None, "telo-app-shop");
                until("the Deployment back", || {
                    fake.object(&Resource::deployments(), Some("telo-app-shop"), "app").is_some()
                })
                .await;
                until("the Service back", || {
                    fake.object(&Resource::services(), Some("telo-app-shop"), "app").is_some()
                })
                .await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert_eq!(applier.want("app-shop", &kinds(), objects(2)).await.unwrap(), Converged::default());
            })
            .await;
    }

    #[tokio::test]
    async fn a_namespace_is_made_then_bound_then_watched_and_nothing_namespaced_is_watched_across_the_cluster() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                fake.enforce_bindings(ROLE, &[]);
                let applier = applier_of(&fake);
                let _watching = applier.watch();
                assert_eq!(applier.want("app-shop", &kinds(), objects(2)).await.unwrap().applied, 3);
                let binding = fake.object(&Resource::role_bindings(), Some("telo-app-shop"), BINDING).unwrap();
                assert_eq!(binding["roleRef"]["name"], ROLE);
                assert_eq!(binding["subjects"], json!([{ "kind": "ServiceAccount", "name": "telo-agent", "namespace": "telo-agent" }]));
                let requests = fake.requests();
                let at = |request: &str| requests.iter().position(|made| made == request).unwrap_or_else(|| panic!("{request}: {requests:?}"));
                let made = at("PATCH /api/v1/namespaces/telo-app-shop");
                let bound = at("PATCH /apis/rbac.authorization.k8s.io/v1/namespaces/telo-app-shop/rolebindings/agent");
                let listed = at("GET /apis/apps/v1/namespaces/telo-app-shop/deployments");
                assert!(made < bound && bound < listed, "{requests:?}");
                assert!(at("GET /api/v1/namespaces/telo-app-shop/services") > bound);
                for kind in [Resource::deployments(), Resource::services(), Resource::secrets(), Resource::pods(), Resource::stateful_sets()] {
                    let everywhere = format!("GET {}", kind.collection(None));
                    // codeql[rust/cleartext-logging] a collection path (`/api/v1/secrets`), not a secret.
                    assert!(!requests.contains(&everywhere), "{everywhere}");
                }
                // A namespace set up before is written nothing when another start sets it up again.
                drop(_watching);
                fake.clear_writes();
                let started = applier_of(&fake);
                let _watching = started.watch();
                assert_eq!(started.want("app-shop", &kinds(), objects(2)).await.unwrap(), Converged::default());
                assert_eq!(fake.writes(), Vec::<String>::new());
            })
            .await;
    }

    #[tokio::test]
    async fn a_refusal_in_a_namespace_of_the_agents_puts_its_binding_there_again() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                fake.enforce_bindings(ROLE, &[]);
                let applier = applier_of(&fake);
                let _watching = applier.watch();
                applier.want("app-shop", &kinds(), objects(2)).await.unwrap();
                fake.remove(&Resource::role_bindings(), Some("telo-app-shop"), BINDING);
                fake.remove(&Resource::services(), Some("telo-app-shop"), "app");
                until("the Service applied again", || {
                    fake.object(&Resource::services(), Some("telo-app-shop"), "app").is_some()
                })
                .await;
                assert!(fake.object(&Resource::role_bindings(), Some("telo-app-shop"), BINDING).is_some());
            })
            .await;
    }

    /// A change of nobody's fields, by which a test tells how far a watch came.
    fn mark(fake: &FakeCluster, mark: u64) {
        fake.set_status(&Resource::deployments(), Some("telo-app-shop"), "app", json!({ "mark": mark }));
    }

    fn marked(applier: &Applier, mark: u64) -> bool {
        let shown = applier.shown(&Resource::deployments(), Some("telo-app-shop"), "app");
        shown.is_some_and(|shown| shown.status["mark"] == mark)
    }

    fn deployment_wanted(applier: &Applier) -> Wanted {
        let state = applier.state.borrow();
        let deployment = state.wanted["app-shop"].values().find(|wanted| wanted.resource == Resource::deployments());
        deployment.unwrap().clone()
    }

    fn replicas(fake: &FakeCluster) -> Option<u64> {
        fake.object(&Resource::deployments(), Some("telo-app-shop"), "app")?["spec"]["replicas"].as_u64()
    }

    #[tokio::test]
    async fn what_a_watch_shows_late_of_before_an_apply_is_no_drift() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                let applier = applier_of(&fake);
                let _watching = applier.watch();
                applier.want("app-shop", &kinds(), objects(2)).await.unwrap();
                fake.clear_writes();
                fake.hold_events(&Resource::deployments());
                mark(&fake, 1);
                applier.want("app-shop", &kinds(), objects(3)).await.unwrap();
                mark(&fake, 2);
                fake.show_events();
                until("the last of it shown", || marked(&applier, 2)).await;
                assert_eq!(patches(&fake).len(), 1);
                // An apply that changes nothing has no event of its own to wait for.
                applier.apply_one(&deployment_wanted(&applier)).await.unwrap();
                mark(&fake, 3);
                until("what comes after shown", || marked(&applier, 3)).await;
            })
            .await;
    }

    #[tokio::test]
    async fn what_somebody_else_does_right_after_an_apply_is_put_back_however_it_is_learned() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let fake = FakeCluster::start().await;
                let (deployments, namespace) = (Resource::deployments(), Some("telo-app-shop"));
                let applier = applier_of(&fake);
                let _watching = applier.watch();
                applier.want("app-shop", &kinds(), objects(2)).await.unwrap();
                let takes_over = || {
                    fake.edit(&deployments, namespace, "app", |deployment| deployment["spec"]["replicas"] = json!(9))
                };
                // Shown after the apply itself, and what was there before it.
                fake.hold_events(&deployments);
                mark(&fake, 1);
                applier.want("app-shop", &kinds(), objects(3)).await.unwrap();
                takes_over();
                fake.show_events();
                until("the change put back", || replicas(&fake) == Some(3)).await;
                // The same of a deletion.
                fake.hold_events(&deployments);
                mark(&fake, 2);
                applier.want("app-shop", &kinds(), objects(4)).await.unwrap();
                fake.remove(&deployments, namespace, "app");
                fake.show_events();
                until("the Deployment back", || replicas(&fake) == Some(4)).await;
                // The watch lost before it showed any of it, only the next list has it.
                fake.hold_events(&deployments);
                applier.want("app-shop", &kinds(), objects(5)).await.unwrap();
                takes_over();
                fake.drop_watches(&deployments);
                until("the change put back", || replicas(&fake) == Some(5)).await;
                // Nor does the apply's own event come any more, and what follows the list is no older.
                fake.hold_events(&deployments);
                applier.want("app-shop", &kinds(), objects(7)).await.unwrap();
                mark(&fake, 3);
                fake.drop_watches(&deployments);
                until("it is listed", || marked(&applier, 3)).await;
                takes_over();
                until("the change put back", || replicas(&fake) == Some(7)).await;
                // Shown before the apply was answered.
                let held = fake.hold_applies("app");
                let applying = tokio::task::spawn_local({
                    let applier = Rc::clone(&applier);
                    async move { applier.want("app-shop", &kinds(), objects(6)).await }
                });
                held.answered().await;
                takes_over();
                mark(&fake, 4);
                until("it is shown", || marked(&applier, 4)).await;
                held.release();
                applying.await.unwrap().unwrap();
                until("the change put back", || replicas(&fake) == Some(6)).await;
                // The same, of an apply that changed nothing.
                mark(&fake, 5);
                until("the watch goes on", || marked(&applier, 5)).await;
                let held = fake.hold_applies("app");
                let applying = tokio::task::spawn_local({
                    let (applier, wanted) = (Rc::clone(&applier), deployment_wanted(&applier));
                    async move { applier.apply_one(&wanted).await }
                });
                held.answered().await;
                takes_over();
                mark(&fake, 6);
                until("it is shown", || marked(&applier, 6)).await;
                held.release();
                applying.await.unwrap().unwrap();
                until("the change put back", || replicas(&fake) == Some(6)).await;
            })
            .await;
    }
}
