//! The relay claimants of an environment's offering reach it by, as a part of the environment's own step: it is in the
//! record before it is made and until it is gone, and leads where the environment's address does before anything is
//! ended for that. No Node twin.

use std::collections::BTreeMap;

use telo_agent_protocol::{Deployment, DesiredEnvironment, PresentEnvironment};
use telorun_deploy_protocol::OutcomeCode;

use super::super::claim_relay::wire::{Table, GENERATION};
use super::super::claim_relay::{lacks, ClaimRelays, Lacks, RelayPin, RelaySpec};
use super::super::instances::{EngineError, Seen};
use super::super::run::Run;
use crate::ledger::{read_document, Kind};
use super::{failed, names, Environment, Failure, Stopped, NO_ADDRESSES};

impl Environment {
    /// Has the relay there and leading by `table`, and answers once it does; none is where the environment holds no
    /// offering or has no port a claimant could reach. It is there from a first rollout on, before anything serves, so
    /// that claimants are let in by it: two that claim from each other wait for no instance. A driver whose packet
    /// filter leads claimants has none.
    pub(super) async fn relay(
        &self,
        environment: &PresentEnvironment,
        run: &mut Run,
        table: Table,
    ) -> Result<(), Stopped> {
        let Some(relays) = self.machine.relays() else { return Ok(()) };
        let held = environment.need_offering_id.is_some() && run.may_be_claimed();
        let (true, Some(subnet)) = (held, run.subnet) else {
            return self.forget_relay(relays, run).await;
        };
        let none = || Stopped(NO_ADDRESSES.to_owned());
        let reserved = run.reserve_relay_slot(&self.id, subnet.slots()).ok_or_else(none)?;
        let address = run.relay_address(&self.id).ok_or_else(none)?;
        let seen = relays.seen(&self.id).await?;
        let lacks = match lacks(run.claim_relay.as_ref(), address, seen.as_ref()) {
            Lacks::Nothing if relays.unreachable(&self.id) => {
                tracing::warn!(environment = self.id, "its claim relay cannot reach the agent, and is made anew");
                Lacks::Relay
            }
            lacks => lacks,
        };
        if lacks == Lacks::Relay {
            let pin = RelayPin { generation: GENERATION, image: relays.host.image().await? };
            if reserved || run.claim_relay.as_ref() != Some(&pin) {
                run.claim_relay = Some(pin.clone());
                self.keep(run).await?;
                self.faults("relay.recorded").await;
            }
            self.machine.note_relay_slots(&self.id, run);
            // What an earlier generation, or another range, left.
            relays.host.remove(&self.id).await?;
            // It leads there from its first look on.
            relays.write(&self.id, &table).await.map_err(Stopped)?;
            self.machine.instances.ensure_network(&names(environment), subnet).await?;
            // As before anything else is put in a network of an environment's own.
            self.machine.close_addresses().await?;
            let directory = relays.directory_of(&self.id);
            let spec = RelaySpec { environment_id: self.id.clone(), image: pin.image, directory, address };
            relays.host.make(&spec).await?;
            self.faults("relay.made").await;
        }
        if lacks != Lacks::Nothing {
            if let Err(error) = relays.host.start(&self.id).await {
                if matches!(error, EngineError::Refused(_)) {
                    // What does not start has no part in the next try.
                    relays.host.remove(&self.id).await?;
                }
                return Err(error.into());
            }
            relays.started(&self.id);
            self.faults("relay.started").await;
        }
        relays.lead(&self.id, &table).await.map_err(Stopped)?;
        if lacks != Lacks::Nothing {
            // Back in its claimants' networks, whose own steps need not ask for it.
            if let Err(error) = self.machine.admit_claimants(None).await {
                tracing::warn!(environment = self.id, why = error.why(), "a claimant does not reach it yet");
            }
        }
        Ok(())
    }

    /// Removes the relay the record holds, and then forgets it.
    async fn forget_relay(&self, relays: &ClaimRelays, run: &mut Run) -> Result<(), Stopped> {
        if run.claim_relay.is_none() {
            return Ok(());
        }
        relays.remove(&self.id).await?;
        run.claim_relay = None;
        run.relay_slots.remove(&self.id);
        self.keep(run).await?;
        self.machine.note_relay_slots(&self.id, run);
        Ok(())
    }

    /// Removes the relay before the network it is in, which goes with the environment.
    pub(super) async fn end_relay(&self, run: &Run) -> Result<(), Stopped> {
        match (self.machine.relays(), &run.claim_relay) {
            (Some(relays), Some(_)) => Ok(relays.remove(&self.id).await?),
            _ => Ok(()),
        }
    }

    /// Reserves an address for the relay of each offering it claims from here, in the record before the relay takes
    /// it, once its network is there. Whether there is one for each.
    async fn reserve_relays(&self, run: &mut Run) -> Result<bool, Stopped> {
        let (Some(_), Some(subnet)) = (self.machine.relays(), run.subnet) else { return Ok(true) };
        let (mut reserved, mut all) = (false, true);
        for offering in self.machine.holdings()?.claimed_by(&self.id) {
            let slot = run.reserve_relay_slot(&offering, subnet.slots());
            reserved |= slot == Some(true);
            all &= slot.is_some();
        }
        if reserved {
            self.keep(run).await?;
        }
        self.machine.note_relay_slots(&self.id, run);
        Ok(all)
    }

    /// An offering's environment the claims of `deployment` are of that does not let it yet: one that runs something
    /// its claimants could reach, or is about to, and whose relay is not in its network. One not looked at yet is about
    /// to.
    pub(super) async fn unadmitted(&self, deployment: &Deployment) -> Result<Option<String>, Stopped> {
        let Some(relays) = self.machine.relays() else { return Ok(None) };
        let holdings = self.machine.holdings()?;
        for offering in holdings.claimed_by_version(deployment) {
            if offering == self.id || relays.admits(&offering, &self.id) {
                continue;
            }
            let Some(DesiredEnvironment::Present(item)) = holdings.environment(&offering).await? else { continue };
            if item.need_offering_id.is_none() {
                continue;
            }
            let run: Option<Run> = read_document(holdings.ledger(), Kind::Run, &offering).await?;
            let run = run.unwrap_or_default();
            let over = |id: &str| run.last.as_ref().is_some_and(|last| last.deployment_id == id && last.finished_at.is_some());
            let to_come = !item.suspended && item.deployment.as_ref().is_some_and(|deployment| !over(&deployment.id));
            // Something runs, or is to, whose ports are not known to be out of a claimant's reach.
            let runs = run.serving.is_some() || run.rolling.is_some();
            if (runs && run.may_be_claimed()) || (!runs && to_come) {
                return Ok(Some(offering));
            }
        }
        Ok(None)
    }

    /// Has it reach the offerings here it claims from, before an instance of `deployment` starts.
    pub(super) async fn be_admitted(
        &self,
        run: &mut Run,
        deployment: &Deployment,
        failure: impl Fn(EngineError) -> Failure,
    ) -> Result<(), Failure> {
        if !self.reserve_relays(run).await? {
            return Err(failed(OutcomeCode::CapacityExceeded, NO_ADDRESSES, "every address of its range is another instance's"));
        }
        let Err(error) = self.machine.admit_claimants(Some(&self.id)).await else { return Ok(()) };
        // A relay that cannot join it holds back only a version whose claims are of that offering.
        if self.machine.relays().is_some() && self.unadmitted(deployment).await?.is_none() {
            tracing::warn!(environment = self.id, why = error.why(), "it does not reach an offering this version claims nothing of");
            return Ok(());
        }
        Err(failure(error))
    }

    /// The same for one that runs already, whose claims are others now: what it reaches is an instance's to come.
    pub(super) async fn keep_admitted(&self, run: &mut Run, seen: &BTreeMap<String, Seen>) -> Result<(), Stopped> {
        let before = run.relay_slots.clone();
        // Its network is there with them.
        if !seen.is_empty() && !self.reserve_relays(run).await? {
            tracing::warn!(environment = self.id, "no address is left for the relay of an offering it claims from");
        }
        if run.relay_slots != before {
            if let Err(error) = self.machine.admit_claimants(Some(&self.id)).await {
                tracing::warn!(environment = self.id, why = error.why(), "it does not reach what it claims from yet");
            }
        }
        self.release_relays(run).await
    }

    /// Gives up the addresses of relays of what it claims from no more, once they left its network.
    async fn release_relays(&self, run: &mut Run) -> Result<(), Stopped> {
        if run.relay_slots.keys().all(|of| *of == self.id) {
            return Ok(());
        }
        let claimed = self.machine.holdings()?.claimed_by(&self.id);
        let stays = |of: &String| *of == self.id || claimed.contains(of);
        if run.relay_slots.keys().all(stays) {
            return Ok(());
        }
        if let Err(error) = self.machine.admit_claimants(Some(&self.id)).await {
            tracing::warn!(environment = self.id, why = error.why(), "what it claims from no more reaches it still");
            return Ok(());
        }
        run.relay_slots.retain(|of, _| stays(of));
        self.keep(run).await?;
        self.machine.note_relay_slots(&self.id, run);
        Ok(())
    }

    /// Closes what is held of its connections, its claimants' included; the next that comes is held again.
    pub(super) async fn close_held(&self) {
        self.machine.activator.close(&self.id);
        if let Some(relays) = self.machine.relays() {
            if let Err(why) = relays.close(&self.id).await {
                tracing::warn!(environment = self.id, why, "what claimants opened waits for the next start");
            }
        }
    }
}
