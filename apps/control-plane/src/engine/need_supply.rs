//! What supplies each need of a version that has no values of its own: its target's driver, a claim it holds, or a
//! new one of an offering. No Node twin.
//!
//! `decide` is the deploy protocol's rules over what the store says, asked once per deployment and kept on its row;
//! `claimed` makes and asks for the claims, and holds the deployment until each is ready.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};
use telo_agent_protocol::bounds::NEED_PARAMETERS_BYTES;
use telo_agent_protocol::{check_desired_item, ClaimedNeed, DesiredKind, DesiredNeedClaim, PresentNeedClaim};
use telorun_deploy_protocol::shapes::{DeploymentError, DeploymentStatus, NeedClaimState};
use telorun_deploy_protocol::OutcomeCode;

use crate::bounds::{NEED_CLAIM_WAIT, RESTORABLE};
use crate::error::Failure;
use crate::host::Host;
use crate::model::application::{Application, Need};
use crate::model::deployments::{outcome, record_event};
use crate::model::need_claims::{
    ask_again, attach, claims_of, fields_of, insert_claim, misfit, new_claim_id, publish_claim, used_claims,
    values_fingerprint, NeedClaimRow, NewClaim, UsedClaim, UsedClaims,
};
use crate::model::need_offerings::{agent_makes_claims, every_offering, Offering, ValueSet};
use crate::model::placements::facts_of;
use crate::model::rows::{AppRow, DeploymentRow, EnvironmentRow, ProjectRow, StageRow, TargetRow};
use crate::sealing::data_keys::DataKey;
use crate::store::records::by_id;
use crate::store::Tx;
use crate::values;

/// What the store says of a version's needs, and of what could supply them.
struct Standing<'a> {
    application: &'a Application,
    /// The needs that have values of their own.
    own: &'a BTreeMap<String, Vec<String>>,
    /// By need, the offering named for it; none of a deployment whose values are recorded ones.
    named: &'a BTreeMap<String, String>,
    /// The environment's, the last detached first.
    claims: &'a [NeedClaimRow],
    /// The oldest first.
    offerings: &'a [Offering],
    /// Where the version is to run.
    target: &'a str,
    /// Why no new claim is made for what runs there; `None` where its target's agent makes claims.
    unclaiming: Option<String>,
    environment: &'a str,
    project: &'a ProjectRow,
    /// The slugs of the environment's app and stage.
    app: &'a str,
    stage: &'a str,
}

/// A need supplied by a claim: the one it takes, or a new one.
struct Claimed<'a> {
    need: &'a Need,
    offering: &'a Offering,
    held: Option<&'a NeedClaimRow>,
    /// Another claim is attached to the need: this one replaces it once the version serves.
    replaces: bool,
}

#[derive(Default)]
struct Decided<'a> {
    claims: Vec<Claimed<'a>>,
    /// Why no offering supplies a need nothing supplies.
    clauses: Vec<String>,
}

/// Whether every configuration of the application misses it where nothing supplies it.
fn is_missed(need: &Need) -> bool {
    need.required && !need.optional && need.required_when.is_none()
}

fn own_offering(name: &str) -> String {
    format!("offering {name} is this environment's own")
}

fn unavailable(need: &Need, why: &str) -> DeploymentError {
    outcome(OutcomeCode::NeedClaimUnavailable, format!("{}: {why}", need.path))
}

/// The claim each need is supplied by, of those the version declares that `of_target` leaves out.
fn decide<'a>(standing: &Standing<'a>, of_target: &BTreeSet<String>) -> Result<Decided<'a>, DeploymentError> {
    let needs = &standing.application.report.needs;
    let attached = |need: &Need| standing.claims.iter().find(|claim| claim.need.as_ref() == Some(&need.path));
    let detached = |need: &'a Need| {
        let of = |claim: &&NeedClaimRow| claim.need.is_none() && claim.detached_from.as_ref() == Some(&need.path);
        standing.claims.iter().filter(of)
    };
    let offering_of = |claim: &NeedClaimRow| standing.offerings.iter().find(|one| one.row.id == claim.offering_id);
    let mut decided = Decided::default();
    let left = needs.iter().filter(|need| {
        need.host_need().is_none() && !standing.own.contains_key(&need.path) && !of_target.contains(&need.path)
    });
    for need in left {
        let (held, offering) = match standing.named.get(&need.path) {
            Some(name) => {
                let offering = standing.offerings.iter().find(|one| &one.row.name == name);
                let offering =
                    offering.ok_or_else(|| unavailable(need, &format!("there is no offering {name} any more")))?;
                if offering.is_of(standing.environment) {
                    return Err(unavailable(need, &own_offering(name)));
                }
                let of_it = |claim: &&NeedClaimRow| claim.offering_id == offering.row.id;
                let held = attached(need).filter(of_it).or_else(|| detached(need).find(of_it));
                if held.is_none() {
                    if !offering.is_open_to(&standing.project.id) {
                        let why = format!("offering {name} is closed to project {}", standing.project.slug);
                        return Err(unavailable(need, &why));
                    }
                    if let Some(why) = &standing.unclaiming {
                        return Err(unavailable(need, why));
                    }
                }
                (held, Some(offering))
            }
            None => {
                let held = attached(need).or_else(|| detached(need).next());
                (held, held.and_then(offering_of))
            }
        };
        if let Some(offering) = offering {
            if let Some(why) = offering.refuses_claims().filter(|_| held.is_none()) {
                return Err(unavailable(need, &why));
            }
            offering.covers(need, true, standing.target).map_err(|why| unavailable(need, &why))?;
            let replaces = attached(need).is_some_and(|claim| held.is_none_or(|held| held.id != claim.id));
            decided.claims.push(Claimed { need, offering, held, replaces });
            continue;
        }
        renamed(standing, need)?;
        if !is_missed(need) {
            continue;
        }
        let (mut candidates, mut clauses) = (Vec::new(), Vec::new());
        for offering in standing.offerings {
            if !offering.is_open_to(&standing.project.id) || !offering.concerns(need) {
                continue;
            }
            let barred = standing.unclaiming.clone();
            let barred = barred.or_else(|| offering.is_of(standing.environment).then(|| own_offering(&offering.row.name)));
            let barred = barred.or_else(|| offering.refuses_claims());
            match barred.map_or_else(|| offering.covers(need, false, standing.target), Err) {
                Ok(set) => candidates.push((set, offering)),
                Err(why) => clauses.push(format!("{}: {why}", need.path)),
            }
        }
        // What bars every offering alike is said once.
        clauses.dedup();
        let near = candidates.iter().find(|(set, _)| *set == ValueSet::Internal);
        match near.or_else(|| candidates.first()) {
            Some((_, offering)) => decided.claims.push(Claimed { need, offering, held: None, replaces: false }),
            None => decided.clauses.extend(clauses),
        }
    }
    Ok(decided)
}

/// A need nothing supplies or names an offering for, of a type a claim of a need the version dropped is of: it is that
/// need under another name, and never starts empty in silence.
fn renamed(standing: &Standing<'_>, need: &Need) -> Result<(), DeploymentError> {
    let declared = |path: &String| standing.application.report.needs.iter().any(|need| &need.path == path);
    for claim in standing.claims.iter().filter(|claim| claim.used) {
        let Some(dropped) = claim.need.as_ref().filter(|path| !declared(path)) else { continue };
        let offering = standing.offerings.iter().find(|one| one.row.id == claim.offering_id);
        let Some(offering) = offering.filter(|offering| offering.is_of_type(need, true)) else { continue };
        let detail = format!(
            "{dropped} is gone and {new} is new. Keep the name {dropped} to keep its data, or start empty with \
             `telo deploy needs set {app} {new} --offering {name} -s {stage}`",
            app = standing.app,
            stage = standing.stage,
            new = need.path,
            name = offering.row.name,
        );
        return Err(outcome(OutcomeCode::ClaimNeedRenamed, detail));
    }
    Ok(())
}

/// What supplies the needs of a version that have no values of their own.
#[derive(Default)]
pub struct Supply {
    /// By a claim, or by the target's driver.
    pub supplied: BTreeSet<String>,
    /// Why nothing supplies a need, for the refusal that names it missing.
    pub clauses: Vec<String>,
    /// The claims to make or take, found now; none where they were found before.
    found: Vec<Found>,
}

struct Found {
    need: Need,
    offering_id: String,
    offering: String,
    /// Why its provisioner is not asked now.
    refuses: Option<String>,
    set: ValueSet,
    held: Option<NeedClaimRow>,
    replaces: bool,
}

/// The needs the driver of `target` supplies to the project's environments, and why not those it withholds from it.
fn of_target(
    target: &TargetRow,
    project: &ProjectRow,
    application: &Application,
    own: &BTreeMap<String, Vec<String>>,
) -> Result<(BTreeSet<String>, Vec<String>, BTreeSet<String>), Failure> {
    let (mut given, mut clauses, mut withheld) = (BTreeSet::new(), Vec::new(), BTreeSet::new());
    let supplied = facts_of(target)?.and_then(|facts| facts.supplied_needs).unwrap_or_default();
    if supplied.is_empty() {
        return Ok((given, clauses, withheld));
    }
    let settings: Value = serde_json::from_str(&target.settings_json)?;
    for need in application.report.needs.iter().filter(|need| !own.contains_key(&need.path)) {
        let of_type = |one: &&telo_agent_protocol::SuppliedNeed| {
            one.r#type.module == need.r#type.module && one.r#type.name == need.r#type.name
        };
        let Some(one) = supplied.iter().find(of_type) else { continue };
        let listed = one.projects_setting.split('.').try_fold(&settings, |at, name| at.get(name));
        let listed = listed.and_then(Value::as_array);
        if listed.is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(&project.id))) {
            given.insert(need.path.clone());
            continue;
        }
        withheld.insert(need.path.clone());
        if is_missed(need) {
            let (name, label, slug) = (&target.name, &one.label, &project.slug);
            clauses.push(format!("target {name} does not allow {label} for project {slug}"));
        }
    }
    Ok((given, clauses, withheld))
}

/// Finds what supplies each need of the version: once, and from then on what its row says.
pub async fn find(
    tx: &Tx<'_>,
    environment: &EnvironmentRow,
    target: &TargetRow,
    row: &DeploymentRow,
    application: &Application,
    own: &BTreeMap<String, Vec<String>>,
    named: &BTreeMap<String, String>,
) -> Result<Result<Supply, DeploymentError>, Failure> {
    let project: ProjectRow = named_row(tx, &environment.project_id).await?;
    let (mut supplied, mut clauses, withheld) = of_target(target, &project, application, own)?;
    if row.need_claims_json.is_some() {
        supplied.extend(used_claims(row)?.into_keys());
        return Ok(Ok(Supply { supplied, clauses, found: Vec::new() }));
    }
    let claims = claims_of(tx, &environment.id).await?;
    let offerings = every_offering(tx).await?;
    let app: AppRow = named_row(tx, &environment.app_id).await?;
    let stage: StageRow = named_row(tx, &environment.stage_id).await?;
    let nothing = BTreeMap::new();
    let unclaiming = (!agent_makes_claims(tx, &target.id).await?)
        .then(|| format!("target {}'s agent makes no need claims: update it", target.name));
    let standing = Standing {
        application,
        own,
        named: if row.values_recorded { &nothing } else { named },
        claims: &claims,
        offerings: &offerings,
        target: &target.id,
        unclaiming,
        environment: &environment.id,
        project: &project,
        app: &app.slug,
        stage: &stage.slug,
    };
    // What the driver supplies, or withholds from the project, no offering does.
    let left_out = supplied.iter().chain(&withheld).cloned().collect();
    let decided = match decide(&standing, &left_out) {
        Ok(decided) => decided,
        Err(error) => return Ok(Err(error)),
    };
    clauses.extend(decided.clauses);
    let mut found = Vec::with_capacity(decided.claims.len());
    for claimed in decided.claims {
        supplied.insert(claimed.need.path.clone());
        found.push(Found {
            need: claimed.need.clone(),
            offering_id: claimed.offering.row.id.clone(),
            offering: claimed.offering.row.name.clone(),
            refuses: claimed.offering.refuses_claims(),
            set: claimed.offering.reaches(&target.id).unwrap_or(ValueSet::External),
            held: claimed.held.cloned(),
            replaces: claimed.replaces,
        });
    }
    Ok(Ok(Supply { supplied, clauses, found }))
}

async fn named_row<R: crate::store::records::Record>(tx: &Tx<'_>, id: &str) -> Result<R, Failure> {
    by_id(tx, id).await?.ok_or_else(|| Failure::internal("what an environment belongs to is not there"))
}

/// The need as its claim's item carries it; why it cannot be carried.
fn asked(need: &Need) -> Result<ClaimedNeed, String> {
    let parameters = match &need.parameters {
        Value::Object(parameters) => parameters.clone(),
        Value::Null => Map::new(),
        _ => return Err("its parameters are no object".to_owned()),
    };
    let bytes = Value::Object(parameters.clone()).to_string().len();
    if bytes > NEED_PARAMETERS_BYTES {
        return Err(format!("its parameters are {bytes} bytes, and a claim carries at most {NEED_PARAMETERS_BYTES}"));
    }
    let asked = ClaimedNeed {
        path: need.path.clone(),
        version: need.version.clone(),
        features: need.features.clone(),
        parameters,
    };
    // By the reader the item is held to, whatever else of it is past a bound.
    let item = DesiredNeedClaim::Present(PresentNeedClaim {
        need_claim_id: format!("clm_c{}", "0".repeat(25)),
        generation: 1,
        attempt: 0,
        offering_environment_id: "env_0000000000".to_owned(),
        claimant_environment_id: "env_0000000000".to_owned(),
        need: asked,
    });
    let json = serde_json::to_vec(&item).map_err(|error| error.to_string())?;
    if let Err(refused) = check_desired_item(DesiredKind::NeedClaim, &json) {
        return Err(format!("no claim can carry it: {} {}", refused.pointer, refused.message));
    }
    match item {
        DesiredNeedClaim::Present(present) => Ok(present.need),
        DesiredNeedClaim::Absent(_) => Err("no claim can carry it".to_owned()),
    }
}

pub enum Claims {
    /// Every one is ready: what the version is given, by need.
    Ready(UsedClaims),
    Waiting,
    Refused(DeploymentError),
}

/// Makes the claims `find` found, asks again for those not ready, and answers whether all of them are.
pub async fn claimed(
    tx: &Tx<'_>,
    host: &Host,
    environment: &EnvironmentRow,
    target: &TargetRow,
    row: &DeploymentRow,
    key: &DataKey,
    supply: Supply,
) -> Result<Claims, Failure> {
    if row.need_claims_json.is_some() {
        return standing(tx, environment, target, row, key).await;
    }
    // Every need is judged before anything is made for one.
    let mut requests = Vec::with_capacity(supply.found.len());
    for found in supply.found {
        let request = match asked(&found.need) {
            Ok(request) => request,
            Err(why) => return Ok(Claims::Refused(unavailable(&found.need, &why))),
        };
        let stands = stands(&found, &request, key)?;
        // One that holds its values asks nothing of its provisioner.
        if let Some(why) = found.refuses.as_ref().filter(|_| !stands) {
            return Ok(Claims::Refused(unavailable(&found.need, why)));
        }
        requests.push((found, request, stands));
    }
    let mut used = UsedClaims::new();
    for (found, request, stands) in &requests {
        let claim_id = make(tx, environment, found, request, *stands).await?;
        used.insert(found.need.path.clone(), UsedClaim { claim_id, fingerprint: None });
    }
    host.faults.reached("claims.made")?;
    let next = DeploymentRow {
        need_claims_json: Some(serde_json::to_string(&used)?),
        claims_since: Some(tx.now),
        ..row.clone()
    };
    let sql = "UPDATE deployments SET need_claims_json = ?, claims_since = ? WHERE id = ?";
    tx.run(sql, values![&next.need_claims_json, next.claims_since, &next.id]).await?;
    let stands = standing(tx, environment, target, &next, key).await?;
    if matches!(stands, Claims::Waiting) {
        let of: Vec<String> =
            requests.iter().map(|(found, ..)| format!("{} (offering {})", found.need.path, found.offering)).collect();
        let message = format!("Waiting for what is supplied to {}.", of.join(", "));
        record_event(tx, &row.id, DeploymentStatus::Preparing, &message, None).await?;
    }
    Ok(stands)
}

/// Whether the claim a need takes is ready as the need asks, with the values its environment reads.
fn stands(found: &Found, request: &ClaimedNeed, key: &DataKey) -> Result<bool, Failure> {
    let Some(held) = found.held.as_ref().filter(|held| held.is(NeedClaimState::Ready)) else { return Ok(false) };
    let values = held.values(key, found.set)?;
    let fits = values.is_some_and(|values| misfit(&fields_of(&found.need), &values).is_none());
    Ok(fits && held.asked_json == serde_json::to_string(request)?)
}

/// Has the claim of a need made, taken back or asked for again, and answers its id.
async fn make(
    tx: &Tx<'_>,
    environment: &EnvironmentRow,
    found: &Found,
    request: &ClaimedNeed,
    stands: bool,
) -> Result<String, Failure> {
    let fields = fields_of(&found.need);
    let Some(held) = &found.held else {
        let claim = NewClaim {
            id: new_claim_id()?,
            offering: &found.offering_id,
            asked: request,
            fields: Some(&fields),
            attached: !found.replaces,
            generation: 0,
            used: false,
        };
        let made = insert_claim(tx, environment, claim).await?;
        publish_claim(tx, &made).await?;
        return Ok(made.id);
    };
    if held.need.is_none() {
        if found.replaces {
            // Kept for as long as a new one would be, while the version that takes it is put in place.
            let sql = "UPDATE need_claims SET deletes_at = ? WHERE id = ?";
            tx.run(sql, values![tx.now + RESTORABLE, &held.id]).await?;
        } else {
            attach(tx, &held.id, &found.need.path).await?;
        }
    }
    if stands {
        let sql = "UPDATE need_claims SET fields_json = ? WHERE id = ?";
        tx.run(sql, values![serde_json::to_string(&fields)?, &held.id]).await?;
    } else {
        ask_again(tx, held, request, &fields).await?;
    }
    Ok(held.id.clone())
}

/// How the claims a deployment takes values from stand.
async fn standing(
    tx: &Tx<'_>,
    environment: &EnvironmentRow,
    target: &TargetRow,
    row: &DeploymentRow,
    key: &DataKey,
) -> Result<Claims, Failure> {
    let mut used = used_claims(row)?;
    if used.is_empty() {
        return Ok(Claims::Ready(used));
    }
    let offerings = every_offering(tx).await?;
    let claims = claims_of(tx, &environment.id).await?;
    let late = tx.now - row.claims_since.unwrap_or(tx.now) > NEED_CLAIM_WAIT;
    let refused = |need: &str, why: String| {
        Ok(Claims::Refused(outcome(OutcomeCode::NeedClaimUnavailable, format!("{need}: {why}"))))
    };
    let mut waiting = false;
    for (need, one) in &mut used {
        let Some(claim) = claims.iter().find(|claim| claim.id == one.claim_id) else {
            return refused(need, "its claim was deleted".to_owned());
        };
        let offering = offerings.iter().find(|offering| offering.row.id == claim.offering_id);
        let offering = offering.ok_or_else(|| Failure::internal("a claim's offering is not there"))?;
        let Some(set) = offering.reaches(&target.id) else { return refused(need, offering.out_of_reach()) };
        match NeedClaimState::from(claim.state.as_str()) {
            NeedClaimState::Ready => {
                let Some(values) = claim.values(key, set)? else { return refused(need, offering.out_of_reach()) };
                one.fingerprint = Some(values_fingerprint(key, &values));
            }
            NeedClaimState::Failing => {
                let why = claim.message.clone().unwrap_or_else(|| "its provisioner refused it".to_owned());
                return refused(need, why);
            }
            _ if late => {
                let minutes = NEED_CLAIM_WAIT / crate::bounds::MINUTE;
                let name = &offering.row.name;
                let last = claim.message.as_ref().map(|message| format!(": {message}")).unwrap_or_default();
                return refused(need, format!("offering {name} did not make it within {minutes} minutes{last}"));
            }
            _ => waiting = true,
        }
    }
    Ok(if waiting { Claims::Waiting } else { Claims::Ready(used) })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const MODULE: &str = "oci://ghcr.io/acme/queue";
    const QUEUE: (&str, &str) = (MODULE, "QueueAccess");

    fn application(module: &str, required: bool) -> Application {
        let need = json!({
            "path": "jobs", "type": { "module": module, "name": "QueueAccess" }, "version": ">=3.0.0",
            "features": ["streams"], "required": required, "fields": {},
        });
        Application::read("app/telo.yaml", json!({}), json!({ "needs": [need] })).unwrap()
    }

    fn queue(name: &str, target: &str, external: bool) -> Offering {
        Offering::answering(name, target, QUEUE, "3.1.0", &["streams"], external)
    }

    /// The offerings chosen for the needs, or why none is; or the refusal.
    fn chosen(
        application: &Application,
        offerings: &[Offering],
        named: Option<&str>,
    ) -> Result<(Vec<String>, Vec<String>), (String, String)> {
        let named = named.map(|name| ("jobs".to_owned(), name.to_owned())).into_iter().collect();
        let project = ProjectRow {
            id: "prj_1".to_owned(),
            name: "Acme".to_owned(),
            slug: "acme".to_owned(),
            default_stage_id: None,
            had_stage: true,
            version: 1,
            created_at: 0,
            updated_at: 0,
        };
        let own = BTreeMap::new();
        let standing = Standing {
            application,
            own: &own,
            named: &named,
            claims: &[],
            offerings,
            target: "here",
            unclaiming: None,
            environment: "env_shop",
            project: &project,
            app: "shop",
            stage: "production",
        };
        match decide(&standing, &BTreeSet::new()) {
            Ok(decided) => {
                let names = decided.claims.iter().map(|claimed| claimed.offering.row.name.clone()).collect();
                Ok((names, decided.clauses))
            }
            Err(error) => Err((error.code, error.detail.unwrap_or_default())),
        }
    }

    #[test]
    fn the_oldest_offering_on_the_own_target_is_taken_else_the_oldest_that_reaches_it() {
        let app = application(MODULE, true);
        let taken = |offerings: &[Offering]| chosen(&app, offerings, None).unwrap();
        let (far, near, nearer) = (queue("far", "there", true), queue("near", "here", false), queue("later", "here", false));
        let one = |name: &str| (vec![name.to_owned()], Vec::new());
        assert_eq!(taken(&[far.clone(), near.clone(), nearer.clone()]), one("near"));
        let own = "jobs: offering shop is this environment's own";
        assert_eq!(taken(&[queue("shop", "here", false)]), (Vec::new(), vec![own.to_owned()]));
        assert_eq!(taken(&[queue("mute", "there", false), far.clone()]), one("far"));
        // By itself, an offering is taken for no need the version runs without.
        assert_eq!(chosen(&application(MODULE, false), &[near.clone()], None), Ok((Vec::new(), Vec::new())));
        assert_eq!(chosen(&application(MODULE, false), &[near, far], Some("far")), Ok(one("far")));
    }

    #[test]
    fn each_open_offering_of_the_type_or_its_name_says_why_it_supplies_nothing() {
        let app = application(MODULE, true);
        let local = application("./../modules/queue", true);
        let old = Offering::answering("old", "here", QUEUE, "2.9.0", &["streams"], false);
        let plain = Offering::answering("plain", "here", QUEUE, "3.1.0", &[], false);
        let other = Offering::answering("sql", "here", ("oci://ghcr.io/acme/sql", "SqlAccess"), "1.0.0", &[], false);
        let unread = queue("unread", "here", false).unanswered("connection refused");
        let offerings = [old, plain, other, unread, queue("closed", "here", false).closed(), queue("far", "there", false)];
        let (names, clauses) = chosen(&app, &offerings, None).unwrap();
        assert!(names.is_empty());
        assert_eq!(
            clauses,
            [
                "jobs: offering old is version 2.9.0, and the need asks for >=3.0.0",
                "jobs: offering plain carries no feature streams",
                "jobs: offering unread has not answered yet: connection refused",
                "jobs: offering far is reached from its own target alone",
            ]
        );
        let mine = [queue("queue", "here", false)];
        let why = format!("jobs: offering queue supplies {MODULE} QueueAccess; this app takes QueueAccess from ./../modules/queue");
        assert_eq!(chosen(&local, &mine, None), Ok((Vec::new(), vec![why])));
        // Named, a type read from the filesystem is told by its name.
        assert_eq!(chosen(&local, &mine, Some("queue")), Ok((vec!["queue".to_owned()], Vec::new())));
    }

    #[test]
    fn a_named_offering_that_cannot_supply_the_need_is_refused_as_it_is_named() {
        let app = application(MODULE, true);
        let refused = |offering: Offering| chosen(&app, &[offering], Some("queue")).unwrap_err();
        let why = |detail: &str| ("need_claim_unavailable".to_owned(), format!("jobs: {detail}"));
        assert_eq!(refused(queue("other", "here", false)), why("there is no offering queue any more"));
        let mut own = queue("queue", "here", false);
        own.row.environment_id = "env_shop".to_owned();
        assert_eq!(refused(own), why("offering queue is this environment's own"));
        assert_eq!(refused(queue("queue", "here", false).closed()), why("offering queue is closed to project acme"));
        assert_eq!(refused(queue("queue", "there", false)), why("offering queue is reached from its own target alone"));
        let unread = queue("queue", "here", false).unanswered("timed out");
        assert_eq!(refused(unread), why("offering queue has not answered yet: timed out"));
    }
}
