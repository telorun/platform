//! **Need offerings and need claims** (`packages/agent-protocol/README.md` §4.8): asks the provisioners of the
//! offerings' environments that run here what they supply, has them make and remove the claims the desired state
//! names, and keeps what is reported of both. One task per claim (`claim.rs`) and per environment holding an offering
//! (`offering.rs`), each level-triggered: it decides from the ledger, and what it did is in the ledger before anything
//! rests on it. Where a provisioner is called, and who reaches the environment, is the driver's
//! ([`crate::driver::Offerings`]). No Node twin.

mod claim;
mod offering;
mod provisioner;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use telo_agent_protocol::{
    Desired, DesiredEnvironment, NeedClaimState, ObservedNeedClaim, ObservedNeedOffering, SealedInputs, SealingKey,
};
use telorun_provisioner_protocol::MAX_CALLS_PER_OFFERING;
use tokio::sync::{AcquireError, Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::spawn_local;
use tokio::time::{sleep, sleep_until, Instant};

use self::claim::Claim;
use self::offering::Offered;
use crate::control_plane::Backoff;
use crate::driver::{Context, Driver, Faults, OfferingView};
use crate::holdings::{Changed, Head};
use crate::ledger::{Kind, LedgerError};
use crate::scale_to_zero::callers::Calling;

pub struct NeedClaims {
    driver: Rc<dyn Driver>,
    context: Context,
    faults: Faults,
    /// What values are sealed to, once an answer said it.
    key: RefCell<Option<SealingKey>>,
    claims: RefCell<BTreeMap<String, Rc<Claim>>>,
    /// By the environment that holds each.
    offerings: RefCell<BTreeMap<String, Rc<Offered>>>,
    /// The calls each environment's provisioner has at once.
    turns: RefCell<BTreeMap<String, Arc<Semaphore>>>,
}

/// How a claim stands, as a report says it.
#[derive(Clone, PartialEq)]
pub struct ClaimView {
    pub state: NeedClaimState,
    pub message: Option<String>,
    pub internal: Option<SealedInputs>,
    pub external: Option<SealedInputs>,
}

/// Without the envelopes, which no log is to hold.
impl fmt::Debug for ClaimView {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.debug_struct("ClaimView")
            .field("state", &self.state)
            .field("message", &self.message)
            .field("internal", &self.internal.is_some())
            .field("external", &self.external.is_some())
            .finish()
    }
}

/// What comes after a step of a task.
enum Next {
    Now,
    At(Instant),
    Idle,
    /// Nothing is left of what it was for.
    Over,
}

/// What a task holds from when a call is wanted until it is over.
#[derive(Default)]
struct Turn {
    /// Whose provisioner it is for.
    environment: String,
    calling: Option<Calling>,
    /// Its place in the queue for one of the environment's calls, kept from step to step until it is one.
    queued: Option<Pin<Box<dyn Future<Output = Result<OwnedSemaphorePermit, AcquireError>>>>>,
    permit: Option<OwnedSemaphorePermit>,
}

impl Turn {
    /// Gives up its call and its place in the queue for one.
    fn give_up(&mut self) {
        (self.queued, self.permit) = (None, None);
    }
}

/// A provisioner that can be called now.
struct Callable {
    at: SocketAddr,
    view: OfferingView,
}

impl NeedClaims {
    /// `None` where the driver lets no claimant reach an offering.
    pub async fn start(driver: Rc<dyn Driver>, context: Context, faults: Faults) -> Result<Option<Rc<Self>>, LedgerError> {
        if driver.offerings().is_none() {
            return Ok(None);
        }
        let me = Rc::new(Self {
            driver,
            context,
            faults,
            key: RefCell::default(),
            claims: RefCell::default(),
            offerings: RefCell::default(),
            turns: RefCell::default(),
        });
        let weak = Rc::downgrade(&me);
        if let Some(offers) = me.driver.offerings() {
            offers.watch(Rc::new(move |environment| {
                if let Some(me) = weak.upgrade() {
                    me.woken(environment);
                }
            }));
        }
        let holdings = &me.context.holdings;
        let ledger = holdings.ledger();
        for id in ledger.ids(Kind::NeedClaimRecord).await? {
            if holdings.need_claims.get(&id).is_none() {
                ledger.remove(Kind::NeedClaimRecord, &id).await?;
            }
        }
        for id in ledger.ids(Kind::NeedOffering).await? {
            if holdings.environments.get(&id).is_none() {
                ledger.remove(Kind::NeedOffering, &id).await?;
            }
        }
        holdings.need_claims.ids().iter().for_each(|id| me.claim(id));
        me.take_offerings(&holdings.environments.ids()).await?;
        Ok(Some(me))
    }

    /// Takes an answer whose items are in the ledger.
    pub async fn take(self: &Rc<Self>, desired: &Desired, changed: &Changed) -> Result<(), LedgerError> {
        let key = Some(&desired.control_plane_sealing_key);
        let another = self.key.borrow().as_ref() != key;
        if another {
            *self.key.borrow_mut() = key.cloned();
        }
        changed.need_claims.iter().for_each(|id| self.claim(id));
        let held = &self.context.holdings.need_claims;
        for (id, claim) in self.claims.borrow().iter() {
            if another || held.get(id).is_none() {
                claim.wake.notify_one();
            }
        }
        self.take_offerings(&changed.environments).await
    }

    /// Has a claim's task look at its item, and begins one where it has none.
    fn claim(self: &Rc<Self>, id: &str) {
        if let Some(claim) = self.claims.borrow().get(id) {
            claim.wake.notify_one();
            return;
        }
        let claim = Claim::new(id);
        self.claims.borrow_mut().insert(id.to_owned(), Rc::clone(&claim));
        let me = Rc::clone(self);
        spawn_local(async move {
            let mut turn = Turn::default();
            me.steps(&claim.wake, &claim.id, async || claim.step(&me, &mut turn).await).await;
            me.claims.borrow_mut().remove(&claim.id);
        });
    }

    /// Has the offering of each of these environments looked at, where its item names one or did.
    async fn take_offerings(self: &Rc<Self>, environments: &[String]) -> Result<(), LedgerError> {
        for id in environments {
            if let Some(offered) = self.offerings.borrow().get(id) {
                offered.wake.notify_one();
                continue;
            }
            let recorded = self.context.holdings.ledger().read(Kind::NeedOffering, id).await?.is_some();
            if self.offering_of(id).await?.is_none() && !recorded {
                continue;
            }
            let offered = Offered::new(id);
            self.offerings.borrow_mut().insert(id.clone(), Rc::clone(&offered));
            let me = Rc::clone(self);
            spawn_local(async move {
                let mut turn = Turn::default();
                me.steps(&offered.wake, &offered.environment, async || offered.step(&me, &mut turn).await).await;
                me.offerings.borrow_mut().remove(&offered.environment);
            });
        }
        Ok(())
    }

    /// Takes steps until nothing is left to.
    async fn steps(&self, wake: &Notify, of: &str, mut step: impl AsyncFnMut() -> Result<Next, LedgerError>) {
        let mut backoff = Backoff::default();
        loop {
            match step().await {
                Ok(Next::Over) => return,
                Ok(next) => {
                    backoff.reset();
                    match next {
                        Next::At(at) => tokio::select! {
                            () = sleep_until(at) => {}
                            () = wake.notified() => {}
                        },
                        Next::Idle => wake.notified().await,
                        Next::Now | Next::Over => tokio::task::yield_now().await,
                    }
                }
                Err(error) => {
                    tracing::warn!(of, %error, "a step is tried again");
                    sleep(backoff.next(None)).await;
                }
            }
        }
    }

    /// The offering an environment's item names, while it is present.
    async fn offering_of(&self, environment: &str) -> Result<Option<String>, LedgerError> {
        Ok(match self.context.holdings.environment(environment).await? {
            Some(DesiredEnvironment::Present(item)) => item.need_offering_id,
            _ => None,
        })
    }

    /// The driver says another thing of an offering's environment.
    fn woken(&self, environment: &str) {
        if let Some(offered) = self.offerings.borrow().get(environment) {
            offered.wake.notify_one();
        }
        for claim in self.claims.borrow().values().filter(|claim| claim.of(environment)) {
            claim.wake.notify_one();
        }
    }

    fn view(&self, environment: &str) -> Option<OfferingView> {
        self.driver.offerings()?.offering(environment)
    }

    /// The provisioner of an environment, once it can be called and `turn` holds one of its calls; `Err(None)` once
    /// one of them came after a wait, or `wake` was notified during it, when whatever was decided is to be looked at
    /// again; otherwise why it cannot be called, its environment being started meanwhile where it sleeps.
    async fn callable(&self, environment: &str, turn: &mut Turn, wake: &Notify) -> Result<Callable, Option<String>> {
        if !self.context.holdings.environments.get(environment).is_some_and(|head| head.present) {
            *turn = Turn::default();
            return Err(Some("The target does not run the offering's environment.".to_owned()));
        }
        if turn.environment != environment {
            *turn = Turn { environment: environment.to_owned(), ..Turn::default() };
        }
        if turn.calling.is_none() {
            turn.calling = self.driver.offerings().map(|offers| offers.calling(environment));
        }
        let Some(view) = self.view(environment) else {
            turn.give_up();
            return Err(Some("The offering's environment has served no provisioner here yet.".to_owned()));
        };
        let at = match (&view.provisioner, &view.addresses) {
            (Ok(at), Some(_)) => *at,
            (Err(why), _) => {
                turn.give_up();
                return Err(Some(why.clone()));
            }
            (_, None) => {
                turn.give_up();
                return Err(Some("The addresses of the offering's environment are not known yet.".to_owned()));
            }
        };
        if turn.permit.is_none() {
            let queued = turn.queued.get_or_insert_with(|| {
                let mut turns = self.turns.borrow_mut();
                turns.retain(|_, of| Arc::strong_count(of) > 1);
                let of = turns.entry(environment.to_owned());
                Box::pin(Arc::clone(of.or_insert_with(|| Arc::new(Semaphore::new(MAX_CALLS_PER_OFFERING)))).acquire_owned())
            });
            tokio::select! {
                permit = queued => {
                    // It is never closed.
                    (turn.permit, turn.queued) = (permit.ok(), None);
                }
                () = wake.notified() => {}
            }
            return Err(None);
        }
        Ok(Callable { at, view })
    }

    fn changed(&self) {
        self.context.changed.notify_one();
    }

    // ---- what is reported

    /// How a claim stands under the generation the ledger holds; `None` while that is not decided, and for one that
    /// is gone and was told so to a control plane that does not name it.
    pub fn observed(&self, id: &str, head: &Head) -> Option<ClaimView> {
        self.claims.borrow().get(id)?.observed(head)
    }

    /// What each environment holding an offering said of it last, by the environment.
    pub fn observed_offerings(&self) -> Vec<(String, ObservedNeedOffering)> {
        let offerings = self.offerings.borrow();
        offerings.iter().filter_map(|(id, offered)| Some((id.clone(), offered.observed()?))).collect()
    }

    /// The control plane answered a report carrying these: it holds the values they carried, which are let go of.
    pub fn answered(&self, reported: &[ObservedNeedClaim]) {
        let claims = self.claims.borrow();
        for claim in reported {
            if let Some(held) = claims.get(&claim.need_claim_id) {
                held.answered(claim);
            }
        }
    }

    /// The control plane asks for everything again, the values too, which nothing here has: every present claim is
    /// called once more.
    pub fn resend(&self) {
        let present: BTreeSet<String> = {
            let heads = self.context.holdings.need_claims.all();
            heads.into_iter().filter(|(_, head)| head.present).map(|(id, _)| id).collect()
        };
        for claim in self.claims.borrow().values().filter(|claim| present.contains(&claim.id)) {
            claim.resend();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
