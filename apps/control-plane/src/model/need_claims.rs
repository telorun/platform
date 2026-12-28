//! Need claims: what the offerings' provisioners made for the needs of an environment, which outlives its versions
//! and itself as a volume does. No Node twin.
//!
//! A claim's item goes to the agent of the target running its offering's environment, wherever its claimant runs.
//! Its values are kept sealed under the claimant's own key, both sets; which one a deployment reads is told by where
//! it runs. They are never recorded with a deployment: that names the claim, and the fingerprint of what it was given.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use telo_agent_protocol::{
    AbsentNeedClaim, ClaimedNeed, DesiredNeedClaim, HeldNeedClaim, NeedClaimSealedFor, NeedClaimState,
    ObservedNeedClaim, PresentNeedClaim, Relation, SealedInputs,
};
use telorun_deploy_protocol::shapes::{NeedClaim, NeedClaimState as ShownState, Trigger};
use telorun_deploy_protocol::ProblemCode;

use super::application::{Application, Need};
use super::deployments::{parsed, record_deployment, NewDeployment, ValuesOf, DEPLOYMENTS_TOPIC};
use super::desired_items::{drop_item, item_of, put_item, Item, ItemKind};
use super::need_offerings::{offering_on, offerings_where, NeedOfferingRow, ValueSet};
use super::rows::{DeploymentRow, EnvironmentRow, TargetRow};
use super::values::erased_names;
use crate::agents::adoption::{forget_orphan, keep_held_claim, Carried};
use crate::bounds::RESTORABLE;
use crate::error::Failure;
use crate::host::Host;
use crate::identity::caller::system;
use crate::instants::instant_or_null;
use crate::protocol::refusal::Refusal;
use crate::sealing::data_keys::{DataKey, SealedField};
use crate::sealing::sealing_key::sealing_key_pair;
use crate::store::records::{by_id, insert, select, select_one};
use crate::store::{placeholders, texts, Tx};
use crate::{record, values};

/// The random characters of a claim's id behind `clm_c`.
const ID_RANDOM: usize = 25;

record! {
    pub struct NeedClaimRow of "need_claims" {
        id: String,
        offering_id: String,
        project_id: String,
        app_id: String,
        environment_id: String,
        need: Option<String>,
        asked_json: String,
        fields_json: Option<String>,
        state: String,
        message: Option<String>,
        generation: i64,
        attempt: i64,
        used: bool,
        sealed_internal: Option<Vec<u8>>,
        internal_fingerprint: Option<String>,
        sealed_external: Option<Vec<u8>>,
        external_fingerprint: Option<String>,
        detached_at: Option<i64>,
        detached_from: Option<String>,
        deletes_at: Option<i64>,
        created_at: i64,
    }
}

/// The claim a deployment takes a need's values from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedClaim {
    pub claim_id: String,
    /// Of the set it was given; none until it is applied.
    pub fingerprint: Option<String>,
}

/// By need.
pub type UsedClaims = BTreeMap<String, UsedClaim>;

/// The claims a deployment takes values from, once they were found.
pub fn used_claims(row: &DeploymentRow) -> Result<UsedClaims, Failure> {
    Ok(parsed(row.need_claims_json.as_deref())?.unwrap_or_default())
}

/// Whether each field of a need type is required, by name.
pub type Fields = BTreeMap<String, bool>;

pub fn fields_of(need: &Need) -> Fields {
    need.fields.iter().map(|(name, field)| (name.clone(), field.required)).collect()
}

fn values_field(claim: &str, set: ValueSet) -> SealedField {
    let field = match set {
        ValueSet::Internal => "internal",
        ValueSet::External => "external",
    };
    SealedField { of: "need_claim", id: claim.to_owned(), field }
}

/// What tells the values a claim gives from others, with nothing of them.
pub fn values_fingerprint(key: &DataKey, values: &BTreeMap<String, String>) -> String {
    let mut parts = vec!["need_claim"];
    parts.extend(values.iter().flat_map(|(field, value)| [field.as_str(), value.as_str()]));
    key.fingerprint(&parts)
}

/// Why a value set is not one of the need's: a field is named, never its value.
pub fn misfit(fields: &Fields, values: &BTreeMap<String, String>) -> Option<String> {
    let missing = fields.iter().find(|(name, required)| **required && !values.contains_key(*name));
    if let Some((name, _)) = missing {
        return Some(format!("the provisioner gave no {name}, which the need requires"));
    }
    if let Some(name) = values.keys().find(|name| !fields.contains_key(*name)) {
        return Some(format!("the provisioner gave {name}, which is no field of the need"));
    }
    let (name, _) = values.iter().find(|(_, value)| value.contains('\0'))?;
    Some(format!("the provisioner gave {name} with a NUL, which no environment variable can hold"))
}

impl NeedClaimRow {
    pub fn is(&self, state: ShownState) -> bool {
        self.state == state.as_str()
    }

    pub fn fingerprint(&self, set: ValueSet) -> Option<&String> {
        match set {
            ValueSet::Internal => self.internal_fingerprint.as_ref(),
            ValueSet::External => self.external_fingerprint.as_ref(),
        }
    }

    /// The values of a set, by field; `None` while none are held.
    pub fn values(&self, key: &DataKey, set: ValueSet) -> Result<Option<BTreeMap<String, String>>, Failure> {
        let sealed = match set {
            ValueSet::Internal => &self.sealed_internal,
            ValueSet::External => &self.sealed_external,
        };
        let Some(sealed) = sealed else { return Ok(None) };
        let text = key.unseal(sealed, &values_field(&self.id, set))?;
        Ok(Some(serde_json::from_str(&text)?))
    }

    /// The need it is of, attached or not.
    pub fn of_need(&self) -> Option<&String> {
        self.need.as_ref().or(self.detached_from.as_ref())
    }

    fn present(&self, offering_environment: &str) -> Result<DesiredNeedClaim, Failure> {
        Ok(DesiredNeedClaim::Present(PresentNeedClaim {
            need_claim_id: self.id.clone(),
            generation: 1,
            attempt: u64::try_from(self.attempt).unwrap_or(0),
            offering_environment_id: offering_environment.to_owned(),
            claimant_environment_id: self.environment_id.clone(),
            need: serde_json::from_str(&self.asked_json)?,
        }))
    }
}

/// The claims of an environment that are not being deleted, the last detached first.
pub async fn claims_of(tx: &Tx<'_>, environment: &str) -> Result<Vec<NeedClaimRow>, Failure> {
    let rest = "WHERE environment_id = ? AND state <> 'deleting' ORDER BY coalesce(detached_at, 0) DESC, id";
    select(tx, rest, values![environment]).await
}

pub fn new_claim_id() -> Result<String, Failure> {
    Ok(format!("clm_c{}", super::slugs::random_label(ID_RANDOM)?))
}

/// A claim of an environment, asked for and not made yet; attached to the need it is of, or detached from it as the
/// one that replaces another is.
pub struct NewClaim<'a> {
    pub id: String,
    pub offering: &'a str,
    pub asked: &'a ClaimedNeed,
    pub fields: Option<&'a Fields>,
    pub attached: bool,
    /// The generation its agent holds, for one taken back.
    pub generation: i64,
    pub used: bool,
}

pub async fn insert_claim(
    tx: &Tx<'_>,
    environment: &EnvironmentRow,
    claim: NewClaim<'_>,
) -> Result<NeedClaimRow, Failure> {
    let need = claim.asked.path.clone();
    let detached = !claim.attached;
    let row = NeedClaimRow {
        id: claim.id,
        offering_id: claim.offering.to_owned(),
        project_id: environment.project_id.clone(),
        app_id: environment.app_id.clone(),
        environment_id: environment.id.clone(),
        asked_json: serde_json::to_string(claim.asked)?,
        fields_json: claim.fields.map(serde_json::to_string).transpose()?,
        state: ShownState::Pending.as_str().to_owned(),
        message: None,
        generation: claim.generation,
        attempt: 0,
        used: claim.used,
        sealed_internal: None,
        internal_fingerprint: None,
        sealed_external: None,
        external_fingerprint: None,
        detached_at: detached.then_some(tx.now),
        detached_from: detached.then(|| need.clone()),
        deletes_at: detached.then_some(tx.now + RESTORABLE),
        need: claim.attached.then_some(need),
        created_at: tx.now,
    };
    insert(tx, &row, "").await?;
    Ok(row)
}

/// Where a claim is made: the environment of its offering, and the target that runs it.
async fn made_at(tx: &Tx<'_>, offering: &str) -> Result<(String, String), Failure> {
    let sql = "SELECT e.id AS id, e.target_id AS target_id FROM need_offerings o JOIN environments e \
               ON e.id = o.environment_id WHERE o.id = ?";
    let row = tx.get(sql, values![offering]).await?;
    let mut row = row.ok_or_else(|| Failure::internal("a claim's offering is not there"))?;
    Ok((row.take("id")?, row.take("target_id")?))
}

/// Sends a claim as it is wanted now to the target that makes it, and to no other: with its request, or absent while
/// it is being deleted.
pub async fn publish_claim(tx: &Tx<'_>, row: &NeedClaimRow) -> Result<(), Failure> {
    let (environment, target) = made_at(tx, &row.offering_id).await?;
    let present = !row.is(ShownState::Deleting);
    let content = match present {
        true => row.present(&environment)?,
        false => DesiredNeedClaim::Absent(AbsentNeedClaim {
            need_claim_id: row.id.clone(),
            generation: 1,
            offering_environment_id: environment,
        }),
    };
    let item = Item { target: &target, kind: ItemKind::NeedClaim, id: &row.id };
    let generation = put_item(tx, &item, present, &content, row.generation).await?;
    tx.run("UPDATE need_claims SET generation = ? WHERE id = ?", values![generation, &row.id]).await?;
    drop_items(tx, &row.id, Some(&target)).await
}

/// Lets go of a claim's item on every target but `kept`: whoever does not run its offering has nothing to do for it.
async fn drop_items(tx: &Tx<'_>, claim: &str, kept: Option<&str>) -> Result<(), Failure> {
    let sql = "SELECT target_id FROM desired_items WHERE kind = 'need_claim' AND id = ? AND listed = 1 \
               ORDER BY target_id";
    for mut held in tx.all(sql, values![claim]).await? {
        let target: String = held.take("target_id")?;
        if kept != Some(target.as_str()) {
            drop_item(tx, &target, ItemKind::NeedClaim, claim).await?;
        }
    }
    Ok(())
}

/// Sends the claims of the offering on an environment to the target that runs it now.
pub async fn follow_offering(tx: &Tx<'_>, environment: &str) -> Result<(), Failure> {
    let Some(offering) = offering_on(tx, environment).await? else { return Ok(()) };
    for claim in select::<NeedClaimRow>(tx, "WHERE offering_id = ? ORDER BY id", values![&offering.id]).await? {
        publish_claim(tx, &claim).await?;
    }
    Ok(())
}

/// Asks for a claim again, with `asked` and the fields it is held to: at once, whatever its provisioner said last.
pub async fn ask_again(
    tx: &Tx<'_>,
    row: &NeedClaimRow,
    asked: &ClaimedNeed,
    fields: &Fields,
) -> Result<(), Failure> {
    let asked_json = serde_json::to_string(asked)?;
    // Another request is a call by itself; the same one is only at another attempt.
    let attempt = row.attempt + i64::from(asked_json == row.asked_json);
    let next = NeedClaimRow {
        asked_json,
        fields_json: Some(serde_json::to_string(fields)?),
        attempt,
        state: ShownState::Pending.as_str().to_owned(),
        message: None,
        ..row.clone()
    };
    tx.run(
        "UPDATE need_claims SET asked_json = ?, fields_json = ?, attempt = ?, state = ?, message = NULL WHERE id = ?",
        values![&next.asked_json, &next.fields_json, next.attempt, &next.state, &next.id],
    )
    .await?;
    publish_claim(tx, &next).await
}

pub async fn attach(tx: &Tx<'_>, claim: &str, need: &str) -> Result<(), Failure> {
    let sql = "UPDATE need_claims SET need = ?, detached_at = NULL, detached_from = NULL, deletes_at = NULL \
               WHERE id = ?";
    tx.run(sql, values![need, claim]).await?;
    Ok(())
}

/// Keeps a claim for 30 days more, for its need alone.
pub async fn detach(tx: &Tx<'_>, row: &NeedClaimRow) -> Result<(), Failure> {
    let sql = "UPDATE need_claims SET need = NULL, detached_at = ?, detached_from = ?, deletes_at = ? WHERE id = ?";
    tx.run(sql, values![tx.now, row.of_need(), tx.now + RESTORABLE, &row.id]).await?;
    Ok(())
}

/// Once a version serves: the claims it takes values from are its environment's needs', and every other attached one
/// is detached, unless its values are recorded ones, which detach nothing. Values that changed since it was given
/// them have it deployed again.
pub async fn settle_claims(tx: &Tx<'_>, environment: &EnvironmentRow, row: &DeploymentRow) -> Result<(), Failure> {
    let used = used_claims(row)?;
    let claims = claims_of(tx, &environment.id).await?;
    let uses = |claim: &NeedClaimRow| used.values().any(|one| one.claim_id == claim.id);
    for claim in claims.iter().filter(|claim| claim.need.is_some() && !uses(claim)) {
        let replaced = claim.need.as_ref().is_some_and(|need| used.contains_key(need));
        if !row.values_recorded || replaced {
            detach(tx, claim).await?;
        }
    }
    for (need, one) in used.iter().filter(|(_, one)| claims.iter().any(|claim| claim.id == one.claim_id)) {
        attach(tx, &one.claim_id, need).await?;
        tx.run("UPDATE need_claims SET used = 1 WHERE id = ?", values![&one.claim_id]).await?;
    }
    if !changed_values(tx, environment, row).await?.is_empty() {
        tx.run("UPDATE environments SET claims_changed = 1 WHERE id = ?", values![&environment.id]).await?;
        tx.wake(DEPLOYMENTS_TOPIC);
    }
    Ok(())
}

/// Detaches every claim of an environment that is deleted.
pub async fn detach_all(tx: &Tx<'_>, environment: &str) -> Result<(), Failure> {
    for claim in claims_of(tx, environment).await?.iter().filter(|claim| claim.need.is_some()) {
        detach(tx, claim).await?;
    }
    Ok(())
}

/// Attaches again what the deletion of an environment at `deleted_at` detached.
pub async fn attach_restored(tx: &Tx<'_>, environment: &str, deleted_at: i64) -> Result<(), Failure> {
    let claims = claims_of(tx, environment).await?;
    let mut attached: Vec<&String> = claims.iter().filter_map(|claim| claim.need.as_ref()).collect();
    // One a deployment used before one that only waited to replace it.
    let mut detached: Vec<&NeedClaimRow> = claims.iter().filter(|claim| claim.detached_at == Some(deleted_at)).collect();
    detached.sort_by_key(|claim| !claim.used);
    for claim in detached {
        let Some(need) = claim.detached_from.as_ref().filter(|need| !attached.contains(need)) else { continue };
        attach(tx, &claim.id, need).await?;
        attached.push(need);
    }
    Ok(())
}

/// Has a claim deleted with what it holds, its values forgotten at once: by its provisioner, or here where its
/// offering's target has no agent to ask it.
pub async fn delete_claim(tx: &Tx<'_>, row: &NeedClaimRow) -> Result<(), Failure> {
    let (_, target) = made_at(tx, &row.offering_id).await?;
    if !tx.exists("SELECT 1 AS found FROM agents WHERE target_id = ?", values![&target]).await? {
        return let_go(tx, &row.id).await;
    }
    let deleting = NeedClaimRow { state: ShownState::Deleting.as_str().to_owned(), ..row.clone() };
    tx.run(
        "UPDATE need_claims SET state = 'deleting', message = NULL, need = NULL, detached_from = ?, \
         detached_at = coalesce(detached_at, ?), deletes_at = ?, sealed_internal = NULL, internal_fingerprint = NULL, \
         sealed_external = NULL, external_fingerprint = NULL WHERE id = ?",
        values![row.of_need(), tx.now, tx.now, &row.id],
    )
    .await?;
    publish_claim(tx, &deleting).await
}

/// Forgets a claim that is gone.
async fn let_go(tx: &Tx<'_>, claim: &str) -> Result<(), Failure> {
    drop_items(tx, claim, None).await?;
    tx.run("DELETE FROM need_claims WHERE id = ?", values![claim]).await?;
    Ok(())
}

/// Every claim of an environment that is destroyed is deleted.
pub async fn delete_all(tx: &Tx<'_>, environment: &str) -> Result<(), Failure> {
    for claim in claims_of(tx, environment).await? {
        delete_claim(tx, &claim).await?;
    }
    Ok(())
}

/// The agent of a target is gone: what waited for it to be deleted there is gone with nobody to ask.
pub async fn agent_gone(tx: &Tx<'_>, target: &str) -> Result<(), Failure> {
    let rest = "WHERE state = 'deleting' AND offering_id IN (SELECT o.id FROM need_offerings o JOIN environments e \
                ON e.id = o.environment_id WHERE e.target_id = ?) ORDER BY id";
    for claim in select::<NeedClaimRow>(tx, rest, values![target]).await? {
        let_go(tx, &claim.id).await?;
    }
    Ok(())
}

/// An offering whose environment is destroyed goes with it, and with the claims it held: what they named was there.
pub async fn remove_offering(tx: &Tx<'_>, environment: &str) -> Result<(), Failure> {
    let Some(offering) = offering_on(tx, environment).await? else { return Ok(()) };
    for claim in select::<NeedClaimRow>(tx, "WHERE offering_id = ? ORDER BY id", values![&offering.id]).await? {
        let_go(tx, &claim.id).await?;
    }
    tx.run("DELETE FROM need_offerings WHERE id = ?", values![&offering.id]).await?;
    Ok(())
}

/// The need a deployment on its way takes a claim's values for; `None` where none does.
pub async fn wanted_by_deployment(tx: &Tx<'_>, claim: &NeedClaimRow) -> Result<Option<String>, Failure> {
    let rest = "WHERE environment_id = ? AND finished_at IS NULL AND need_claims_json IS NOT NULL";
    for row in select::<DeploymentRow>(tx, rest, values![&claim.environment_id]).await? {
        if let Some((need, _)) = used_claims(&row)?.into_iter().find(|(_, used)| used.claim_id == claim.id) {
            return Ok(Some(need));
        }
    }
    Ok(None)
}

/// Of an environment `e` on its target `t`: its machine has yet to say what it runs since the store was restored. Once
/// a report judged against the restored state settled the environment (`awaiting_adoption`), it has said. Until then it
/// is waited for while the pass asked of its target is not done, while it named another target or holds what could not
/// be taken, and while its target has an item of the environment: something on its way, or held with inputs that do not
/// open, is in no report and no orphan.
macro_rules! machine_unheard {
    () => {
        "e.awaiting_adoption = 1 AND (t.resend_wanted = 1 OR e.moved_named_target_id IS NOT NULL \
         OR EXISTS (SELECT 1 FROM orphans o WHERE o.kind = 'environment' AND o.id = e.id) \
         OR EXISTS (SELECT 1 FROM desired_items i WHERE i.target_id = e.target_id AND i.kind = 'environment' \
         AND i.id = e.id AND i.listed = 1))"
    };
}

/// Whether an environment's machine has yet to say what it runs, so that a claim detached here may be in use there.
pub async fn awaits_machine(tx: &Tx<'_>, environment: &str) -> Result<bool, Failure> {
    let sql = concat!(
        "SELECT 1 AS found FROM environments e JOIN targets t ON t.id = e.target_id WHERE e.id = ? AND ",
        machine_unheard!()
    );
    tx.exists(sql, values![environment]).await
}

/// The environments that time alone must not destroy, their machine having yet to say what it runs: those that hold
/// claims of their own, those whose offering holds claims the machine told of, and, until the machine told all it
/// holds, those that ran a provisioner's port, on which others may hold claims this store never knew. Binds
/// [`PROVISIONER_PROTOCOL`].
pub const CLAIMS_AWAITED: &str = concat!(
    "SELECT e.id FROM environments e JOIN targets t ON t.id = e.target_id WHERE ",
    machine_unheard!(),
    " AND (EXISTS (SELECT 1 FROM need_claims c WHERE c.environment_id = e.id AND c.state <> 'deleting') \
     OR EXISTS (SELECT 1 FROM orphans h WHERE h.kind = 'need_claim' \
     AND h.held_json LIKE '%\"offeringEnvironmentId\":\"' || e.id || '\"%') \
     OR (t.resend_wanted = 1 AND EXISTS (SELECT 1 FROM deployments d WHERE d.environment_id = e.id \
     AND d.inputs_json LIKE '%' || ? || '%')))"
);

/// Deletes the detached claims nothing took back in time.
pub async fn delete_due(tx: &Tx<'_>) -> Result<(), Failure> {
    let due = "WHERE deletes_at <= ? AND need IS NULL AND state <> 'deleting' ORDER BY id";
    for claim in select::<NeedClaimRow>(tx, due, values![tx.now]).await? {
        if !awaits_machine(tx, &claim.environment_id).await? && wanted_by_deployment(tx, &claim).await?.is_none() {
            delete_claim(tx, &claim).await?;
        }
    }
    Ok(())
}

/// The set of a claim's values an environment on `target` reads.
async fn set_on(tx: &Tx<'_>, claim: &NeedClaimRow, target: &str) -> Result<ValueSet, Failure> {
    let (_, made) = made_at(tx, &claim.offering_id).await?;
    Ok(if made == target { ValueSet::Internal } else { ValueSet::External })
}

/// The values a deployment on `target` takes from claims, by need: those held now of each claim it uses.
pub async fn values_for(
    tx: &Tx<'_>,
    key: &DataKey,
    row: &DeploymentRow,
    target: &str,
) -> Result<BTreeMap<String, BTreeMap<String, String>>, Failure> {
    let mut found = BTreeMap::new();
    for (need, used) in used_claims(row)? {
        let Some(claim) = by_id::<NeedClaimRow>(tx, &used.claim_id).await? else { continue };
        if let Some(values) = claim.values(key, set_on(tx, &claim, target).await?)? {
            found.insert(need, values);
        }
    }
    Ok(found)
}

/// The needs of a deployment whose claim gives other values now than it was given.
async fn changed_values(
    tx: &Tx<'_>,
    environment: &EnvironmentRow,
    row: &DeploymentRow,
) -> Result<Vec<String>, Failure> {
    let mut changed = Vec::new();
    for (need, used) in used_claims(row)? {
        let Some(claim) = by_id::<NeedClaimRow>(tx, &used.claim_id).await? else { continue };
        let now = claim.fingerprint(set_on(tx, &claim, &environment.target_id).await?);
        if now.is_some_and(|now| used.fingerprint.as_ref() != Some(now)) {
            changed.push(need);
        }
    }
    Ok(changed)
}

/// Notes what an environment that runs nothing where it is bound now is given there: its instances start with it.
pub async fn given_where_bound(tx: &Tx<'_>, environment: &EnvironmentRow) -> Result<(), Failure> {
    let Some(current) = &environment.current_deployment_id else { return Ok(()) };
    let Some(row) = by_id::<DeploymentRow>(tx, current).await? else { return Ok(()) };
    let mut used = used_claims(&row)?;
    for one in used.values_mut() {
        let Some(claim) = by_id::<NeedClaimRow>(tx, &one.claim_id).await? else { continue };
        let set = set_on(tx, &claim, &environment.target_id).await?;
        one.fingerprint = claim.fingerprint(set).cloned().or_else(|| one.fingerprint.clone());
    }
    let sql = "UPDATE deployments SET need_claims_json = ? WHERE id = ? AND need_claims_json IS NOT NULL";
    tx.run(sql, values![serde_json::to_string(&used)?, current]).await?;
    Ok(())
}

/// Deploys an environment's current version again where its claims give other values than it was given, unless
/// another deployment is on its way or it is suspended: then once that is over.
pub async fn roll_out_claims(tx: &Tx<'_>, host: &Host, id: &str) -> Result<(), Failure> {
    let Some(environment) = by_id::<EnvironmentRow>(tx, id).await? else { return Ok(()) };
    let unfinished = "SELECT 1 AS found FROM deployments WHERE environment_id = ? AND finished_at IS NULL";
    // Awaiting its adoption after a restore, what it runs may be newer than what is known here.
    let waits = environment.suspended || environment.awaiting_adoption;
    if !environment.claims_changed || waits || tx.exists(unfinished, values![id]).await? {
        return Ok(());
    }
    tx.run("UPDATE environments SET claims_changed = 0 WHERE id = ?", values![id]).await?;
    let Some(current) = &environment.current_deployment_id else { return Ok(()) };
    let Some(current) = by_id::<DeploymentRow>(tx, current).await? else { return Ok(()) };
    let needs = changed_values(tx, &environment, &current).await?;
    if needs.is_empty() {
        return Ok(());
    }
    let erased = erased_names(tx, &current.id).await?;
    if !erased.is_empty() {
        let (needs, erased) = (needs.join(", "), erased.join(", "));
        tracing::warn!(
            environment = environment.id,
            needs,
            erased,
            "the values of its claims changed, and it is not deployed again: recorded values were erased. Redeploy it"
        );
        return Ok(());
    }
    if super::volumes::unheld_refusal(tx, &environment).await?.is_some() {
        tracing::warn!(environment = environment.id, "the values of its claims changed, and a volume of it is not held");
        return Ok(());
    }
    let by = system();
    let deployment = NewDeployment::repeating(&current, Trigger::Claims, ValuesOf::Deployment(&current), &by)?;
    record_deployment(tx, &host.keys, &environment, deployment).await?;
    host.faults.reached("claims.rolled_out")
}

/// The claims, as they are shown.
pub async fn claim_views(tx: &Tx<'_>, rows: &[NeedClaimRow]) -> Result<Vec<NeedClaim>, Failure> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!("SELECT id, name FROM need_offerings WHERE id IN {}", placeholders(rows.len()));
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for mut row in tx.all(&sql, texts(rows.iter().map(|row| &row.offering_id))).await? {
        names.insert(row.take("id")?, row.take("name")?);
    }
    rows.iter()
        .map(|row| {
            let name = names.get(&row.offering_id);
            Ok(NeedClaim {
                id: row.id.clone(),
                environment_id: row.environment_id.clone(),
                app_id: row.app_id.clone(),
                need: row.need.clone(),
                detached_at: instant_or_null(row.detached_at),
                detached_from: row.detached_from.clone(),
                offering: name.cloned().ok_or_else(|| Failure::internal("a claim's offering is not there"))?,
                state: ShownState::from(row.state.as_str()),
                message: row.message.clone(),
                deletes_at: instant_or_null(row.deletes_at),
            })
        })
        .collect()
}

/// Refuses to delete an offering that holds claims, naming each, and of one being deleted why it still is.
pub async fn refuse_holding(tx: &Tx<'_>, offering: &NeedOfferingRow) -> Result<(), Failure> {
    let held: Vec<NeedClaimRow> = select(tx, "WHERE offering_id = ? ORDER BY id", values![&offering.id]).await?;
    if held.is_empty() {
        return Ok(());
    }
    let mut ids: Vec<String> = Vec::new();
    let mut deleting: Vec<String> = Vec::new();
    for claim in &held {
        match (claim.is(ShownState::Deleting), &claim.message) {
            (true, Some(message)) => deleting.push(format!("{} is being deleted: {message}", claim.id)),
            (true, None) => deleting.push(format!("{} is being deleted", claim.id)),
            (false, _) => ids.push(claim.id.clone()),
        }
    }
    let named: Vec<String> = ids.into_iter().chain(deleting).collect();
    let detail = format!("The offering holds need claims. {}", named.join(", "));
    let refusal = Refusal::new(ProblemCode::NeedClaimExists).detail(detail);
    Err(refusal.with("needClaimIds", held.into_iter().map(|claim| claim.id).collect::<Vec<_>>()).into())
}

/// Takes what a target's agent says of a claim.
pub async fn take_report(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    observed: &ObservedNeedClaim,
    carried: Carried<'_>,
) -> Result<(), Failure> {
    let id = &observed.need_claim_id;
    let generation = i64::try_from(observed.generation).unwrap_or(i64::MAX - 1);
    let item = item_of(tx, &target.id, ItemKind::NeedClaim, id).await?;
    let row: Option<NeedClaimRow> = by_id(tx, id).await?;
    let gone = matches!(observed.state, NeedClaimState::Deleting | NeedClaimState::Absent);
    let ahead = observed.relation != Relation::Current;
    let Some(row) = row else {
        return match (&observed.held, ahead) {
            (Some(held), true) => take_back(tx, host, target, observed, held, generation, carried).await,
            // Whatever is left of it is going, or gone.
            _ => forget_orphan(tx, &target.id, "need_claim", id).await,
        };
    };
    forget_orphan(tx, &target.id, "need_claim", id).await?;
    if made_at(tx, &row.offering_id).await?.1 != target.id {
        return Ok(());
    }
    let wanted = item.as_ref().map_or(row.generation, |item| item.generation);
    if row.is(ShownState::Deleting) {
        if !gone && ahead && generation >= wanted {
            // Its agent holds it above what it was told to delete.
            return publish_claim(tx, &NeedClaimRow { generation, ..row }).await;
        }
        if generation < wanted {
            return Ok(());
        }
        return match observed.state {
            NeedClaimState::Absent => {
                let_go(tx, id).await?;
                host.faults.reached("claims.deleted")
            }
            _ => tell(tx, &row, ShownState::Deleting, observed.message.as_deref()).await,
        };
    }
    if gone && ahead {
        // Deleted after the backup this store was restored from: it is never sent present again under its id.
        if observed.state == NeedClaimState::Absent {
            tracing::info!(claim = id, "a need claim was deleted after the backup the store was restored from");
            return let_go(tx, id).await;
        }
        delete_claim(tx, &NeedClaimRow { generation: row.generation.max(generation), ..row.clone() }).await?;
        return tell(tx, &row, ShownState::Deleting, observed.message.as_deref()).await;
    }
    // Of an earlier request: what it is asked now is answered later.
    if gone || generation < wanted {
        return Ok(());
    }
    let row = match observed.held.as_ref().filter(|_| ahead) {
        Some(held) => taken_ahead(tx, row, held, generation).await?,
        None => row,
    };
    take_state(tx, host, target, &row, observed).await
}

/// A claim its agent holds as it was asked for after the backup: it is asked for as that again, above what is held.
async fn taken_ahead(
    tx: &Tx<'_>,
    row: NeedClaimRow,
    held: &HeldNeedClaim,
    generation: i64,
) -> Result<NeedClaimRow, Failure> {
    let next = NeedClaimRow { asked_json: serde_json::to_string(&held.need)?, generation, ..row };
    tx.run("UPDATE need_claims SET asked_json = ? WHERE id = ?", values![&next.asked_json, &next.id]).await?;
    publish_claim(tx, &next).await?;
    by_id(tx, &next.id).await?.ok_or_else(|| Failure::internal("a claim is gone while it is taken"))
}

/// Notes the state of a claim, and wakes whoever waits for it.
async fn tell(tx: &Tx<'_>, row: &NeedClaimRow, state: ShownState, message: Option<&str>) -> Result<(), Failure> {
    let sql = "UPDATE need_claims SET state = ?, message = ? WHERE id = ?";
    tx.run(sql, values![state.as_str(), message, &row.id]).await?;
    tx.wake(DEPLOYMENTS_TOPIC);
    Ok(())
}

/// Takes the state of a claim wanted present, with its values where they are sent.
async fn take_state(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    row: &NeedClaimRow,
    observed: &ObservedNeedClaim,
) -> Result<(), Failure> {
    let message = observed.message.as_deref();
    match (&observed.state, &observed.internal) {
        (NeedClaimState::Pending, _) => tell(tx, row, ShownState::Pending, message).await,
        (NeedClaimState::Failing, _) => tell(tx, row, ShownState::Failing, message).await,
        (NeedClaimState::Ready, Some(internal)) => {
            take_values(tx, host, target, row, internal, observed.external.as_ref()).await
        }
        // The values answered last did not fit the need: they stand no better now.
        (NeedClaimState::Ready, None) if row.is(ShownState::Failing) => Ok(()),
        (NeedClaimState::Ready, None) if row.sealed_internal.is_some() => tell(tx, row, ShownState::Ready, None).await,
        // Its values were answered to a store that lost them. A pass asked for brings every one back by itself.
        (NeedClaimState::Ready, None) => {
            tell(tx, row, ShownState::Pending, None).await?;
            if target.resend_wanted {
                return Ok(());
            }
            tx.run("UPDATE need_claims SET attempt = attempt + 1 WHERE id = ?", values![&row.id]).await?;
            publish_claim(tx, &NeedClaimRow { attempt: row.attempt + 1, ..row.clone() }).await?;
            host.faults.reached("claims.asked_again")
        }
        (NeedClaimState::Deleting | NeedClaimState::Absent, _) => Ok(()),
    }
}

/// Opens the sets of a claim's values, holds them to its need's fields, and seals them again as its environment's own.
async fn take_values(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    row: &NeedClaimRow,
    internal: &SealedInputs,
    external: Option<&SealedInputs>,
) -> Result<(), Failure> {
    let pair = sealing_key_pair(tx, &host.keys).await?;
    let open = |sealed_for: NeedClaimSealedFor<'_>, sealed: &SealedInputs| {
        let opened = pair.open_need_claim_values(&sealed_for, sealed).ok()?;
        let values = opened.values.into_iter().map(|(field, input)| (field, (*input.value).to_owned()));
        Some(values.collect::<BTreeMap<String, String>>())
    };
    let opened = open(NeedClaimSealedFor::internal(&target.id, &row.id), internal);
    let opened_external = external.map(|sealed| open(NeedClaimSealedFor::external(&target.id, &row.id), sealed));
    let (Some(internal), None | Some(Some(_))) = (opened, &opened_external) else {
        let why = "its values do not open with the control plane's key";
        return tell(tx, row, ShownState::Failing, Some(why)).await;
    };
    let external = opened_external.flatten();
    let fields: Option<Fields> = parsed(row.fields_json.as_deref())?;
    let why = fields.and_then(|fields| {
        misfit(&fields, &internal).or_else(|| external.as_ref().and_then(|external| misfit(&fields, external)))
    });
    if let Some(why) = why {
        return tell(tx, row, ShownState::Failing, Some(&why)).await;
    }
    let environment: Option<EnvironmentRow> = by_id(tx, &row.environment_id).await?;
    let environment = environment.ok_or_else(|| Failure::internal("a present claim's environment is gone"))?;
    let key = host.keys.open(tx, &environment.data_key_id).await?;
    let sealed = |set: ValueSet, values: &BTreeMap<String, String>| {
        Ok::<_, Failure>((
            key.seal(&serde_json::to_string(values)?, &values_field(&row.id, set))?,
            values_fingerprint(&key, values),
        ))
    };
    let (sealed_internal, internal_fingerprint) = sealed(ValueSet::Internal, &internal)?;
    let external = external.map(|values| sealed(ValueSet::External, &values)).transpose()?;
    let (sealed_external, external_fingerprint) = external.unzip();
    let same = row.internal_fingerprint.as_ref() == Some(&internal_fingerprint)
        && row.external_fingerprint == external_fingerprint;
    if !same {
        tx.run(
            "UPDATE need_claims SET sealed_internal = ?, internal_fingerprint = ?, sealed_external = ?, \
             external_fingerprint = ? WHERE id = ?",
            values![sealed_internal, internal_fingerprint, sealed_external, external_fingerprint, &row.id],
        )
        .await?;
        // Whether what it runs was given others is told when it is rolled out.
        let sql = "UPDATE environments SET claims_changed = 1 WHERE id = ? AND current_deployment_id IS NOT NULL \
                   AND deleted_at IS NULL";
        tx.run(sql, values![&row.environment_id]).await?;
    }
    host.faults.reached("claims.values")?;
    tell(tx, row, ShownState::Ready, None).await
}

/// A claim nothing here knows, which its agent holds: taken back under its own id where its offering and its claimant
/// are known, else a check of the target.
async fn take_back(
    tx: &Tx<'_>,
    host: &Host,
    target: &TargetRow,
    observed: &ObservedNeedClaim,
    held: &HeldNeedClaim,
    generation: i64,
    carried: Carried<'_>,
) -> Result<(), Failure> {
    let id = &observed.need_claim_id;
    let offering = offering_on(tx, &held.offering_environment_id).await?;
    let hosted = "SELECT 1 AS found FROM environments WHERE id = ? AND target_id = ?";
    let here = tx.exists(hosted, values![&held.offering_environment_id, &target.id]).await?;
    let claimant: Option<EnvironmentRow> = by_id(tx, &held.claimant_environment_id).await?;
    let (Some(offering), true, Some(claimant)) = (offering, here, claimant) else {
        return keep_held_claim(tx, &target.id, id, held, generation, carried).await;
    };
    forget_orphan(tx, &target.id, "need_claim", id).await?;
    let row = insert_held(tx, host, &offering, &claimant, id, held, generation).await?;
    take_state(tx, host, target, &row, observed).await
}

/// Records a claim under the id it has: attached where the claimant's version declares its need and nothing else
/// supplies that, else detached.
async fn insert_held(
    tx: &Tx<'_>,
    host: &Host,
    offering: &NeedOfferingRow,
    claimant: &EnvironmentRow,
    id: &str,
    held: &HeldNeedClaim,
    generation: i64,
) -> Result<NeedClaimRow, Failure> {
    let path = &held.need.path;
    let current: Option<DeploymentRow> = match &claimant.current_deployment_id {
        Some(current) => by_id(tx, current).await?,
        None => None,
    };
    let (mut fields, mut used, mut other_named) = (None, false, false);
    if let Some(current) = &current {
        let application = Application::of(current)?.unwrap_or_default();
        fields = application.report.needs.iter().find(|need| &need.path == path).map(fields_of);
        let named = used_claims(current)?;
        used = named.values().any(|one| one.claim_id == id);
        other_named = !used && named.contains_key(path);
    }
    // Values set by hand stay, whether what runs has them or only the next deployment.
    let by_hand = "SELECT 1 AS found FROM need_values WHERE environment_id = ? AND need = ? AND offering IS NULL \
                   UNION ALL SELECT 1 AS found FROM deployment_needs WHERE deployment_id = ? AND need = ? \
                   AND offering IS NULL";
    let current_id = claimant.current_deployment_id.clone().unwrap_or_default();
    let set = tx.exists(by_hand, values![&claimant.id, path, current_id, path]).await?;
    let attached = claims_of(tx, &claimant.id).await?.into_iter().find(|claim| claim.need.as_ref() == Some(path));
    if let Some(other) = attached.as_ref().filter(|_| used) {
        detach(tx, other).await?;
    }
    let free = claimant.deleted_at.is_none() && (used || (fields.is_some() && !set && !other_named && attached.is_none()));
    let claim = NewClaim {
        id: id.to_owned(),
        offering: &offering.id,
        asked: &held.need,
        fields: fields.as_ref(),
        attached: free,
        generation,
        used,
    };
    let row = insert_claim(tx, claimant, claim).await?;
    publish_claim(tx, &row).await?;
    host.faults.reached("claims.taken_back")?;
    by_id(tx, id).await?.ok_or_else(|| Failure::internal("a claim is gone while it is taken back"))
}

/// Takes back the claims its target's agent named of an environment before it was registered as `offering`. Their values
/// follow.
pub async fn take_waiting(tx: &Tx<'_>, host: &Host, offering: &NeedOfferingRow, target: &str) -> Result<(), Failure> {
    let sql = "SELECT id, held_json FROM orphans WHERE target_id = ? AND kind = 'need_claim' AND held_json IS NOT NULL \
               ORDER BY id";
    for mut found in tx.all(sql, values![target]).await? {
        let (id, held): (String, String) = (found.take("id")?, found.take("held_json")?);
        let WaitingClaim { generation, claim } = serde_json::from_str(&held)?;
        if claim.offering_environment_id != offering.environment_id {
            continue;
        }
        let claimant: Option<EnvironmentRow> = by_id(tx, &claim.claimant_environment_id).await?;
        let Some(claimant) = claimant else { continue };
        let row = insert_held(tx, host, offering, &claimant, &id, &claim, generation).await?;
        forget_orphan(tx, target, "need_claim", &id).await?;
        // Its values were answered while nothing here could keep them.
        tx.run("UPDATE need_claims SET attempt = attempt + 1 WHERE id = ?", values![&id]).await?;
        publish_claim(tx, &NeedClaimRow { attempt: row.attempt + 1, ..row }).await?;
    }
    Ok(())
}

/// What a target's agent says it holds of a claim nothing here can place, kept until something can.
#[derive(Debug, Serialize, Deserialize)]
pub struct WaitingClaim {
    pub generation: i64,
    pub claim: HeldNeedClaim,
}

/// Once an environment is adopted as its agent runs it: the claims its deployment names are its needs' own, and what
/// was attached to those is detached; any other whose need its version does not declare, or has values for, is too.
pub async fn settle_adopted(tx: &Tx<'_>, environment: &EnvironmentRow, row: &DeploymentRow) -> Result<(), Failure> {
    settle_claims(tx, environment, row).await?;
    // The version it runs is what each claim is held to.
    let application = Application::of(row)?.unwrap_or_default();
    for claim in claims_of(tx, &environment.id).await? {
        let need = claim.need.as_ref().and_then(|path| application.report.needs.iter().find(|need| &need.path == path));
        if let Some(need) = need {
            let sql = "UPDATE need_claims SET fields_json = ? WHERE id = ?";
            tx.run(sql, values![serde_json::to_string(&fields_of(need))?, &claim.id]).await?;
        }
    }
    Ok(())
}

pub async fn claim_named(tx: &Tx<'_>, environment: &str, id: &str) -> Result<Option<NeedClaimRow>, Failure> {
    select_one(tx, "WHERE id = ? AND environment_id = ?", values![id, environment]).await
}

/// Whether an environment's claims would still be read on `target`: why not, of the first its version uses that is not.
pub async fn lost_reach(tx: &Tx<'_>, row: &DeploymentRow, target: &str) -> Result<Option<String>, Failure> {
    for (need, used) in used_claims(row)? {
        let Some(claim) = by_id::<NeedClaimRow>(tx, &used.claim_id).await? else { continue };
        let offering = offerings_where(tx, "WHERE id = ?", values![&claim.offering_id]).await?.pop();
        let offering = offering.ok_or_else(|| Failure::internal("a claim's offering is not there"))?;
        let reached = match offering.reaches(target) {
            Some(ValueSet::Internal) => true,
            Some(ValueSet::External) => claim.external_fingerprint.is_some(),
            None => false,
        };
        if !reached {
            return Ok(Some(format!("{need}: {}", offering.out_of_reach())));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_set_is_held_to_the_fields_of_its_need() {
        let fields = Fields::from([("url".to_owned(), true), ("schema".to_owned(), false)]);
        let set = |fields: &[(&str, &str)]| {
            fields.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect::<BTreeMap<_, _>>()
        };
        assert_eq!(misfit(&fields, &set(&[("url", "postgresql://x")])), None);
        for (values, named) in [
            (set(&[("schema", "app")]), "url"),
            (set(&[("url", "postgresql://hidden"), ("port", "5432")]), "port"),
            (set(&[("url", "hidden\0")]), "url"),
        ] {
            let why = misfit(&fields, &values).unwrap();
            assert!(why.contains(named) && !why.contains("hidden") && !why.contains("5432"), "{why}");
        }
    }

    #[test]
    fn a_claim_id_is_the_provisioner_protocols_behind_its_kind() {
        let id = new_claim_id().unwrap();
        let claim = id.strip_prefix("clm_").unwrap();
        assert!(claim.len() == 26 && claim.starts_with('c'), "{id}");
        assert!(claim.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()), "{id}");
        assert_ne!(id, new_claim_id().unwrap());
    }
}
