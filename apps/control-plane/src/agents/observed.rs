//! What a target's agent reports, taken in one transaction: a delta of items, each recorded with the report
//! that carried it, and a full pass now and then, which alone proves an item gone. No Node twin.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::Value;
use telo_agent_protocol::bounds::OBSERVED_BYTES;
use telo_agent_protocol::{
    read_observed, settings_schema, DeploymentProgress, EnvironmentState, Facts as AgentFacts, Observed,
    ObservedEnvironment, ObservedForward, ObservedPreparation, ObservedResponse, ObservedVolume, PreparationStatus,
    Relation, VolumeState,
};
use telorun_deploy_protocol::shapes::{
    DeploymentError, DeploymentStatus, EnvironmentHealth, EnvironmentScaleStatus, TargetCheck, TargetCheckStatus,
    TargetStatus,
};
use telorun_deploy_protocol::{OutcomeCode, ProblemCode};

use super::adoption::{self, adopt, adopt_volume, forget_orphan, settled, Carried};
use super::{agent_of, body_of, unread, AgentRow};
use crate::engine::{outcome, preparation};
use crate::error::Failure;
use crate::host::Host;
use crate::identity::caller::system;
use crate::model::addresses::public_listener;
use crate::model::copy_moves;
use crate::model::domains::roll_out_addresses;
use crate::model::sessions::{self, sessions_of_target};
use crate::model::deployments::{self, set_status};
use crate::model::desired_items::{
    counter_of, drop_item, forget_markers, item_of, list_again, revision_of, ItemKind, ItemRow,
};
use crate::model::forwards::{self, Gate};
use crate::model::{need_claims, need_offerings};
use crate::model::placements::{any_target_by_id, Facts};
use crate::model::environments::{environments_where, SUSPENDED_FINISHED};
use crate::model::publication::{is_applied, publish_environment, publish_target, RecordedMount};
use crate::model::rows::{DeploymentRow, EnvironmentRow, TargetRow, VolumeRow};
use crate::model::scale_to_zero;
use crate::model::targets::remove_deleted;
use crate::protocol::dispatch::unauthorized;
use crate::protocol::message::{Incoming, Outgoing};
use crate::protocol::refusal::Refusal;
use crate::store::records::{by_id, select};
use crate::store::Tx;
use crate::{in_write, values};

pub async fn observe(host: &Arc<Host>, incoming: Incoming, agent: AgentRow) -> Result<Outgoing, Failure> {
    let (bytes, _permit) = body_of(host, incoming, OBSERVED_BYTES).await?;
    let observed = read_observed(&without_nul(bytes)?).map_err(unread)?;
    if let Err(error) = settings_schema(&observed.facts) {
        return Err(Refusal::unprocessable(&error.pointer, &error.message).into());
    }
    let answer = in_write!(&host.store, tx => take(&tx, host, &agent, &observed).await)?;
    Outgoing::json(200, &answer)
}

/// A report with no NUL in any text of it, which PostgreSQL stores none of: left in, the whole report would be rolled
/// back, and every one after it that says the same. An offering's answer whose type, version or features hold one is
/// read as none rather than in part.
fn without_nul(body: Bytes) -> Result<Bytes, Failure> {
    // JSON writes a NUL in this one way.
    if !body.windows(6).any(|at| at == b"\\u0000") {
        return Ok(body);
    }
    // One that is no JSON is refused by its reader.
    let Ok(mut report) = serde_json::from_slice::<Value>(&body) else { return Ok(body) };
    for offering in report.get_mut("needOfferings").and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(offering) = offering.as_object_mut() else { continue };
        let answer = ["type", "version", "features"];
        if answer.iter().any(|member| offering.get(*member).is_some_and(holds_nul)) {
            for member in answer.into_iter().chain(["external"]) {
                offering.insert(member.to_owned(), Value::Null);
            }
            let why = "its provisioner's answer holds a NUL character";
            offering.insert("message".to_owned(), Value::from(why));
        }
    }
    strip_nul(&mut report);
    Ok(serde_json::to_vec(&report)?.into())
}

fn holds_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(holds_nul),
        Value::Object(members) => members.iter().any(|(name, of)| name.contains('\0') || holds_nul(of)),
        _ => false,
    }
}

/// Stored JSON as a report that says the same is read, so the two compare.
pub(super) fn without_nul_in(json: &str) -> Result<Value, serde_json::Error> {
    let mut value = serde_json::from_str(json)?;
    strip_nul(&mut value);
    Ok(value)
}

fn strip_nul(value: &mut Value) {
    match value {
        Value::String(text) => text.retain(|character| character != '\0'),
        Value::Array(items) => items.iter_mut().for_each(strip_nul),
        Value::Object(members) => {
            let named = std::mem::take(members).into_iter().map(|(name, mut of)| {
                strip_nul(&mut of);
                (name.replace('\0', ""), of)
            });
            *members = named.collect();
        }
        _ => {}
    }
}

async fn take(tx: &Tx<'_>, host: &Host, agent: &AgentRow, observed: &Observed) -> Result<ObservedResponse, Failure> {
    let agent = agent_of(tx, &agent.id, &agent.secret_hash).await?.ok_or_else(unauthorized)?;
    let sequence = i64::try_from(observed.sequence).unwrap_or(i64::MAX);
    if agent.observed_run.as_ref() == Some(&observed.run)
        && agent.observed_sequence.is_some_and(|seen| seen >= sequence)
    {
        let refusal =
            Refusal::new(ProblemCode::VersionMismatch).detail("A later report of this run was taken already.");
        return Err(refusal.with("currentVersion", agent.observed_sequence).into());
    }
    tx.run(
        "UPDATE agents SET observed_run = ?, observed_sequence = ?, last_seen_at = ?, \
         first_used_at = coalesce(first_used_at, ?), software_version = ?, generation = ?, features_json = ? WHERE id = ?",
        values![
            &observed.run,
            sequence,
            tx.now,
            tx.now,
            &observed.agent.version,
            i64::try_from(observed.agent.generation).unwrap_or(0),
            serde_json::to_string(&observed.agent.features)?,
            &agent.id,
        ],
    )
    .await?;
    let target = any_target_by_id(tx, &agent.target_id).await?.ok_or_else(unauthorized)?;
    if observed.teardown.is_some() && target.teardown_purge.is_some() {
        return torn_down(tx, &target).await;
    }
    take_facts(tx, host, &target, &observed.facts).await?;
    let (features, facts) = (&observed.agent.features, serde_json::to_value(&observed.facts)?);
    let features_before: Vec<String> = serde_json::from_str(&agent.features_json)?;
    let listed_before = scale_to_zero::lists_feature(&features_before);
    scale_to_zero::take_agent(tx, &host.keys, &target, listed_before, features, &facts).await?;
    let (claimed_before, claims) =
        (need_offerings::makes_claims(&features_before), need_offerings::makes_claims(features));
    if claimed_before != claims {
        publish_target(tx, &host.keys, &target.id).await?;
        if claims {
            list_again(tx, &target.id, ItemKind::NeedClaim).await?;
        }
    }
    // Its environments are judged by the limit this report says.
    let target = any_target_by_id(tx, &target.id).await?.ok_or_else(unauthorized)?;
    crate::edge_intermediates::take_request(tx, host, &target, observed).await?;
    let carried = Carried { run: &observed.run, sequence };
    for volume in &observed.volumes {
        take_volume(tx, host, &target, volume, carried).await?;
    }
    // What a relation is judged against: a revision of another epoch was read before the store was restored.
    let read_now = match &observed.revision {
        Some(revision) => counter_of(tx, revision).await?.is_some(),
        None => false,
    };
    // A report that is the first to list claims may hold deployments read before its agent was answered the word,
    // which do not say the values a claim gave: taken, those would be values set by hand. What is held is asked again.
    let mut held_unnamed = false;
    for environment in &observed.environments {
        if claims && !claimed_before && environment.held.is_some() {
            carry(tx, &target, ItemKind::Environment, &environment.environment_id, carried, None).await?;
            held_unnamed = true;
        } else {
            take_environment(tx, host, &target, environment, carried, read_now).await?;
        }
    }
    if held_unnamed {
        let sql = "UPDATE targets SET resend_wanted = 1, resend_run = NULL, resend_sequence = NULL WHERE id = ?";
        tx.run(sql, values![&target.id]).await?;
    }
    for reported in &observed.preparations {
        take_preparation(tx, host, &target, reported, carried).await?;
    }
    take_checks(tx, &target, observed).await?;
    for forward in &observed.forwards {
        take_forward(tx, host, &target, forward, carried).await?;
    }
    if let Some(sessions) = &observed.sessions {
        crate::model::sessions::take_reports(tx, host, &target.id, sessions).await?;
    }
    // After the environments: a claim an adopted one names is its own.
    for offering in observed.need_offerings.iter().flatten() {
        need_offerings::take_report(tx, &target, offering).await?;
    }
    for claim in observed.need_claims.iter().flatten() {
        carry(tx, &target, ItemKind::NeedClaim, &claim.need_claim_id, carried, None).await?;
        need_claims::take_report(tx, host, &target, claim, carried).await?;
    }
    if let Some(shares) = &observed.shares {
        crate::model::shares::take_reports(tx, &target.id, shares).await?;
    }
    forget_acknowledged(tx, &target, observed).await?;
    let target = any_target_by_id(tx, &target.id).await?.ok_or_else(unauthorized)?;
    let resend_all = complete(tx, &target, observed, read_now).await?;
    let now = any_target_by_id(tx, &target.id).await?.ok_or_else(unauthorized)?;
    let revision = revision_of(tx, now.desired_revision).await?;
    Ok(ObservedResponse { revision, features: features_for(observed), resend_all })
}

/// What this control plane reads in a report beyond the generation: `desktopHost`, and `sessions`,
/// `edgeIntermediate`, `publicListener`, `diagnosticLocations`, `scaleToZero` and `needClaims` of an agent that speaks
/// them.
fn features_for(observed: &Observed) -> Vec<String> {
    let spoken = super::desired::Spoken::in_features(&observed.agent.features);
    super::desired::features_answered(spoken).into_iter().map(str::to_owned).collect()
}

/// The teardown its target was asked for is done: a deleted target is gone now, another notes the answer.
async fn torn_down(tx: &Tx<'_>, target: &TargetRow) -> Result<ObservedResponse, Failure> {
    let revision = revision_of(tx, target.desired_revision).await?;
    match target.deleted_at {
        Some(_) => remove_deleted(tx, target, "its machine removed everything").await?,
        None => {
            let sql = "UPDATE targets SET teardown_answered_at = ? WHERE id = ?";
            tx.run(sql, values![tx.now, &target.id]).await?;
        }
    }
    Ok(ObservedResponse { revision, features: Vec::new(), resend_all: false })
}

/// Notes that a report carried an item a target is wanted to hold, and what it said of a preparation.
async fn carry(
    tx: &Tx<'_>,
    target: &TargetRow,
    kind: ItemKind,
    id: &str,
    carried: Carried<'_>,
    status: Option<&str>,
) -> Result<(), Failure> {
    let sql = "UPDATE desired_items SET observed_run = ?, observed_sequence = ?, observed_status = ? \
               WHERE target_id = ? AND kind = ? AND id = ? AND listed = 1";
    tx.run(sql, values![carried.run, carried.sequence, status, &target.id, kind.as_str(), id]).await?;
    Ok(())
}

/// Takes a full pass the report says is done, and answers whether the agent is to make another. A pass asked for
/// is asked, and counted, only from a report judged against the state served now (`read_now`): one made before a
/// restored state was read settles nothing, and what stays the same afterwards is never said again by itself.
async fn complete(tx: &Tx<'_>, target: &TargetRow, observed: &Observed, read_now: bool) -> Result<bool, Failure> {
    let sequence = i64::try_from(observed.sequence).unwrap_or(i64::MAX);
    let since = observed.complete_since.map(|since| i64::try_from(since).unwrap_or(i64::MAX));
    let newer = match (since, &target.complete_run, target.complete_since) {
        (Some(since), Some(run), Some(held)) if *run == observed.run => since > held,
        (since, ..) => since.is_some(),
    };
    if let (true, Some(since)) = (newer, since) {
        sweep(tx, target, &observed.run, since).await?;
        let sql = "UPDATE targets SET complete_run = ?, complete_since = ? WHERE id = ?";
        tx.run(sql, values![&observed.run, since, &target.id]).await?;
    }
    if !target.resend_wanted || !read_now {
        return Ok(false);
    }
    let proves = match (since, &target.resend_run, target.resend_sequence) {
        (Some(since), Some(run), Some(first)) => *run != observed.run || since > first,
        _ => false,
    };
    if proves {
        let sql = "UPDATE targets SET resend_wanted = 0, resend_run = NULL, resend_sequence = NULL WHERE id = ?";
        tx.run(sql, values![&target.id]).await?;
        return Ok(false);
    }
    if target.resend_run.is_none() {
        let sql = "UPDATE targets SET resend_run = ?, resend_sequence = ? WHERE id = ?";
        tx.run(sql, values![&observed.run, sequence, &target.id]).await?;
    }
    Ok(true)
}

/// After a full pass from `since` of `run`: whatever no report of it carried is not on the machine.
async fn sweep(tx: &Tx<'_>, target: &TargetRow, run: &str, since: i64) -> Result<(), Failure> {
    let missed = "(observed_run IS NULL OR observed_run <> ? OR observed_sequence < ?)";
    let sql = format!("DELETE FROM orphans WHERE target_id = ? AND {missed}");
    tx.run(&sql, values![&target.id, run, since]).await?;
    let sql = format!(
        "DELETE FROM environment_observations WHERE environment_id IN (SELECT id FROM environments WHERE target_id = ?) \
         AND {missed}"
    );
    tx.run(&sql, values![&target.id, run, since]).await?;
    let sql = format!(
        "UPDATE volumes SET capacity_mib = NULL, directory = NULL, observed_run = NULL, observed_sequence = NULL, \
         state = CASE WHEN state = 'deleting' OR unheld_at IS NOT NULL THEN state ELSE 'pending' END \
         WHERE target_id = ? AND observed_run IS NOT NULL AND {missed}"
    );
    tx.run(&sql, values![&target.id, run, since]).await?;
    let sql = format!(
        "SELECT kind, id FROM desired_items WHERE target_id = ? AND listed = 1 AND present = 0 \
         AND kind IN ('environment', 'volume', 'preparation') AND {missed}"
    );
    for mut row in tx.all(&sql, values![&target.id, run, since]).await? {
        let (kind, id): (String, String) = (row.take("kind")?, row.take("id")?);
        let kind = ItemKind::from_str(&kind).ok_or_else(|| Failure::internal("a desired item of no kind"))?;
        drop_item(tx, &target.id, kind, &id).await?;
        if kind == ItemKind::Volume {
            adoption::let_go_volume(tx, &target.id, &id).await?;
        }
    }
    Ok(())
}

/// What of an agent's facts decides how its target's environments are routed.
fn routing(facts: &Value) -> [&Value; 3] {
    ["routingAddresses", "certificateHosts", "refusedHosts"].map(|member| &facts[member])
}

async fn take_facts(tx: &Tx<'_>, host: &Host, target: &TargetRow, facts: &AgentFacts) -> Result<(), Failure> {
    let facts = serde_json::to_value(facts)?;
    let before: Value = target.facts_json.as_deref().map(serde_json::from_str).transpose()?.unwrap_or_default();
    if before == facts {
        return Ok(());
    }
    let driver = facts["driver"]["name"].as_str().unwrap_or_default();
    let sql = "UPDATE targets SET facts_json = ?, driver = ? WHERE id = ?";
    tx.run(sql, values![facts.to_string(), driver, &target.id]).await?;
    if routing(&before) != routing(&facts) {
        publish_target(tx, &host.keys, &target.id).await?;
    }
    crate::model::forwards::take_edge(tx, &target.id, &before["edge"], &facts["edge"]).await?;
    // None before the first facts.
    let listener = |facts: Value| {
        let facts: Option<Facts> = (!facts.is_null()).then(|| serde_json::from_value(facts)).transpose()?;
        Ok::<_, Failure>(public_listener(facts.as_ref()))
    };
    if listener(before)? != listener(facts)? {
        readdress(tx, host, &target.id).await?;
    }
    Ok(())
}

/// The target's edge answers the public at another listener: every environment's addresses are rolled out again,
/// and its sessions published with their new origins.
async fn readdress(tx: &Tx<'_>, host: &Host, target: &str) -> Result<(), Failure> {
    let by = serde_json::to_string(&system())?;
    let environments = environments_where(tx, "WHERE target_id = ? AND deleted_at IS NULL ORDER BY id", values![target]).await?;
    for environment in environments {
        let sql = "UPDATE environments SET address_change_by_json = ?, address_error_json = NULL WHERE id = ?";
        tx.run(sql, values![&by, &environment.id]).await?;
        roll_out_addresses(tx, &host.keys, &environment.id).await?;
    }
    for session in sessions_of_target(tx, target).await? {
        sessions::publish(tx, host, &session).await?;
    }
    Ok(())
}

async fn take_environment(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    observed: &ObservedEnvironment,
    carried: Carried<'_>,
    read_now: bool,
) -> Result<(), Failure> {
    let id = &observed.environment_id;
    carry(tx, target, ItemKind::Environment, id, carried, None).await?;
    let held = item_of(tx, &target.id, ItemKind::Environment, id).await?;
    let generation = i64::try_from(observed.generation).unwrap_or(i64::MAX);
    if let Some(held) = held.as_ref().filter(|held| !held.present) {
        if observed.state == EnvironmentState::Absent && generation >= held.generation {
            drop_item(tx, &target.id, ItemKind::Environment, id).await?;
        }
        return Ok(());
    }
    let environment: Option<EnvironmentRow> = by_id(tx, id).await?;
    // Being moved here, it is the source's still: only what becomes of the move is taken.
    if let Some(moving) = environment.as_ref().filter(|environment| environment.target_id != target.id) {
        if observed.relation == Relation::Current && moved_here(tx, moving, &target.id).await? {
            forget_orphan(tx, &target.id, "environment", id).await?;
            return progress(tx, host, target, moving, observed).await;
        }
    }
    // The target an environment's own said it runs on, saying it does not: it is judged as its own's word was.
    let named_here = environment.as_ref().filter(|environment| {
        environment.moved_named_target_id.as_deref() == Some(target.id.as_str())
            && observed.relation != Relation::Current
            && observed.state == EnvironmentState::Absent
    });
    if let Some(environment) = named_here {
        let generation = i64::try_from(observed.generation).unwrap_or(i64::MAX - 1);
        return match observed.moved_to_target_id.as_deref().filter(|named| *named != target.id) {
            Some(named) => adoption::wait_elsewhere(tx, environment, named, generation).await,
            None => {
                let sql = "UPDATE environments SET moved_named_target_id = NULL WHERE id = ?";
                tx.run(sql, values![&environment.id]).await?;
                let mut environment = environment.clone();
                environment.moved_named_target_id = None;
                let gone = adoption::delete_elsewhere(tx, host, &environment, generation).await;
                forget_orphan(tx, &target.id, "environment", id).await?;
                gone
            }
        };
    }
    if observed.relation != Relation::Current {
        // A restore older than a drain: bound to the target it moved from, which no report settled since, it is
        // taken where it runs now.
        let held_elsewhere = environment.as_ref().filter(|environment| {
            environment.target_id != target.id
                && environment.awaiting_adoption
                && observed.held.is_some()
                && observed.state != EnvironmentState::Absent
        });
        if let Some(environment) = held_elsewhere {
            let from = environment.target_id.clone();
            return adopt(tx, host, &target.id, Some(environment.clone()), observed, carried, Some(&from)).await;
        }
        let environment = environment.filter(|environment| environment.target_id == target.id);
        return adopt(tx, host, &target.id, environment, observed, carried, None).await;
    }
    let environment = environment.filter(|environment| environment.target_id == target.id);
    forget_orphan(tx, &target.id, "environment", id).await?;
    let Some(environment) = environment else { return Ok(()) };
    // Current against what was wanted before a restore says nothing of what is wanted now.
    if read_now {
        settled(tx, &environment.id).await?;
        if let Some(serving) = &observed.serving {
            let mounts = by_id::<DeploymentRow>(tx, &serving.deployment_id).await?.map(|row| row.mounts_json);
            if let Some(mounts) = mounts {
                let mounts: Vec<RecordedMount> = deployments::parsed(mounts.as_deref())?.unwrap_or_default();
                let mounted: Vec<String> = mounts.into_iter().map(|mount| mount.volume_id).collect();
                adoption::mounted_no_more(tx, &environment, &target.id, &mounted).await?;
            }
        }
    }
    if environment.deleted_at.is_some() {
        return Ok(());
    }
    note(tx, target, &environment, observed, held.as_ref(), carried).await?;
    close(tx, host, &environment, observed).await?;
    progress(tx, host, target, &environment, observed).await
}

/// Its user closed the app it runs: it ended by itself, and only another deployment starts it again. What is wanted
/// is made to agree with what runs: the environment is suspended as `finished`, and nothing is sent to undo it.
async fn close(
    tx: &Tx<'_>,
    host: &Host,
    environment: &EnvironmentRow,
    observed: &ObservedEnvironment,
) -> Result<(), Failure> {
    let serving = observed.serving.as_ref().map(|serving| serving.deployment_id.as_str());
    if observed.state != EnvironmentState::Finished
        || environment.suspended
        || serving != environment.current_deployment_id.as_deref()
    {
        return Ok(());
    }
    // A deployment on its way opens the app itself.
    let unfinished = "SELECT 1 AS found FROM deployments WHERE environment_id = ? AND finished_at IS NULL";
    if tx.exists(unfinished, values![&environment.id]).await? {
        return Ok(());
    }
    let sql = "UPDATE environments SET suspended = 1, suspended_reason = ?, scaled_to_zero = 0, version = version + 1, \
               updated_at = ? WHERE id = ?";
    tx.run(sql, values![SUSPENDED_FINISHED, tx.now, &environment.id]).await?;
    publish_environment(tx, &host.keys, &environment.id).await
}

/// Whether a deployment moving the environment to `target` is being put in place there.
async fn moved_here(tx: &Tx<'_>, environment: &EnvironmentRow, target: &str) -> Result<bool, Failure> {
    let sql = "SELECT 1 AS found FROM deployments WHERE environment_id = ? AND target_id = ? AND finished_at IS NULL \
               AND status IN ('applying', 'progressing')";
    tx.exists(sql, values![&environment.id, target]).await
}

/// How it runs, for whoever looks at it.
async fn note(
    tx: &Tx<'_>,
    target: &TargetRow,
    environment: &EnvironmentRow,
    observed: &ObservedEnvironment,
    held: Option<&ItemRow>,
    carried: Carried<'_>,
) -> Result<(), Failure> {
    let sql = "INSERT INTO environment_observations (environment_id, generation, observed_json, observed_at, \
               observed_run, observed_sequence) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (environment_id) DO UPDATE SET \
               generation = excluded.generation, observed_json = excluded.observed_json, \
               observed_at = excluded.observed_at, observed_run = excluded.observed_run, \
               observed_sequence = excluded.observed_sequence";
    let generation = i64::try_from(observed.generation).unwrap_or(i64::MAX);
    let json = serde_json::to_string(observed)?;
    let row = values![&environment.id, generation, json, tx.now, carried.run, carried.sequence];
    tx.run(sql, row).await?;
    let follows = held.is_none_or(|held| generation >= held.generation);
    let ready = i64::try_from(observed.replicas.ready).unwrap_or(0);
    let wanted = i64::try_from(observed.replicas.wanted).unwrap_or(0);
    // Asleep is the instances stopped for want of connections, which an agent says while the setting is in force; a
    // report that still says it after the setting went out of force says nothing of what runs now.
    let force = scale_to_zero::in_force(&scale_to_zero::limit_of(target), environment.scale_to_zero);
    let asleep = force && !environment.suspended && observed.scaled_to_zero == Some(true);
    let settled = asleep
        || (wanted == environment.replicas && ready >= wanted)
        || environment.suspended
        || environment.current_deployment_id.is_none();
    let (scale, code, message, detail) = match &observed.scaling {
        Some(outcome) if follows => {
            (EnvironmentScaleStatus::Failing, Some(outcome.code.clone()), Some(outcome.message.clone()), outcome.detail.clone())
        }
        _ if follows && settled => (EnvironmentScaleStatus::Applied, None, None, None),
        // Awake after a sleep, and not every replica ready yet: a start's old failure is over, the wake is not.
        _ if follows && environment.scaled_to_zero && observed.scaled_to_zero == Some(false) => {
            (EnvironmentScaleStatus::Pending, None, None, None)
        }
        _ => (
            EnvironmentScaleStatus::from(environment.scale_status.as_str()),
            environment.scale_error_code.clone(),
            environment.scale_error_message.clone(),
            environment.scale_error_detail.clone(),
        ),
    };
    let health = match observed.health {
        telo_agent_protocol::EnvironmentHealth::Healthy => EnvironmentHealth::Healthy,
        telo_agent_protocol::EnvironmentHealth::Degraded => EnvironmentHealth::Degraded,
        telo_agent_protocol::EnvironmentHealth::Missing => EnvironmentHealth::Missing,
        telo_agent_protocol::EnvironmentHealth::Unknown => EnvironmentHealth::Unknown,
    };
    // What was last seen while it ran stays, with the time it was seen, while it sleeps.
    let (health, checked_at) = match asleep {
        true => (environment.health.clone(), environment.health_checked_at),
        false => (health.as_str().to_owned(), Some(tx.now)),
    };
    tx.run(
        "UPDATE environments SET health = ?, health_checked_at = ?, ready_replicas = ?, scale_status = ?, \
         scale_error_code = ?, scale_error_message = ?, scale_error_detail = ?, scaled_to_zero = ? WHERE id = ?",
        values![
            health,
            checked_at,
            ready,
            scale.as_str(),
            code,
            message,
            detail,
            observed.scaled_to_zero == Some(true),
            &environment.id
        ],
    )
    .await?;
    Ok(())
}

/// What became of the deployment being made to serve.
async fn progress(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    environment: &EnvironmentRow,
    observed: &ObservedEnvironment,
) -> Result<(), Failure> {
    let Some(reported) = &observed.deployment else { return Ok(()) };
    let Some(row) = by_id::<DeploymentRow>(tx, &reported.deployment_id).await? else { return Ok(()) };
    if row.environment_id != environment.id
        || row.target_id != target.id
        || row.finished_at.is_some()
        || !is_applied(&row.status)
    {
        return Ok(());
    }
    host.faults.reached("observed.progress")?;
    match reported.status {
        DeploymentProgress::Applying => Ok(()),
        DeploymentProgress::Progressing => {
            if row.status == DeploymentStatus::Applying.as_str() {
                set_status(tx, &row, DeploymentStatus::Progressing, "Instances are starting.").await?;
            }
            copy_moves::destination_reported(tx, host, &row, observed).await
        }
        DeploymentProgress::Healthy => outcome::healthy(tx, &host.keys, &row).await,
        DeploymentProgress::Failed => {
            let error = match &reported.outcome {
                Some(outcome) => DeploymentError {
                    code: outcome.code.clone(),
                    message: outcome.message.clone(),
                    detail: outcome.detail.clone(),
                    diagnostics: None,
                },
                None => deployments::outcome(OutcomeCode::ApplyFailed, "the agent gave no reason"),
            };
            outcome::fail(tx, &host.keys, &row, &error).await
        }
    }
}

async fn take_volume(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    observed: &ObservedVolume,
    carried: Carried<'_>,
) -> Result<(), Failure> {
    let id = &observed.volume_id;
    carry(tx, target, ItemKind::Volume, id, carried, None).await?;
    let held = item_of(tx, &target.id, ItemKind::Volume, id).await?;
    let generation = i64::try_from(observed.generation).unwrap_or(i64::MAX);
    if let Some(held) = held.filter(|held| !held.present) {
        if observed.state == VolumeState::Absent && generation >= held.generation {
            drop_item(tx, &target.id, ItemKind::Volume, id).await?;
            // A copy's other side let go of its own: the volume is where it is bound.
            adoption::let_go_volume(tx, &target.id, id).await?;
        }
        return Ok(());
    }
    let row: Option<VolumeRow> = by_id(tx, id).await?;
    // A side of a copy says how it stands, wherever the volume is bound.
    let copied = match &row {
        Some(_) => copy_moves::take_report(tx, host, target, observed).await?,
        None => false,
    };
    let ahead = observed.relation != Relation::Current && observed.state != VolumeState::Absent;
    if let (true, true, Some(row)) = (copied, ahead, &row) {
        adoption::copy_side_ahead(tx, row, generation).await?;
    }
    let Some(row) = row.filter(|row| row.target_id == target.id) else {
        if copied {
            return forget_orphan(tx, &target.id, "volume", id).await;
        }
        if observed.state != VolumeState::Absent && !adoption::is_being_destroyed(tx, observed).await? {
            adoption::keep_held_volume(tx, &target.id, observed, carried).await?;
            return adoption::follow_only_copy(tx, &host.keys, id).await;
        }
        return forget_orphan(tx, &target.id, "volume", id).await;
    };
    forget_orphan(tx, &target.id, "volume", id).await?;
    let sql = "UPDATE volumes SET observed_run = ?, observed_sequence = ? WHERE id = ?";
    tx.run(sql, values![carried.run, carried.sequence, id]).await?;
    if observed.relation != Relation::Current {
        if observed.state == VolumeState::Absent {
            return adoption::absent_ahead(tx, &host.keys, &row, generation).await;
        }
        adoption::held_where_bound(tx, &row).await?;
        if copied {
            return Ok(());
        }
        return adopt_volume(tx, &row, generation).await;
    }
    if observed.state != VolumeState::Absent {
        adoption::held_where_bound(tx, &row).await?;
    }
    let state = match observed.state {
        VolumeState::Pending => "pending",
        VolumeState::Ready => "ready",
        VolumeState::Resizing => "resizing",
        VolumeState::Failing => "failing",
        VolumeState::Deleting => "deleting",
        VolumeState::Absent => return Ok(()),
    };
    let capacity = observed.capacity_mib.and_then(|mib| i64::try_from(mib).ok());
    if row.state != state || row.capacity_mib != capacity || row.directory != observed.directory {
        let sql = "UPDATE volumes SET state = ?, capacity_mib = ?, directory = ?, updated_at = ? WHERE id = ?";
        tx.run(sql, values![state, capacity, &observed.directory, tx.now, id]).await?;
    }
    Ok(())
}

async fn take_preparation(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    observed: &ObservedPreparation,
    carried: Carried<'_>,
) -> Result<(), Failure> {
    carry(tx, target, ItemKind::Preparation, &observed.id, carried, Some(observed.status.as_str())).await?;
    let reported = preparation::Reported {
        id: &observed.id,
        target_id: &target.id,
        fencing_token: observed.fencing_token,
        outcome: observed.outcome.as_ref(),
        diagnostics: &observed.diagnostics,
        refusals: &observed.refusals,
    };
    match observed.status {
        // What is stored is told when it is stored, by whoever stored it.
        PreparationStatus::Running | PreparationStatus::Succeeded => Ok(()),
        PreparationStatus::Failed => preparation::failed(tx, &host.keys, &reported).await,
        PreparationStatus::Canceled => preparation::dropped(tx, &reported).await,
    }
}

/// What a target's agent says of a forward: a move waiting for it ends with it.
async fn take_forward(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    observed: &ObservedForward,
    carried: Carried<'_>,
) -> Result<(), Failure> {
    let id = &observed.environment_id;
    carry(tx, target, ItemKind::Forward, id, carried, Some(observed.state.as_str())).await?;
    host.faults.reached("observed.forward")?;
    let Some(deployment) = forwards::take_report(tx, &host.keys, &target.id, observed).await? else { return Ok(()) };
    let Some(forward) = forwards::of_move(tx, &deployment.id).await? else { return Ok(()) };
    match forwards::gate(tx, host, &forward).await? {
        Gate::Ready => outcome::forwarded(tx, host, &deployment).await,
        Gate::Waiting => Ok(()),
        Gate::Failed(why) => outcome::fail(tx, &host.keys, &deployment, &forwards::unavailable(why)).await,
    }
}

async fn take_checks(tx: &Tx<'_>, target: &TargetRow, observed: &Observed) -> Result<(), Failure> {
    for check in &observed.checks {
        let Some(held) = item_of(tx, &target.id, ItemKind::Check, &check.id).await? else { continue };
        if !held.present {
            continue;
        }
        let results: Vec<TargetCheck> = check
            .results
            .iter()
            .map(|result| TargetCheck {
                code: result.code.clone(),
                status: TargetCheckStatus::from(result.status.as_str()),
                message: result.message.clone(),
            })
            .collect();
        let failing = results.iter().any(|result| result.status == TargetCheckStatus::Fail);
        let status = if failing { TargetStatus::Failing } else { TargetStatus::Ready };
        // It passes the moment it was asked for, whatever the machine's clock says.
        let checked_at = tx.now.max(target.test_requested_at.unwrap_or(0) + 1);
        tx.run(
            "UPDATE targets SET checks_json = ?, checked_at = ?, status = ? WHERE id = ?",
            values![serde_json::to_string(&results)?, checked_at, status.as_str(), &target.id],
        )
        .await?;
        drop_item(tx, &target.id, ItemKind::Check, &check.id).await?;
    }
    Ok(())
}

/// Lets go of what an agent says it applied: the markers of removed items up to the revision it read, and the
/// absent preparations and tails it read, unless its last word of a preparation is that it runs.
async fn forget_acknowledged(tx: &Tx<'_>, target: &TargetRow, observed: &Observed) -> Result<(), Failure> {
    let Some(revision) = &observed.revision else { return Ok(()) };
    let Some(read) = counter_of(tx, revision).await? else { return Ok(()) };
    let read = read.min(target.desired_revision);
    forget_markers(tx, &target.id, read).await?;
    let rest = "WHERE target_id = ? AND listed = 1 AND present = 0 AND kind IN ('preparation', 'log_tail', 'forward', 'share') \
                AND changed_at_revision <= ?";
    let read_absent: Vec<ItemRow> = select(tx, rest, values![&target.id, read]).await?;
    for item in read_absent {
        let running = item.observed_status.as_deref() == Some(PreparationStatus::Running.as_str());
        if !running {
            let kind = ItemKind::from_str(&item.kind).ok_or_else(|| Failure::internal("a desired item of no kind"))?;
            drop_item(tx, &target.id, kind, &item.id).await?;
        }
    }
    Ok(())
}
