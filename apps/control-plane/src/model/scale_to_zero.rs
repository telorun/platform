//! Scale to zero: what a target's agent makes of it, and what an environment serves of it. No Node twin.
//!
//! The deployer's boolean is stored per environment and sent to an agent that lists the feature; the agent's own
//! configuration may require it (`facts.limits.scaleToZero`). What an environment serves is derived here from the
//! stored setting, the target's limit, whether it is suspended and whether its current version is wakeable, so
//! none of those changing leaves a stale copy behind.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use telo_agent_protocol::{is_wakeable, SCALE_TO_ZERO_FEATURE};
use telorun_deploy_protocol::shapes::{EnvironmentScaleStatus, LimitsScaleToZero};
use telorun_deploy_protocol::OutcomeCode;

use super::publication::publish_of;
use super::rows::{EnvironmentRow, TargetRow};
use crate::error::Failure;
use crate::sealing::data_keys::DataKeys;
use crate::store::{placeholders, texts, Tx};
use crate::values;

/// What a target's agent makes of scale to zero, as stored from its last report.
pub fn limit_of(target: &TargetRow) -> LimitsScaleToZero {
    LimitsScaleToZero::from(target.scale_to_zero_limit.as_str())
}

/// `required` where the agent reports the limit, `optional` where it lists the feature without it, `unavailable`
/// where it lists none.
pub fn limit_reported(features: &[String], facts: &Value) -> LimitsScaleToZero {
    if facts["limits"]["scaleToZero"].as_str() == Some("required") {
        LimitsScaleToZero::Required
    } else if lists_feature(features) {
        LimitsScaleToZero::Optional
    } else {
        LimitsScaleToZero::Unavailable
    }
}

pub fn lists_feature(features: &[String]) -> bool {
    features.iter().any(|feature| feature == SCALE_TO_ZERO_FEATURE)
}

/// Whether scale to zero is in force for an environment that asked for `asked` where the limit is `limit`.
pub fn in_force(limit: &LimitsScaleToZero, asked: bool) -> bool {
    match limit {
        LimitsScaleToZero::Required => true,
        LimitsScaleToZero::Optional => asked,
        _ => false,
    }
}

/// Whether a version whose declared `inputs` are stored as `inputs_json` can be started by a connection; one whose
/// declarations cannot be read cannot.
pub fn wakeable(inputs_json: Option<&str>) -> bool {
    let inputs: Option<Map<String, Value>> = inputs_json.and_then(|text| serde_json::from_str(text).ok());
    inputs.is_some_and(|inputs| is_wakeable(&inputs))
}

/// The sentence of a version nothing can start on demand (§8.4).
pub fn not_wakeable_sentence() -> &'static str {
    OutcomeCode::VersionNotWakeable.info().example
}

/// Whether the current version of each environment is wakeable, by the environment's id; none is listed for an
/// environment without one.
pub async fn wakeable_of(
    tx: &Tx<'_>,
    rows: impl IntoIterator<Item = &EnvironmentRow>,
) -> Result<BTreeMap<String, bool>, Failure> {
    let currents: Vec<(&String, &String)> =
        rows.into_iter().filter_map(|row| Some((&row.id, row.current_deployment_id.as_ref()?))).collect();
    let mut found = BTreeMap::new();
    if currents.is_empty() {
        return Ok(found);
    }
    let sql = format!("SELECT id, inputs_json FROM deployments WHERE id IN {}", placeholders(currents.len()));
    for mut row in tx.all(&sql, texts(currents.iter().map(|(_, deployment)| *deployment))).await? {
        let (deployment, inputs): (String, Option<String>) = (row.take("id")?, row.take("inputs_json")?);
        if let Some((environment, _)) = currents.iter().find(|(_, current)| **current == deployment) {
            found.insert((*environment).clone(), wakeable(inputs.as_deref()));
        }
    }
    Ok(found)
}

/// Whether the environment's current version is wakeable; `None` without one.
pub async fn current_wakeable(tx: &Tx<'_>, environment: &EnvironmentRow) -> Result<Option<bool>, Failure> {
    Ok(wakeable_of(tx, [environment]).await?.remove(&environment.id))
}

/// What an environment serves of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Served {
    pub scale_to_zero: bool,
    pub scaled_to_zero: bool,
    pub status: EnvironmentScaleStatus,
    pub code: Option<String>,
    pub message: Option<String>,
    pub detail: Option<String>,
}

/// The setting in force, the state its agent last reported unless that no longer holds, and the status: what its
/// agent said, else `failing` with `version_not_wakeable` where the setting is in force over a version nothing can
/// start.
pub fn served(row: &EnvironmentRow, limit: &LimitsScaleToZero, current_wakeable: Option<bool>) -> Served {
    let force = in_force(limit, row.scale_to_zero);
    let status = EnvironmentScaleStatus::from(row.scale_status.as_str());
    if status == EnvironmentScaleStatus::Failing {
        // A failure stored before its message was kept is told by its code's own sentence.
        let message = row.scale_error_message.clone().or_else(|| {
            let code = row.scale_error_code.as_deref()?.parse::<OutcomeCode>().ok()?;
            Some(code.info().example.to_owned())
        });
        return Served {
            scale_to_zero: force,
            scaled_to_zero: force && !row.suspended && row.scaled_to_zero,
            status,
            code: row.scale_error_code.clone(),
            message,
            detail: row.scale_error_detail.clone(),
        };
    }
    let stuck = force && !row.suspended && current_wakeable == Some(false);
    let (status, code, message) = match stuck {
        true => (
            EnvironmentScaleStatus::Failing,
            Some(OutcomeCode::VersionNotWakeable.as_str().to_owned()),
            Some(not_wakeable_sentence().to_owned()),
        ),
        false => (status, None, None),
    };
    Served {
        scale_to_zero: force,
        scaled_to_zero: force && !row.suspended && row.scaled_to_zero,
        status,
        code,
        message,
        detail: None,
    }
}

/// Turns what an agent's last report says of scale to zero into what is stored of its target: the limit, and
/// where it moved, each environment that sleeps and no longer should is `pending` until its instances are ready;
/// every environment is sent again where the limit or the agent's features changed.
pub async fn take_agent(
    tx: &Tx<'_>,
    keys: &DataKeys,
    target: &TargetRow,
    listed_before: bool,
    features: &[String],
    facts: &Value,
) -> Result<(), Failure> {
    let (before, after) = (limit_of(target), limit_reported(features, facts));
    if before == after && listed_before == lists_feature(features) {
        return Ok(());
    }
    tx.run("UPDATE targets SET scale_to_zero_limit = ? WHERE id = ?", values![after.as_str(), &target.id]).await?;
    let sql = "SELECT id, scale_to_zero FROM environments WHERE target_id = ? AND deleted_at IS NULL AND \
               scaled_to_zero = 1 AND suspended = 0 ORDER BY id";
    for mut row in tx.all(sql, values![&target.id]).await? {
        let (id, asked): (String, bool) = (row.take("id")?, row.take::<i64>("scale_to_zero")? == 1);
        if in_force(&before, asked) && !in_force(&after, asked) {
            pending(tx, &id).await?;
        }
    }
    publish_of(tx, keys, "target_id", &target.id).await
}

/// Starts waiting for instances: what a failed start said is over.
pub async fn pending(tx: &Tx<'_>, environment: &str) -> Result<(), Failure> {
    let sql = "UPDATE environments SET scale_status = ?, scale_error_code = NULL, scale_error_message = NULL, \
               scale_error_detail = NULL WHERE id = ?";
    tx.run(sql, values![EnvironmentScaleStatus::Pending.as_str(), environment]).await?;
    Ok(())
}
