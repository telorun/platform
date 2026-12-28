//! How the claimants of an offering reach its environment on a machine: the port a driver says it by
//! ([`Instances::claimants`](super::instances::Instances::claimants)), and the two ways that need nothing of the
//! driver's own; the third is `claim_relay`. No Node twin.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::rc::Rc;

use telorun_provisioner_protocol::Address;

use super::claim_relay::ClaimRelays;
use super::packet_filter::Filtering;
use super::run::Run;
use super::subnets::Subnet;
use crate::Work;

/// One environment that claims from another here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claimant {
    /// What its instances have their addresses in.
    pub range: Subnet,
    /// The address of the offering's relay in it, once its record reserves one.
    pub relay: Option<Ipv4Addr>,
}

/// Of each environment holding an offering, by its id: its claimants' environments that are here; none where the driver
/// gives no ranges.
pub type Admitted = BTreeMap<String, BTreeMap<String, Claimant>>;

/// Why somebody is not let to an offering, or is still.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotAdmitted {
    pub why: String,
    /// The environments whose networks it is of; everybody's where none is named.
    pub environments: BTreeSet<String>,
}

impl NotAdmitted {
    pub fn of_all(why: impl Into<String>) -> Self {
        Self { why: why.into(), environments: BTreeSet::new() }
    }

    /// Notes one more environment, and why.
    pub fn add(&mut self, environment_id: &str, why: &str) {
        self.environments.insert(environment_id.to_owned());
        let between = if self.why.is_empty() { "" } else { "; " };
        self.why = format!("{}{between}{environment_id}: {why}", self.why);
    }

    pub fn concerns(&self, environment_id: &str) -> bool {
        self.environments.is_empty() || self.environments.contains(environment_id)
    }

    /// What was noted, where anything was.
    pub fn unless_none(self) -> Result<(), Self> {
        if self.environments.is_empty() { Ok(()) } else { Err(self) }
    }
}

pub trait Claimants {
    /// Where claimants reach each port of what serves that they may, by its name; `None` while that is not known.
    fn addresses(&self, environment_id: &str, run: &Run) -> Option<BTreeMap<String, Address>>;

    /// Has exactly these reach each environment at those addresses, and answers once they do: before an instance of
    /// a claimant starts, and before the range of one that goes is let go of. What is in force stays so while the
    /// agent is away, and saying it again cuts no connection.
    fn admit<'a>(&'a self, admitted: Admitted) -> Work<'a, Result<(), NotAdmitted>>;

    /// What leads claimants in the packet filter's place, where that does not lead them.
    fn relays(&self) -> Option<&ClaimRelays> {
        None
    }
}

/// By the environment's service address, translated and admitted by the packet filter.
pub struct ByServiceAddress(pub Rc<Filtering>);

impl Claimants for ByServiceAddress {
    fn addresses(&self, _: &str, run: &Run) -> Option<BTreeMap<String, Address>> {
        run.service_addresses()
    }

    fn admit<'a>(&'a self, admitted: Admitted) -> Work<'a, Result<(), NotAdmitted>> {
        let range = |claimants: BTreeMap<String, Claimant>| claimants.into_values().map(|claimant| claimant.range).collect();
        let ranges = admitted.into_iter().map(|(id, claimants)| (id, range(claimants))).collect();
        Box::pin(async { self.0.admit(ranges).await.map_err(NotAdmitted::of_all) })
    }
}

/// By the machine's own loopback, which every program there reaches: no one is kept from it.
pub struct ByLoopback;

impl Claimants for ByLoopback {
    fn addresses(&self, _: &str, run: &Run) -> Option<BTreeMap<String, Address>> {
        run.loopback_addresses()
    }

    fn admit<'a>(&'a self, _: Admitted) -> Work<'a, Result<(), NotAdmitted>> {
        Box::pin(std::future::ready(Ok(())))
    }
}
