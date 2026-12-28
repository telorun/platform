//! **Scale to zero**: an environment stopped for want of connections and started by the next one, on whatever
//! runs it. What is decided is here ([`sleep`]), and so is what holds the connections meanwhile
//! ([`activator`]); how connections are led to the activator and how quiet is told is each driver's. Nothing
//! here names an instance's address, a packet filter or a cluster. No Node twin.
//!
//! A driver's step asks [`sleep::Sleep::turn`] what its environment's turn is and makes that true. It leads the
//! environment's connections to the activator before the last instance is told to stop, and keeps [`Asleep`] in
//! the environment's run record: written once the last instance stopped, cleared once one is ready.

pub mod activator;
pub mod callers;
pub mod sleep;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use telo_agent_protocol::{Outcome, PresentEnvironment};
use telorun_deploy_protocol::OutcomeCode;

use crate::bounds::{IDLE_AFTER, IDLE_LOOK};
use crate::config::Config;
use crate::driver::outcome;

/// How long an environment goes without a connection before it is stopped, and between two looks at whether
/// there was one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub idle_after: Duration,
    pub look_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self { idle_after: IDLE_AFTER, look_every: IDLE_LOOK }
    }
}

/// That an environment is asleep, as its run record keeps it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Asleep {
    /// Why its last start failed, kept until one succeeds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<Outcome>,
}

/// That its instances are being started at once, as the setting went out of force at zero and nothing is ready
/// yet, as its run record keeps it: cleared once an instance is healthy, a version is rolled out, or it is
/// suspended or sleeps again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Waking {
    /// When it began, in milliseconds: `startSeconds` count from here.
    pub since: i64,
    /// Why the start does not succeed so far, as an instance that ended early, a refused start or the time
    /// passing say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<Outcome>,
}

/// Whether an environment scales to zero here: the machine's own limit over what is asked of it.
pub fn in_force(config: &Config, environment: &PresentEnvironment) -> bool {
    config.requires_scale_to_zero() || environment.scale_to_zero == Some(true)
}

/// The failure of a start for connections as it is told, which is by one of three codes: whatever else kept the
/// instances from starting is that they could not be started.
pub fn start_failure(failure: Outcome) -> Outcome {
    let told = [OutcomeCode::RolloutFailed, OutcomeCode::RolloutTimeout, OutcomeCode::InstanceStartFailed];
    if told.iter().any(|code| code.as_str() == failure.code) {
        return failure;
    }
    let why = match failure.detail {
        Some(detail) => format!("{} {detail}", failure.message),
        None => failure.message,
    };
    outcome(OutcomeCode::InstanceStartFailed, "An instance of the app could not be started.", Some(why))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_fails_by_one_of_three_codes_and_keeps_what_else_it_was_in_its_detail() {
        let timeout = outcome(OutcomeCode::RolloutTimeout, "Not in time.", None);
        assert_eq!(start_failure(timeout.clone()), timeout);
        let storage = outcome(OutcomeCode::StorageUnavailable, "No storage.", Some("disk full".to_owned()));
        let told = start_failure(storage);
        assert_eq!((told.code.as_str(), told.detail.as_deref()), ("instance_start_failed", Some("No storage. disk full")));
    }
}
