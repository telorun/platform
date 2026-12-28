//! One need claim: `PUT` by its present item, `DELETE` by its absent one. A present one is judged by the protocol's own
//! rule (`need_claim_standing`) against what its last call was made for; what the control plane answered a report of
//! is the only thing recorded, so a kill before that calls again and a restart after it does not. No Node twin.

use std::cell::RefCell;
use std::pin::pin;
use std::rc::Rc;

use aws_lc_rs::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use telo_agent_protocol::{
    need_claim_standing, seal_need_claim_values, AbsentNeedClaim, DesiredNeedClaim, NeedClaimBasis, NeedClaimSealedFor,
    NeedClaimState, NeedClaimValuesError, ObservedNeedClaim, PresentNeedClaim, SealedInputs, SealingKey,
};
use telorun_provisioner_protocol::{
    delay_after, Call, ClaimId, ClaimRequest, ClaimValues, Need, Outcome, PendingReason, REFUSAL_RETRY_INTERVAL,
};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::provisioner::{ask, cut, Asked, Reply};
use super::{Callable, ClaimView, NeedClaims, Next, Turn};
use crate::driver::OfferingView;
use crate::holdings::Head;
use crate::ledger::{read_document, write_document, Kind, LedgerError};

/// What the ledger keeps of a claim's calls: nothing of a value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Record {
    /// The control plane answered a report of the values this was called for.
    Ready(Basis),
    /// The provisioner answered that it is gone, to the absent item of this generation.
    Gone { generation: u64 },
}

/// A [`NeedClaimBasis`] as the ledger holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Basis {
    request: String,
    attempt: u64,
    sealing_key: String,
    offering_deployment_id: String,
}

impl From<NeedClaimBasis> for Basis {
    fn from(basis: NeedClaimBasis) -> Self {
        let NeedClaimBasis { request, attempt, sealing_key, offering_deployment_id } = basis;
        Self { request, attempt, sealing_key, offering_deployment_id }
    }
}

impl From<Basis> for NeedClaimBasis {
    fn from(basis: Basis) -> Self {
        let Basis { request, attempt, sealing_key, offering_deployment_id } = basis;
        Self { request, attempt, sealing_key, offering_deployment_id }
    }
}

/// The sealed values of one answer, until a report carrying them is answered.
struct Values {
    basis: NeedClaimBasis,
    internal: SealedInputs,
    external: Option<SealedInputs>,
}

#[derive(Default)]
struct State {
    /// Its record was read since the agent started; `record` is it.
    read: bool,
    record: Option<Record>,
    /// Everything was asked for again before its record was read.
    stale: bool,
    /// Of the item it was judged by last.
    generation: u64,
    offering_environment_id: String,
    /// `None` before it was judged.
    stands: Option<NeedClaimState>,
    message: Option<String>,
    /// What the last call was made for, or is to be; the deployment alone for a `DELETE`.
    last: Option<NeedClaimBasis>,
    deleted_from: Option<String>,
    values: Option<Values>,
    /// What the values the control plane answered a report of were made for, to be recorded.
    answered: Option<NeedClaimBasis>,
    /// It is to be called now, or, unless anything changes, at this instant.
    due: bool,
    again: Option<Instant>,
    /// Answers in a row that left it pending.
    pending: u32,
    /// That it is gone was reported and answered.
    told: bool,
}

impl State {
    fn is(&self, state: NeedClaimState) -> bool {
        self.stands == Some(state)
    }

    fn call_now(&mut self) {
        (self.due, self.again, self.pending) = (true, None, 0);
    }

    fn call_after(&mut self, wait: std::time::Duration) {
        self.again = Some(Instant::now() + wait);
    }
}

/// What a claim's item asks for now.
enum Judged {
    Present { item: PresentNeedClaim, key: SealingKey, now: NeedClaimBasis },
    Absent(AbsentNeedClaim),
    /// Nothing can be judged before an answer named the control plane's key.
    Waits,
    /// Its item is held no more.
    Gone,
}

pub struct Claim {
    pub id: String,
    pub wake: Notify,
    state: RefCell<State>,
}

impl Claim {
    pub fn new(id: &str) -> Rc<Self> {
        Rc::new(Self { id: id.to_owned(), wake: Notify::new(), state: RefCell::default() })
    }

    /// Whether it is of the offering of this environment.
    pub fn of(&self, environment: &str) -> bool {
        self.state.borrow().offering_environment_id == environment
    }

    pub fn observed(&self, head: &Head) -> Option<ClaimView> {
        let state = self.state.borrow();
        let stands = state.stands.clone().filter(|_| state.generation == head.generation)?;
        if stands == NeedClaimState::Absent && !head.listed && state.told {
            return None;
        }
        let values = state.values.as_ref().filter(|_| stands == NeedClaimState::Ready);
        Some(ClaimView {
            message: state.message.clone(),
            internal: values.map(|values| values.internal.clone()),
            external: values.and_then(|values| values.external.clone()),
            state: stands,
        })
    }

    pub fn answered(&self, reported: &ObservedNeedClaim) {
        let mut state = self.state.borrow_mut();
        state.told |= reported.state == NeedClaimState::Absent && state.is(NeedClaimState::Absent);
        let carried = |values: &Values| reported.internal.as_ref() == Some(&values.internal);
        if state.values.as_ref().is_some_and(carried) {
            state.answered = state.values.take().map(|values| values.basis);
            self.wake.notify_one();
        }
    }

    pub fn resend(&self) {
        let mut state = self.state.borrow_mut();
        (state.last, state.values, state.answered) = (None, None, None);
        if state.stands.is_some() {
            (state.stands, state.message) = (Some(NeedClaimState::Pending), None);
        }
        state.stale = !state.read;
        self.wake.notify_one();
    }

    pub async fn step(&self, owner: &NeedClaims, turn: &mut Turn) -> Result<Next, LedgerError> {
        let judged = self.judge(owner).await?;
        let environment = match &judged {
            Judged::Present { item, .. } => item.offering_environment_id.clone(),
            Judged::Absent(item) => item.offering_environment_id.clone(),
            Judged::Waits => return Ok(Next::Idle),
            Judged::Gone => {
                owner.context.holdings.ledger().remove(Kind::NeedClaimRecord, &self.id).await?;
                // Named again while that was removed, it is a claim again.
                let named = owner.context.holdings.need_claims.get(&self.id).is_some();
                if named {
                    *self.state.borrow_mut() = State::default();
                }
                return Ok(if named { Next::Now } else { Next::Over });
            }
        };
        {
            let mut state = self.state.borrow_mut();
            if state.again.is_some_and(|again| again <= Instant::now()) {
                (state.due, state.again) = (true, None);
            }
            if !state.due {
                *turn = Turn::default();
                return Ok(state.again.map_or(Next::Idle, Next::At));
            }
        }
        let callable = match owner.callable(&environment, turn, &self.wake).await {
            Ok(callable) => callable,
            Err(None) => return Ok(Next::Now),
            Err(Some(why)) => {
                self.waits(owner, why);
                return Ok(Next::Idle);
            }
        };
        self.call(owner, judged, callable).await?;
        *turn = Turn::default();
        Ok(Next::Now)
    }

    /// Why its provisioner cannot be called, where its answer is waited for.
    fn waits(&self, owner: &NeedClaims, why: String) {
        let mut state = self.state.borrow_mut();
        let waits = state.is(NeedClaimState::Pending) || state.is(NeedClaimState::Deleting);
        if waits && state.message.as_ref() != Some(&why) {
            state.message = Some(cut(&why));
            owner.changed();
        }
    }

    // ---- how it stands

    /// Holds how it stands to its item and to what its offering's environment is now. What this decides is of this
    /// task alone but for what [`Self::answered`] and [`Self::resend`] take from it.
    async fn judge(&self, owner: &NeedClaims) -> Result<Judged, LedgerError> {
        let holdings = &owner.context.holdings;
        let Some(item) = holdings.need_claim(&self.id).await? else { return Ok(Judged::Gone) };
        if !self.state.borrow().read {
            let record = read_document(holdings.ledger(), Kind::NeedClaimRecord, &self.id).await?;
            let mut state = self.state.borrow_mut();
            if let (Some(Record::Ready(basis)), false) = (&record, state.stale) {
                state.last = Some(basis.clone().into());
            }
            (state.read, state.stale, state.record) = (true, false, record);
        }
        self.record_answered(owner).await?;
        match item {
            DesiredNeedClaim::Present(item) => self.judge_present(owner, item).await,
            DesiredNeedClaim::Absent(item) => self.judge_absent(owner, item).await,
        }
    }

    /// Records that the control plane holds the values of a call.
    async fn record_answered(&self, owner: &NeedClaims) -> Result<(), LedgerError> {
        let Some(basis) = self.state.borrow().answered.clone() else { return Ok(()) };
        owner.faults.reached("claim.answered").await;
        let record = Record::Ready(basis.clone().into());
        write_document(owner.context.holdings.ledger(), Kind::NeedClaimRecord, &self.id, &record).await?;
        let mut state = self.state.borrow_mut();
        state.record = Some(record);
        if state.answered.as_ref() == Some(&basis) {
            state.answered = None;
        }
        drop(state);
        owner.faults.reached("claim.recorded").await;
        Ok(())
    }

    /// Lets go of what is recorded, which does not stand any more.
    async fn forget_record(&self, owner: &NeedClaims) -> Result<(), LedgerError> {
        if self.state.borrow().record.is_some() {
            owner.context.holdings.ledger().remove(Kind::NeedClaimRecord, &self.id).await?;
            self.state.borrow_mut().record = None;
            owner.faults.reached("claim.forgotten").await;
        }
        Ok(())
    }

    async fn judge_present(&self, owner: &NeedClaims, item: PresentNeedClaim) -> Result<Judged, LedgerError> {
        let Some(key) = owner.key.borrow().clone() else { return Ok(Judged::Waits) };
        let view = owner.view(&item.offering_environment_id);
        let (now, stands_anew) = {
            let mut state = self.state.borrow_mut();
            let was = state.stands.clone().filter(|was| {
                // It is made again: nothing of what it was before it was to be gone stands.
                !matches!(was, NeedClaimState::Deleting | NeedClaimState::Absent)
            });
            if was.is_none() && state.stands.is_some() {
                state.last = None;
            }
            // What is recorded of a run before this one is of a claim that was ready.
            let was = was.unwrap_or(NeedClaimState::Ready);
            let now = basis(&item, &key, view.as_ref(), state.last.as_ref());
            let asked_again = state.generation != 0 && item.generation > state.generation;
            let standing = need_claim_standing(state.last.as_ref().map(|last| (&was, last)), asked_again, &now);
            let before = (state.generation, state.stands.clone(), state.message.clone());
            state.generation = item.generation;
            state.offering_environment_id.clone_from(&item.offering_environment_id);
            let anew = standing.call && standing.state == NeedClaimState::Pending;
            if standing.call {
                state.call_now();
                state.last = Some(now.clone());
            }
            if anew {
                (state.message, state.values, state.answered) = (None, None, None);
            }
            state.stands = Some(standing.state);
            if before != (state.generation, state.stands.clone(), state.message.clone()) {
                owner.changed();
            }
            (now, anew)
        };
        if stands_anew {
            self.forget_record(owner).await?;
        }
        Ok(Judged::Present { item, key, now })
    }

    async fn judge_absent(&self, owner: &NeedClaims, item: AbsentNeedClaim) -> Result<Judged, LedgerError> {
        let another = {
            let mut state = self.state.borrow_mut();
            let of_it = matches!(state.stands, Some(NeedClaimState::Deleting | NeedClaimState::Absent));
            state.offering_environment_id.clone_from(&item.offering_environment_id);
            let another = !of_it || state.generation != item.generation;
            state.generation = item.generation;
            if another {
                (state.last, state.values, state.answered, state.message) = (None, None, None, None);
                (state.deleted_from, state.told) = (None, false);
                if state.record == Some(Record::Gone { generation: item.generation }) {
                    // Told by a run before this one, but where the control plane still names it.
                    (state.stands, state.told, state.due, state.again) = (Some(NeedClaimState::Absent), true, false, None);
                } else {
                    state.stands = Some(NeedClaimState::Deleting);
                    state.call_now();
                }
                owner.changed();
            }
            another && state.is(NeedClaimState::Deleting)
        };
        if another {
            self.forget_record(owner).await?;
        }
        let serving = owner.view(&item.offering_environment_id).map(|view| view.deployment_id);
        let mut state = self.state.borrow_mut();
        if state.is(NeedClaimState::Deleting) && state.deleted_from.is_some() && serving.is_some() && serving != state.deleted_from
        {
            state.deleted_from = serving;
            state.call_now();
        }
        drop(state);
        Ok(Judged::Absent(item))
    }

    // ---- a call

    /// Makes one call, and takes its answer unless something asked for another meanwhile.
    async fn call(&self, owner: &NeedClaims, judged: Judged, Callable { at, view }: Callable) -> Result<(), LedgerError> {
        let claim_id = match ClaimId::from_control_plane_id(&self.id) {
            Ok(claim_id) => claim_id,
            // The desired state is read strictly, so none is held.
            Err(error) => return Err(LedgerError(format!("{}: {error}", self.id))),
        };
        let asked = match &judged {
            Judged::Present { item, .. } => Asked {
                call: Call::PutClaim,
                path: claim_id.path(),
                body: Some(request(item, &view)?),
            },
            _ => Asked { call: Call::DeleteClaim, path: claim_id.path(), body: None },
        };
        let pending = {
            let mut state = self.state.borrow_mut();
            (state.due, state.again) = (false, None);
            match &judged {
                Judged::Present { now, .. } => state.last = Some(now.clone()),
                _ => state.deleted_from = Some(view.deployment_id.clone()),
            }
            state.pending
        };
        owner.faults.reached("claim.calling").await;
        let reply = {
            let mut answer = pin!(ask(at, asked, pending));
            loop {
                tokio::select! {
                    reply = &mut answer => break reply,
                    // One call at a time: what is asked meanwhile is judged now, so it is reported, and called next.
                    () = self.wake.notified() => {
                        if let Err(error) = self.judge(owner).await {
                            tracing::warn!(claim = self.id, %error, "it is looked at again once its call is over");
                            self.wake.notify_one();
                            break answer.await;
                        }
                    }
                }
            }
        };
        owner.faults.reached("claim.called").await;
        if self.state.borrow().due {
            return Ok(());
        }
        match judged {
            Judged::Present { key, now, .. } => self.made(owner, reply, &key, now),
            _ => self.removed(owner, reply.outcome).await?,
        }
        owner.changed();
        Ok(())
    }

    /// Takes the answer to a `PUT`.
    fn made(&self, owner: &NeedClaims, reply: Reply, key: &SealingKey, basis: NeedClaimBasis) {
        // Sealed as they are read: nothing of the values is held past here but the envelopes.
        let outcome = match reply.outcome {
            Outcome::Ready(values) => match self.sealed(owner, key, &values) {
                Ok((internal, external)) => Ok(Values { basis, internal, external }),
                Err(NeedClaimValuesError::Sealing(error)) => {
                    let message = format!("the provisioner's values cannot be sealed: {error}");
                    let delay = delay_after(None, self.state.borrow().pending);
                    Err(Outcome::Pending { reason: PendingReason::Transient, message, delay })
                }
                Err(field) => Err(Outcome::Refused { message: cut(&field.to_string()) }),
            },
            outcome => Err(outcome),
        };
        let mut state = self.state.borrow_mut();
        match outcome {
            Ok(values) => {
                (state.stands, state.message, state.pending) = (Some(NeedClaimState::Ready), None, 0);
                state.values = Some(values);
            }
            Err(Outcome::Refused { message }) => {
                tracing::warn!(claim = self.id, why = message, "a provisioner does not make a need claim");
                (state.stands, state.message, state.pending) = (Some(NeedClaimState::Failing), Some(message), 0);
                state.values = None;
                state.call_after(REFUSAL_RETRY_INTERVAL);
            }
            Err(Outcome::Pending { message, delay, .. }) => {
                tracing::info!(claim = self.id, why = message, "a need claim is not made yet");
                // Called again for a new deployment, a claim that is ready stays so until that is answered.
                if reply.answered || !state.is(NeedClaimState::Ready) {
                    (state.stands, state.message) = (Some(NeedClaimState::Pending), Some(message));
                    state.values = None;
                }
                state.pending = state.pending.saturating_add(1);
                state.call_after(delay);
            }
            // The answers of the other calls, which the protocol's reader gives for none of a `PUT`.
            Err(Outcome::Offering(_) | Outcome::Ready(_) | Outcome::Gone) => state.call_after(REFUSAL_RETRY_INTERVAL),
        }
    }

    fn sealed(
        &self,
        owner: &NeedClaims,
        key: &SealingKey,
        values: &ClaimValues,
    ) -> Result<(SealedInputs, Option<SealedInputs>), NeedClaimValuesError> {
        let target_id = &owner.context.session.target_id;
        let internal = seal_need_claim_values(key, &NeedClaimSealedFor::internal(target_id, &self.id), &values.internal)?;
        let sealed_for = NeedClaimSealedFor::external(target_id, &self.id);
        let external = values.external.as_ref().map(|values| seal_need_claim_values(key, &sealed_for, values));
        Ok((internal, external.transpose()?))
    }

    /// Takes the answer to a `DELETE`: gone, it is recorded before it is said.
    async fn removed(&self, owner: &NeedClaims, outcome: Outcome) -> Result<(), LedgerError> {
        if outcome == Outcome::Gone {
            let record = Record::Gone { generation: self.state.borrow().generation };
            owner.faults.reached("claim.gone").await;
            let written = write_document(owner.context.holdings.ledger(), Kind::NeedClaimRecord, &self.id, &record).await;
            let mut state = self.state.borrow_mut();
            if let Err(error) = written {
                // Asked again, the provisioner says the same.
                state.due = true;
                return Err(error);
            }
            state.record = Some(record);
            (state.stands, state.message, state.pending) = (Some(NeedClaimState::Absent), None, 0);
            drop(state);
            owner.faults.reached("claim.gone_recorded").await;
            return Ok(());
        }
        let mut state = self.state.borrow_mut();
        let (message, wait) = match outcome {
            Outcome::Pending { message, delay, .. } => {
                state.pending = state.pending.saturating_add(1);
                (Some(message), delay)
            }
            Outcome::Refused { message } => {
                state.pending = 0;
                (Some(message), REFUSAL_RETRY_INTERVAL)
            }
            // The answers of the other calls, which the protocol's reader gives for none of a `DELETE`.
            Outcome::Offering(_) | Outcome::Ready(_) | Outcome::Gone => (None, REFUSAL_RETRY_INTERVAL),
        };
        tracing::info!(claim = self.id, why = message.as_deref().unwrap_or_default(), "a need claim is not removed yet");
        state.message = message;
        state.call_after(wait);
        Ok(())
    }
}

/// What a call would be made for now. What is not known of the offering's environment, as while its instances are
/// made again after a start, is taken to be what it was at the last call: nothing says it is another.
fn basis(
    item: &PresentNeedClaim,
    key: &SealingKey,
    view: Option<&OfferingView>,
    last: Option<&NeedClaimBasis>,
) -> NeedClaimBasis {
    let last_addresses = || last.and_then(|last| last.request.split_once('.')).map_or("", |(_, addresses)| addresses);
    let addresses = match view.and_then(|view| view.addresses.as_ref()) {
        Some(addresses) => hex_digest(&addresses),
        None => last_addresses().to_owned(),
    };
    let deployment = view.map(|view| view.deployment_id.clone());
    NeedClaimBasis {
        request: format!("{}.{addresses}", hex_digest(&item.need)),
        attempt: item.attempt,
        sealing_key: key.x.clone(),
        offering_deployment_id: deployment
            .or_else(|| last.map(|last| last.offering_deployment_id.clone()))
            .unwrap_or_default(),
    }
}

fn hex_digest(of: &impl Serialize) -> String {
    let made = digest(&SHA256, &serde_json::to_vec(of).unwrap_or_default());
    made.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn request(item: &PresentNeedClaim, view: &OfferingView) -> Result<Vec<u8>, LedgerError> {
    let request = ClaimRequest {
        need: Need {
            path: item.need.path.clone(),
            version: item.need.version.clone(),
            features: item.need.features.clone(),
            parameters: item.need.parameters.clone(),
        },
        addresses: view.addresses.clone().unwrap_or_default(),
    };
    serde_json::to_vec(&request).map_err(|_| LedgerError(format!("{}: its request cannot be written", item.need_claim_id)))
}
