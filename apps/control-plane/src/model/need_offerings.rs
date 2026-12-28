//! Need offerings: a provisioner's environment registered under a name, what its provisioner answered, and whether a
//! need can be supplied from it. No Node twin.
//!
//! What an offering answered is stored as its target's agent reports it; whether it is available is derived, whenever
//! it is asked, from that answer, its environment and the agent, so none of those changing leaves a stale copy.

use telo_agent_protocol::{NeedType, ObservedNeedOffering, NEED_CLAIMS_FEATURE};
use telorun_deploy_protocol::shapes::{NeedOffering, NeedType as ShownType, OpenNeedOffering};
use telorun_deploy_protocol::{IdKind, ProblemCode};

use super::application::{Application, Need};
use super::need_claims::take_waiting;
use super::publication::{publish_environment, target_of};
use super::rows::{DeploymentRow, EnvironmentRow, TargetRow};
use super::version_range::accepts;
use crate::error::Failure;
use crate::host::Host;
use crate::identity::tokens::{ids_json, ids_of};
use crate::protocol::refusal::Refusal;
use crate::random::new_id;
use crate::store::records::{by_id, insert, select};
use crate::store::{placeholders, texts, Tx, Value};
use crate::{record, values};

record! {
    pub struct NeedOfferingRow of "need_offerings" {
        id: String,
        name: String,
        environment_id: String,
        allowed_project_ids_json: Option<String>,
        type_module: Option<String>,
        type_name: Option<String>,
        answered_type_module: Option<String>,
        answered_type_name: Option<String>,
        version: Option<String>,
        features_json: Option<String>,
        external: Option<i64>,
        read_message: Option<String>,
        created_at: i64,
    }
}

/// The value set of a claim a claimant is given, by where it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueSet {
    /// On the offering's own target.
    Internal,
    /// On any other.
    External,
}

/// Why an offering takes no new claim.
#[derive(Debug, Clone)]
enum Unavailable {
    Deleted,
    Suspended,
    NoPort,
    /// Its target has no agent, or one that makes no claims.
    Unserved(&'static str),
    Unanswered,
    /// Its environment answers another type now.
    Another(NeedType),
}

/// An offering as it stands.
#[derive(Debug, Clone)]
pub struct Offering {
    pub row: NeedOfferingRow,
    /// Where its environment runs.
    pub target_id: String,
    /// The projects that may make new claims from it; `None` for every one.
    allowed: Option<Vec<String>>,
    features: Vec<String>,
    unavailable: Option<Unavailable>,
}

/// Whether an agent of these features makes claims and reads offerings.
pub fn makes_claims(features: &[String]) -> bool {
    features.iter().any(|feature| feature == NEED_CLAIMS_FEATURE)
}

/// Whether the agent of a target makes claims; not where it has none.
pub async fn agent_makes_claims(tx: &Tx<'_>, target: &str) -> Result<bool, Failure> {
    let row = tx.get("SELECT features_json FROM agents WHERE target_id = ?", values![target]).await?;
    let Some(mut row) = row else { return Ok(false) };
    Ok(makes_claims(&serde_json::from_str::<Vec<String>>(&row.take::<String>("features_json")?)?))
}

/// Whether the type `need` asks for is the one of `module` and `name`. One read from the filesystem has no published
/// identity: it is told by its name, and only where an offering is named for it (`by_name`).
fn is_type(need: &Need, module: &str, name: &str, by_name: bool) -> bool {
    let of_filesystem = need.r#type.module.starts_with("./");
    need.r#type.name == name && if of_filesystem { by_name } else { need.r#type.module == module }
}

impl Offering {
    pub fn is_available(&self) -> bool {
        self.unavailable.is_none()
    }

    /// The type it was registered with, once its provisioner answered.
    fn supplies(&self) -> Option<(&str, &str)> {
        self.row.type_module.as_deref().zip(self.row.type_name.as_deref())
    }

    /// Whether it is the offering `environment` runs itself, which supplies it nothing.
    pub fn is_of(&self, environment: &str) -> bool {
        self.row.environment_id == environment
    }

    pub fn is_open_to(&self, project: &str) -> bool {
        self.allowed.as_ref().is_none_or(|allowed| allowed.iter().any(|id| id == project))
    }

    /// The set an environment on `target` reads, or `None` where it cannot be reached from there.
    pub fn reaches(&self, target: &str) -> Option<ValueSet> {
        if self.target_id == target {
            return Some(ValueSet::Internal);
        }
        (self.row.external == Some(1)).then_some(ValueSet::External)
    }

    /// Whether `need` is of its type, as `is_type` compares.
    pub fn is_of_type(&self, need: &Need, by_name: bool) -> bool {
        self.supplies().is_some_and(|(module, name)| is_type(need, module, name, by_name))
    }

    /// Whether what `need` would have been told of it: it supplies the type, or one of that name from another module,
    /// or has not answered.
    pub fn concerns(&self, need: &Need) -> bool {
        self.supplies().is_none_or(|(_, name)| need.r#type.name == name)
    }

    /// Why it is not available, as whoever administers it is told.
    fn why_unavailable(&self) -> Option<String> {
        let name = &self.row.name;
        Some(match self.unavailable.as_ref()? {
            Unavailable::Deleted => "its environment is deleted".to_owned(),
            Unavailable::Suspended => "its environment is suspended".to_owned(),
            Unavailable::NoPort => "its environment's version declares no provisioner port".to_owned(),
            Unavailable::Unserved(why) => (*why).to_owned(),
            Unavailable::Unanswered => {
                self.row.read_message.clone().unwrap_or_else(|| "its provisioner has not answered yet".to_owned())
            }
            Unavailable::Another(other) => {
                let (module, supplied) = self.supplies().unwrap_or_default();
                format!(
                    "offering {name} supplies {module} {supplied}; its environment now answers {} {}",
                    other.module, other.name
                )
            }
        })
    }

    /// Why no claim is made from it now, whatever is asked, as a deployment is told.
    pub fn refuses_claims(&self) -> Option<String> {
        let name = &self.row.name;
        Some(match (self.unavailable.as_ref()?, &self.row.read_message) {
            (Unavailable::Unanswered, None) => format!("offering {name} has not answered yet"),
            (Unavailable::Unanswered, Some(message)) => format!("offering {name} has not answered yet: {message}"),
            (Unavailable::Another(_), _) => self.why_unavailable()?,
            _ => format!("offering {name} is not available: {}", self.why_unavailable()?),
        })
    }

    /// The set an environment on `target` would read of a claim for `need`, by its last answer; or why it does not
    /// supply the need. Its availability is another question (`refuses_claims`).
    pub fn covers(&self, need: &Need, by_name: bool, target: &str) -> Result<ValueSet, String> {
        let name = &self.row.name;
        if let Some(Unavailable::Another(_)) = &self.unavailable {
            return Err(self.why_unavailable().unwrap_or_default());
        }
        let Some((module, supplied)) = self.supplies() else {
            return Err(self.refuses_claims().unwrap_or_else(|| format!("offering {name} has not answered yet")));
        };
        if !is_type(need, module, supplied, by_name) {
            let (asked, of) = (&need.r#type.name, &need.r#type.module);
            return Err(format!("offering {name} supplies {module} {supplied}; this app takes {asked} from {of}"));
        }
        let version = self.row.version.as_deref().unwrap_or_default();
        if let Some(range) = need.version.as_deref().filter(|range| !accepts(range, version)) {
            return Err(format!("offering {name} is version {version}, and the need asks for {range}"));
        }
        let lacking: Vec<&str> =
            need.features.iter().filter(|feature| !self.features.contains(feature)).map(String::as_str).collect();
        if !lacking.is_empty() {
            return Err(format!("offering {name} carries no feature {}", lacking.join(", ")));
        }
        self.reaches(target).ok_or_else(|| self.out_of_reach())
    }

    pub fn out_of_reach(&self) -> String {
        format!("offering {} is reached from its own target alone", self.row.name)
    }

    pub fn view(&self) -> NeedOffering {
        let row = &self.row;
        NeedOffering {
            id: row.id.clone(),
            name: row.name.clone(),
            environment_id: row.environment_id.clone(),
            target_id: self.target_id.clone(),
            allowed_project_ids: self.allowed.clone(),
            r#type: self.supplies().map(shown_type),
            version: row.version.clone(),
            features: row.features_json.as_ref().map(|_| self.features.clone()),
            external: row.external.map(|external| external == 1),
            available: self.is_available(),
            message: self.why_unavailable().or_else(|| row.read_message.clone()),
        }
    }
}

fn shown_type((module, name): (&str, &str)) -> ShownType {
    ShownType { module: module.to_owned(), name: name.to_owned() }
}

/// The offerings `rest` selects of `need_offerings`, each as it stands.
pub async fn offerings_where(tx: &Tx<'_>, rest: &str, values: Vec<Value>) -> Result<Vec<Offering>, Failure> {
    let rows: Vec<NeedOfferingRow> = select(tx, rest, values).await?;
    let mut offerings = Vec::with_capacity(rows.len());
    if rows.is_empty() {
        return Ok(offerings);
    }
    let sql = format!(
        "SELECT o.id AS id, e.target_id AS target_id, e.deleted_at AS deleted_at, e.suspended AS suspended, \
         d.inputs_json AS inputs_json, a.features_json AS features_json FROM need_offerings o \
         JOIN environments e ON e.id = o.environment_id LEFT JOIN deployments d ON d.id = e.current_deployment_id \
         LEFT JOIN agents a ON a.target_id = e.target_id WHERE o.id IN {}",
        placeholders(rows.len())
    );
    let mut standing = std::collections::BTreeMap::new();
    for mut found in tx.all(&sql, texts(rows.iter().map(|row| &row.id))).await? {
        standing.insert(found.take::<String>("id")?, found);
    }
    for row in rows {
        let mut found = standing.remove(&row.id).ok_or_else(|| Failure::internal("an offering's environment is gone"))?;
        let inputs: Option<String> = found.take("inputs_json")?;
        let port = match inputs {
            Some(inputs) => {
                let read = Application::read("", serde_json::from_str(&inputs)?, serde_json::json!({}));
                read.map_err(Failure::internal)?.provisioner_port().is_some()
            }
            None => false,
        };
        let spoken: Option<Vec<String>> =
            found.take::<Option<String>>("features_json")?.as_deref().map(serde_json::from_str).transpose()?;
        let answered = row.answered_type_module.as_ref().zip(row.answered_type_name.as_ref());
        let supplied = row.type_module.as_ref().zip(row.type_name.as_ref());
        let unavailable = if found.take::<Option<i64>>("deleted_at")?.is_some() {
            Some(Unavailable::Deleted)
        } else if found.take::<i64>("suspended")? == 1 {
            Some(Unavailable::Suspended)
        } else if !port {
            Some(Unavailable::NoPort)
        } else if let Some(why) = match &spoken {
            None => Some("its target has no agent"),
            Some(features) if !makes_claims(features) => Some("its target's agent makes no need claims: update it"),
            Some(_) => None,
        } {
            Some(Unavailable::Unserved(why))
        } else {
            match (supplied, answered) {
                (Some(supplied), Some(answered)) if supplied == answered => None,
                (Some(_), Some((module, name))) => {
                    Some(Unavailable::Another(NeedType { module: module.clone(), name: name.clone() }))
                }
                _ => Some(Unavailable::Unanswered),
            }
        };
        let features = row.features_json.as_deref().map(serde_json::from_str).transpose()?.unwrap_or_default();
        let allowed = ids_of(row.allowed_project_ids_json.as_deref())?;
        offerings.push(Offering { target_id: found.take("target_id")?, allowed, features, unavailable, row });
    }
    Ok(offerings)
}

/// Every offering, the oldest first: the order one is chosen in.
pub async fn every_offering(tx: &Tx<'_>) -> Result<Vec<Offering>, Failure> {
    offerings_where(tx, "ORDER BY created_at, id", values![]).await
}

/// What a viewer of an environment reads of the offerings a new claim of it could be made from, the oldest first;
/// none where the agent of its target makes no claims.
pub fn open_to(offerings: &[Offering], environment: &EnvironmentRow, makes_claims: bool) -> Vec<OpenNeedOffering> {
    let mut open = Vec::new();
    for offering in offerings.iter().filter(|offering| makes_claims && !offering.is_of(&environment.id)) {
        let taken = offering.is_available() && offering.reaches(&environment.target_id).is_some();
        if !taken || !offering.is_open_to(&environment.project_id) {
            continue;
        }
        let (Some(supplied), Some(version)) = (offering.supplies(), offering.row.version.clone()) else { continue };
        open.push(OpenNeedOffering {
            name: offering.row.name.clone(),
            r#type: shown_type(supplied),
            version,
            features: offering.features.clone(),
        });
    }
    open
}

/// Why an environment cannot be registered as an offering of a name.
#[derive(Debug)]
pub enum Unregistrable {
    NoEnvironment,
    NeverHealthy,
    NoPort,
    Draining,
    /// It holds an offering already.
    Held,
    NameTaken,
}

pub async fn name_taken(tx: &Tx<'_>, name: &str) -> Result<bool, Failure> {
    tx.exists("SELECT 1 AS found FROM need_offerings WHERE name = ?", values![name]).await
}

/// The environment a provisioner runs in, where it may become the offering `name`: one whose version that serves
/// declares the one port it is called on.
pub async fn registrable(
    tx: &Tx<'_>,
    name: &str,
    environment: &str,
) -> Result<Result<EnvironmentRow, Unregistrable>, Failure> {
    let environment: Option<EnvironmentRow> = by_id(tx, environment).await?;
    let Some(environment) = environment.filter(|environment| environment.deleted_at.is_none()) else {
        return Ok(Err(Unregistrable::NoEnvironment));
    };
    let current: Option<DeploymentRow> = match &environment.current_deployment_id {
        Some(current) => by_id(tx, current).await?,
        None => None,
    };
    let Some(current) = current else { return Ok(Err(Unregistrable::NeverHealthy)) };
    if Application::of(&current)?.unwrap_or_default().provisioner_port().is_none() {
        return Ok(Err(Unregistrable::NoPort));
    }
    if target_of(tx, &environment).await?.drain_to_target_id.is_some() {
        return Ok(Err(Unregistrable::Draining));
    }
    if offering_on(tx, &environment.id).await?.is_some() {
        return Ok(Err(Unregistrable::Held));
    }
    if name_taken(tx, name).await? {
        return Ok(Err(Unregistrable::NameTaken));
    }
    Ok(Ok(environment))
}

/// Makes a [`registrable`] environment the offering `name`, open to `allowed`: every project for `None`.
pub async fn register(
    tx: &Tx<'_>,
    host: &Host,
    name: String,
    environment: &EnvironmentRow,
    allowed: Option<&[String]>,
) -> Result<NeedOfferingRow, Failure> {
    let row = NeedOfferingRow {
        id: new_id(IdKind::NeedOffering)?,
        name,
        environment_id: environment.id.clone(),
        allowed_project_ids_json: ids_json(allowed)?,
        type_module: None,
        type_name: None,
        answered_type_module: None,
        answered_type_name: None,
        version: None,
        features_json: None,
        external: None,
        read_message: None,
        created_at: tx.now,
    };
    insert(tx, &row, "").await?;
    // Its agent asks the provisioner what it supplies once the item names the offering.
    publish_environment(tx, &host.keys, &environment.id).await?;
    // What its agent held of an offering a restored store had lost.
    take_waiting(tx, host, &row, &environment.target_id).await?;
    Ok(row)
}

/// The offering registered on an environment.
pub async fn offering_on(tx: &Tx<'_>, environment: &str) -> Result<Option<NeedOfferingRow>, Failure> {
    Ok(select(tx, "WHERE environment_id = ?", values![environment]).await?.pop())
}

/// Refuses what would take the environment of an offering away: `column` of `environments` is `id`, `what` the
/// sentence before the offering's name.
pub async fn refuse_held(tx: &Tx<'_>, column: &'static str, id: &str, what: &str) -> Result<(), Failure> {
    let rest = format!(
        "WHERE environment_id IN (SELECT id FROM environments WHERE {column} = ?) ORDER BY created_at, id"
    );
    let held: Vec<NeedOfferingRow> = select(tx, &rest, values![id]).await?;
    let Some(first) = held.first() else { return Ok(()) };
    let refusal = Refusal::new(ProblemCode::NeedOfferingExists).detail(format!("{what} {}.", first.name));
    Err(refusal.with("needOfferingIds", held.iter().map(|row| row.id.clone()).collect::<Vec<_>>()).into())
}

/// Takes what a target's agent last heard of the provisioner of an offering there. A failure is told beside the last
/// answer and never clears it; the type is fixed by the first.
pub async fn take_report(tx: &Tx<'_>, target: &TargetRow, observed: &ObservedNeedOffering) -> Result<(), Failure> {
    let Some(row) = by_id::<NeedOfferingRow>(tx, &observed.need_offering_id).await? else { return Ok(()) };
    let hosted = "SELECT 1 AS found FROM environments WHERE id = ? AND target_id = ?";
    if !tx.exists(hosted, values![&row.environment_id, &target.id]).await? {
        return Ok(());
    }
    let answer = (&observed.r#type, &observed.version, &observed.features, observed.external);
    let (Some(answered), Some(version), Some(features), Some(external)) = answer else {
        let sql = "UPDATE need_offerings SET read_message = ? WHERE id = ?";
        tx.run(sql, values![&observed.message, &row.id]).await?;
        return Ok(());
    };
    tx.run(
        "UPDATE need_offerings SET type_module = coalesce(type_module, ?), type_name = coalesce(type_name, ?), \
         answered_type_module = ?, answered_type_name = ?, version = ?, features_json = ?, external = ?, \
         read_message = NULL WHERE id = ?",
        values![
            &answered.module,
            &answered.name,
            &answered.module,
            &answered.name,
            version,
            serde_json::to_string(features)?,
            external,
            &row.id,
        ],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
impl Offering {
    /// One of `target`, open to every project, which answered `module`, `name`, `version` and `features`; with values
    /// for other targets where `external`.
    pub fn answering(named: &str, target: &str, supplied: (&str, &str), version: &str, features: &[&str], external: bool) -> Self {
        let (module, name) = (Some(supplied.0.to_owned()), Some(supplied.1.to_owned()));
        let row = NeedOfferingRow {
            id: format!("nof_{named}"),
            name: named.to_owned(),
            environment_id: format!("env_{named}"),
            allowed_project_ids_json: None,
            type_module: module.clone(),
            type_name: name.clone(),
            answered_type_module: module,
            answered_type_name: name,
            version: Some(version.to_owned()),
            features_json: Some("[]".to_owned()),
            external: Some(i64::from(external)),
            read_message: None,
            created_at: 0,
        };
        let features = features.iter().map(|feature| (*feature).to_owned()).collect();
        Self { row, target_id: target.to_owned(), allowed: None, features, unavailable: None }
    }

    pub fn closed(self) -> Self {
        Self { allowed: Some(Vec::new()), ..self }
    }

    pub fn unanswered(mut self, why: &str) -> Self {
        (self.row.type_module, self.row.type_name) = (None, None);
        self.row.read_message = Some(why.to_owned());
        Self { unavailable: Some(Unavailable::Unanswered), ..self }
    }
}
