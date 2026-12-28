//! What one environment's provisioner says it supplies: read when its item names an offering and after each rollout,
//! and kept in the ledger with why it could not be, so that a pass carries it. No Node twin.

use std::cell::RefCell;
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use telo_agent_protocol::{NeedType, ObservedNeedOffering};
use telorun_provisioner_protocol::{Call, Offering, Outcome, OFFERING_PATH, REFUSAL_RETRY_INTERVAL};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::provisioner::{ask, cut, Asked};
use super::{NeedClaims, Next, Turn};
use crate::ledger::{read_document, write_document, Kind, LedgerError};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    /// The deployment that was asked.
    deployment_id: String,
    said: ObservedNeedOffering,
}

impl Record {
    fn answers(&self) -> bool {
        self.said.message.is_none()
    }
}

#[derive(Default)]
struct State {
    read: bool,
    record: Option<Record>,
    /// When a provisioner that did not say it is asked again: at once where this is `None`.
    again: Option<Instant>,
    pending: u32,
}

pub struct Offered {
    pub environment: String,
    pub wake: Notify,
    state: RefCell<State>,
}

impl Offered {
    pub fn new(environment: &str) -> Rc<Self> {
        Rc::new(Self { environment: environment.to_owned(), wake: Notify::new(), state: RefCell::default() })
    }

    pub fn observed(&self) -> Option<ObservedNeedOffering> {
        self.state.borrow().record.as_ref().map(|record| record.said.clone())
    }

    pub async fn step(&self, owner: &NeedClaims, turn: &mut Turn) -> Result<Next, LedgerError> {
        let ledger = owner.context.holdings.ledger();
        if !self.state.borrow().read {
            let record = read_document(ledger, Kind::NeedOffering, &self.environment).await?;
            let mut state = self.state.borrow_mut();
            (state.read, state.record) = (true, record);
        }
        let named = owner.offering_of(&self.environment).await?;
        let other = |record: &Record| named.as_ref() != Some(&record.said.need_offering_id);
        if self.state.borrow().record.as_ref().is_some_and(other) {
            // Of an offering its item names no more.
            ledger.remove(Kind::NeedOffering, &self.environment).await?;
            let mut state = self.state.borrow_mut();
            (state.record, state.again, state.pending) = (None, None, 0);
        }
        let Some(offering_id) = named else {
            *turn = Turn::default();
            // Its item may name one again since it was read.
            let named = owner.offering_of(&self.environment).await?.is_some();
            return Ok(if named { Next::Now } else { Next::Over });
        };
        let serving = owner.view(&self.environment).map(|view| view.deployment_id);
        {
            let mut state = self.state.borrow_mut();
            let of_it = state.record.as_ref().is_some_and(|record| Some(&record.deployment_id) == serving.as_ref());
            if !of_it {
                (state.again, state.pending) = (None, 0);
            }
            let said = of_it && state.record.as_ref().is_some_and(Record::answers);
            let waits = state.again.filter(|again| *again > Instant::now());
            // One that serves nothing yet is not started for this.
            if serving.is_none() || said || waits.is_some() {
                *turn = Turn::default();
                return Ok(waits.filter(|_| !said).map_or(Next::Idle, Next::At));
            }
        }
        let callable = match owner.callable(&self.environment, turn, &self.wake).await {
            Ok(callable) => callable,
            Err(None) => return Ok(Next::Now),
            // Nothing is said of one that was not asked: what cannot be called is the environment's own to tell.
            Err(Some(_)) => return Ok(Next::Idle),
        };
        let pending = self.state.borrow().pending;
        owner.faults.reached("offering.calling").await;
        let asked = Asked { call: Call::GetOffering, path: OFFERING_PATH.to_owned(), body: None };
        let outcome = ask(callable.at, asked, pending).await.outcome;
        *turn = Turn::default();
        let failed = |message: String| ObservedNeedOffering {
            need_offering_id: offering_id.clone(),
            r#type: None,
            version: None,
            features: None,
            external: None,
            message: Some(cut(&message)),
        };
        let (said, wait) = match outcome {
            Outcome::Offering(offering) => match within_bounds(said(&offering_id, offering)) {
                Ok(said) => (said, None),
                Err(why) => (failed(why), Some(REFUSAL_RETRY_INTERVAL)),
            },
            Outcome::Pending { message, delay, .. } => (failed(message), Some(delay)),
            Outcome::Refused { message } => (failed(message), Some(REFUSAL_RETRY_INTERVAL)),
            // The answers of the other calls, which the protocol's reader gives for none of a `GET`.
            Outcome::Ready(_) | Outcome::Gone => return Ok(Next::Now),
        };
        if let Some(why) = &said.message {
            tracing::warn!(environment = self.environment, why, "what an offering supplies could not be read");
        }
        let record = Record { deployment_id: callable.view.deployment_id, said };
        owner.faults.reached("offering.called").await;
        if self.state.borrow().record.as_ref() != Some(&record) {
            write_document(ledger, Kind::NeedOffering, &self.environment, &record).await?;
            owner.faults.reached("offering.recorded").await;
        }
        let mut state = self.state.borrow_mut();
        state.record = Some(record);
        state.pending = if wait.is_some() { state.pending.saturating_add(1) } else { 0 };
        state.again = wait.map(|wait| Instant::now() + wait);
        drop(state);
        owner.changed();
        Ok(Next::Now)
    }
}

fn said(offering_id: &str, offering: Offering) -> ObservedNeedOffering {
    ObservedNeedOffering {
        need_offering_id: offering_id.to_owned(),
        r#type: Some(NeedType { module: offering.need_type.module, name: offering.need_type.name }),
        version: Some(offering.version),
        features: Some(offering.features),
        external: Some(offering.external),
        message: None,
    }
}

/// An answer as a report may carry it: held to the contract by its own reader, which names what is past it.
fn within_bounds(said: ObservedNeedOffering) -> Result<ObservedNeedOffering, String> {
    let of_type = said.r#type.iter().flat_map(|of| [&of.module, &of.name]);
    let mut words = of_type.chain(&said.version).chain(said.features.iter().flatten());
    if words.any(|word| word.contains('\0')) {
        return Err("the provisioner's answer is past a bound: it holds a NUL".to_owned());
    }
    let written = serde_json::to_vec(&said).map_err(|error| error.to_string())?;
    serde_json::from_slice(&written).map_err(|error| format!("the provisioner's answer is past a bound: {error}"))
}
