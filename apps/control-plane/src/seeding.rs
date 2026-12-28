//! Seeding a need offering: the app, the environment and the one deployment of its provisioner, then the offering once
//! that environment is healthy. What it decides it decides from the store alone, one transaction a step, so a step cut
//! off leaves nothing and another replica takes it again. No Node twin.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use telorun_deploy_protocol::shapes::{
    AppSourceChoice, DeploymentStatus, OciSourceChoice, OciVersion, Trigger, Version,
};

use crate::bounds::{MAINTENANCE_LEASE, SEED_SOURCE_ASKED_EVERY};
use crate::error::Failure;
use crate::host::Host;
use crate::identity::audit::{audit, Audited};
use crate::identity::caller::{system, Origin};
use crate::mirror::registry::{manifest, Named};
use crate::mirror::MirrorFailure;
use crate::model::apps::{create_app, live_apps, source_of, NewApp};
use crate::model::deployments::{record_deployment, NewDeployment, ValuesOf};
use crate::model::environments::environments_where;
use crate::model::need_offerings::{name_taken, offering_on, register, registrable, Unregistrable};
use crate::model::placements::{any_target_by_id, imply_target, takes, Implied};
use crate::model::projects::{bump_project, insert_project, project_by_id};
use crate::model::rows::{AppRow, DeploymentRow, EnvironmentRow, ProjectRow, StageRow, TargetRow};
use crate::model::seeded_offerings::{SeedSource, SeededOfferingRow};
use crate::model::slugs::slug_of;
use crate::model::stages::{append_stage, NewStage};
use crate::model::telo_releases::telo_releases;
use crate::model::values::{bump_revision, save_variable, variable_field, variable_fingerprint, VariableRow};
use crate::protocol::requests::deployments::KERNELS;
use crate::store::leases::{claim, guard, release, renew, Lease};
use crate::store::records::{by_id, select, select_one};
use crate::store::Tx;
use crate::{in_read, in_write, values};

const LEASE: &str = "seeding";
const DOCS: &str = "https://github.com/telorun/platform/blob/main/docs/need-offerings.md";
/// The project made where a store has none.
const PROJECT: &str = "default";
/// The stage made where the project never had one.
const STAGE: &str = "Production";
/// The longest name an app is given.
const APP_NAME_CHARACTERS: usize = 100;

/// Takes every offering still to be seeded one step further; nothing when another replica does.
pub async fn tend(host: &Host, holder: &str) -> Result<(), Failure> {
    let store = &host.store;
    let due: Vec<SeededOfferingRow> = in_read!(store, tx => select(&tx, "WHERE done = 0 ORDER BY name", values![]).await)?;
    if due.is_empty() {
        return Ok(());
    }
    let Some(lease) = claim(store, LEASE, holder, MAINTENANCE_LEASE).await? else { return Ok(()) };
    for record in due {
        renew(store, &lease, MAINTENANCE_LEASE).await?;
        let done = match record.environment_id {
            None => seed(host, &lease, &record).await,
            Some(_) => offer(host, &lease, &record.name).await,
        };
        match done {
            Err(Failure::LeaseLost(name)) => return Err(Failure::LeaseLost(name)),
            Err(failure) => tracing::error!(offering = record.name, error = %failure, "an offering could not be seeded"),
            Ok(()) => {}
        }
    }
    release(store, &lease).await
}

async fn current(tx: &Tx<'_>, name: &str) -> Result<Option<SeededOfferingRow>, Failure> {
    select_one(tx, "WHERE name = ? AND done = 0", values![name]).await
}

async fn end(tx: &Tx<'_>, host: &Host, name: &str) -> Result<(), Failure> {
    tx.run("UPDATE seeded_offerings SET done = 1 WHERE name = ?", values![name]).await?;
    host.faults.reached("seeding.ended")
}

fn warn_refused(name: &str, reason: &str) {
    tracing::warn!("The offering {name} is not seeded: {reason}. To make it by hand: {DOCS}#by-hand");
}

/// The newest final release there is to run on.
async fn newest_final(tx: &Tx<'_>) -> Result<Option<String>, Failure> {
    Ok(telo_releases(tx).await?.into_iter().map(|row| row.version).find(|version| !version.contains('-')))
}

/// Once a target is enrolled, a final release is known and the source can be read: what of it is made.
async fn seed(host: &Host, lease: &Lease, record: &SeededOfferingRow) -> Result<(), Failure> {
    let store = &host.store;
    let source = SeedSource::parse(&record.source)
        .ok_or_else(|| Failure::internal(format!("{:?} is no source of a seeded offering", record.source)))?;
    let ready = in_read!(store, tx => {
        let enrolled = "SELECT 1 AS found FROM targets WHERE facts_json IS NOT NULL AND deleted_at IS NULL";
        Ok(tx.exists(enrolled, values![]).await? && newest_final(&tx).await?.is_some())
    })?;
    if !ready {
        return Ok(());
    }
    let asked = in_write!(store, tx => {
        guard(&tx, lease).await?;
        let sql = "UPDATE seeded_offerings SET asked_at = ? WHERE name = ? AND (asked_at IS NULL OR asked_at <= ?)";
        tx.run(sql, values![tx.now, &record.name, tx.now - SEED_SOURCE_ASKED_EVERY]).await
    })?;
    if asked == 0 {
        return Ok(());
    }
    let (registry, repository) = source.registry_and_path();
    match manifest(host, &Named { registry, repository }, &source.version).await {
        Ok(_) => {}
        Err(MirrorFailure::Failure(failure)) => return Err(failure),
        // The registry answered that there is no such thing for us: waiting does not change that.
        Err(MirrorFailure::Missing(why)) => {
            let told = in_write!(store, tx => {
                guard(&tx, lease).await?;
                let sql = "UPDATE seeded_offerings SET refusal_told = 1 WHERE name = ? AND refusal_told = 0";
                tx.run(sql, values![&record.name]).await
            })?;
            if told > 0 {
                tracing::warn!(
                    "The offering {} waits: {why}. Correct its source in TELO_CONTROL_PLANE_SEED_OFFERINGS",
                    record.name
                );
            }
            return Ok(());
        }
        Err(failure) => {
            let why = failure.detail();
            tracing::debug!(offering = record.name, why, "the source of an offering to seed cannot be read yet");
            return Ok(());
        }
    }
    renew(store, lease, MAINTENANCE_LEASE).await?;
    let refused = in_write!(store, tx => {
        guard(&tx, lease).await?;
        deploy(&tx, host, &record.name, &source).await
    })?;
    if let Some(reason) = refused {
        warn_refused(&record.name, &reason);
    }
    Ok(())
}

/// Where the provisioner goes: the project there is or one to make, and its default stage or one to make.
enum Place {
    Stage(ProjectRow, StageRow, TargetRow),
    NewStage(Option<ProjectRow>, TargetRow),
}

impl Place {
    fn project(&self) -> Option<&ProjectRow> {
        match self {
            Self::Stage(project, ..) => Some(project),
            Self::NewStage(project, _) => project.as_ref(),
        }
    }
}

/// The place for the provisioner, or why there is none.
async fn place(tx: &Tx<'_>) -> Result<Result<Place, String>, Failure> {
    let mut projects: Vec<ProjectRow> = select(tx, "ORDER BY id LIMIT 2", values![]).await?;
    if projects.len() > 1 {
        return Ok(Err("this control plane has several projects".to_owned()));
    }
    let project = projects.pop();
    if let Some(project) = &project {
        if let Some(default) = &project.default_stage_id {
            let stage: Option<StageRow> = by_id(tx, default).await?;
            let stage = stage.ok_or_else(|| Failure::internal("a project's default stage is not there"))?;
            let target = any_target_by_id(tx, &stage.target_id).await?;
            let target = target.ok_or_else(|| Failure::internal("a stage's target is not there"))?;
            if target.deleted_at.is_some() || !takes(&target, Some(&project.id))? {
                let reason = format!("the target {} does not take the project {}", target.name, project.slug);
                return Ok(Err(reason));
            }
            return Ok(Ok(Place::Stage(project.clone(), stage, target)));
        }
        if project.had_stage {
            return Ok(Err(format!("the project {} has no default stage", project.slug)));
        }
    }
    let implied = imply_target(tx, project.as_ref().map(|project| project.id.as_str())).await?;
    let slug = project.as_ref().map(|project| project.slug.clone());
    Ok(match implied {
        Implied::Target(target) => Ok(Place::NewStage(project, target)),
        Implied::DefaultRefuses(Some(target)) => Err(match slug {
            Some(slug) => format!("the target {} does not take the project {slug}", target.name),
            None => format!("the target {} takes no new project", target.name),
        }),
        Implied::Several => Err("several targets take it and none is the default placement".to_owned()),
        Implied::DefaultRefuses(None) | Implied::None => Err(match slug {
            Some(slug) => format!("no target takes the project {slug}"),
            None => "no target takes a new project".to_owned(),
        }),
    })
}

/// Why an app of the project stands where the provisioner's would.
fn standing(apps: &[AppRow], project: &str, repository: &str, slug: &str) -> Option<String> {
    if apps.iter().any(|app| app.source_ref.as_deref() == Some(repository)) {
        return Some(format!("the project {project} has an app of {repository}"));
    }
    apps.iter().any(|app| app.slug == slug).then(|| format!("the project {project} has an app {slug}"))
}

async fn audited(
    tx: &Tx<'_>,
    action: &'static str,
    target: (&'static str, &str),
    project: Option<&str>,
    metadata: Value,
) -> Result<(), Failure> {
    let actor = system();
    let entry = Audited { actor: &actor, action, target: Some(target), project, metadata };
    audit(tx, entry, &Origin::default()).await
}

/// Makes the app, its environment and the one deployment; or ends the record, answering why.
async fn deploy(tx: &Tx<'_>, host: &Host, name: &str, source: &SeedSource) -> Result<Option<String>, Failure> {
    // One whose source was corrected meanwhile is read again first.
    let unmade = |record: &SeededOfferingRow| {
        record.environment_id.is_none() && SeedSource::parse(&record.source).as_ref() == Some(source)
    };
    let Some(record) = current(tx, name).await?.filter(unmade) else {
        return Ok(None);
    };
    let Some(telo) = newest_final(tx).await? else { return Ok(None) };
    let last = source.repository.rsplit('/').next().unwrap_or_default();
    let app_name: String = last.chars().take(APP_NAME_CHARACTERS).collect();
    let slug = slug_of(last, "app");
    let place = match name_taken(tx, name).await? {
        true => Err(format!("there is a need offering {name} already")),
        false => place(tx).await?,
    };
    let place = match place {
        Ok(place) => match place.project() {
            Some(project) => {
                let apps = live_apps(tx, &project.id).await?;
                standing(&apps, &project.slug, &source.repository, &slug).map_or(Ok(place), Err)
            }
            None => Ok(place),
        },
        refused => refused,
    };
    let (project, stage, target) = match place {
        Err(reason) => {
            end(tx, host, name).await?;
            return Ok(Some(reason));
        }
        Ok(Place::Stage(project, stage, target)) => (project, stage, target),
        Ok(Place::NewStage(project, target)) => {
            let made = project.is_none();
            let project = match project {
                Some(project) => project,
                None => insert_project(tx, PROJECT.to_owned(), slug_of(PROJECT, "project")).await?,
            };
            let new = NewStage { name: STAGE, slug: slug_of(STAGE, "stage"), target: &target, protected: false };
            let stage = append_stage(tx, &host.keys, &project, new).await?;
            if made {
                let metadata = json!({ "name": project.name, "slug": project.slug });
                audited(tx, "project.created", ("project", &project.id), Some(&project.id), metadata).await?;
            } else {
                bump_project(tx, &project.id).await?;
                let metadata = json!({
                    "name": stage.name, "slug": stage.slug, "protected": stage.protected, "targetId": stage.target_id,
                });
                audited(tx, "stage.created", ("stage", &stage.id), Some(&project.id), metadata).await?;
            }
            (project_by_id(tx, &project.id).await?, stage, target)
        }
    };
    let choice = AppSourceChoice::Oci(OciSourceChoice { r#ref: source.repository.clone() });
    let new = NewApp {
        name: app_name,
        slug,
        source: source_of(choice)?,
        missing_paths: Vec::new(),
        accept_source: false,
    };
    let app = create_app(tx, &host.keys, &project, new).await?;
    let metadata = json!({ "name": app.name, "slug": app.slug });
    audited(tx, "app.created", ("app", &app.id), Some(&project.id), metadata).await?;
    let environment = environments_where(tx, "WHERE app_id = ? AND stage_id = ?", values![&app.id, &stage.id])
        .await?
        .pop()
        .ok_or_else(|| {
            Failure::internal(format!("the target {} took no environment of the app {}", target.name, app.slug))
        })?;
    let environment = set_variables(tx, host, environment, &record).await?;
    let version = Version::Oci(OciVersion {
        r#ref: source.repository.clone(),
        version: source.version.clone(),
        digest: None,
        integrity: Some(source.integrity.clone()),
    });
    let metadata = json!({
        "environmentId": environment.id, "trigger": Trigger::Deploy.as_str(), "version": version, "telo": telo,
    });
    let by = system();
    let new = NewDeployment {
        trigger: Trigger::Deploy,
        version,
        telo,
        kernel: KERNELS[0].to_owned(),
        runtime_json: None,
        provenance: None,
        origin: None,
        source_deployment_id: None,
        values: ValuesOf::Now,
        created_by: &by,
    };
    let deployment = record_deployment(tx, &host.keys, &environment, new).await?;
    audited(tx, "deployment.created", ("deployment", &deployment.id), Some(&project.id), metadata).await?;
    let sql = "UPDATE seeded_offerings SET environment_id = ?, deployment_id = ? WHERE name = ?";
    tx.run(sql, values![&environment.id, &deployment.id, name]).await?;
    host.faults.reached("seeding.deployed")?;
    Ok(None)
}

/// Saves the variables the record gives the environment, answering the environment as it is then.
async fn set_variables(
    tx: &Tx<'_>,
    host: &Host,
    environment: EnvironmentRow,
    record: &SeededOfferingRow,
) -> Result<EnvironmentRow, Failure> {
    let variables: BTreeMap<String, String> = serde_json::from_str(&record.variables_json)?;
    if variables.is_empty() {
        return Ok(environment);
    }
    let key = host.keys.open(tx, &environment.data_key_id).await?;
    let by = serde_json::to_string(&system())?;
    for (name, value) in &variables {
        let row = VariableRow {
            environment_id: environment.id.clone(),
            name: name.clone(),
            secret: false,
            sealed_value: key.seal(value, &variable_field(&environment.id, name))?,
            fingerprint: variable_fingerprint(&key, name, false, value),
            bytes: (name.len() + value.len()) as i64,
            updated_at: tx.now,
            updated_by_json: by.clone(),
        };
        save_variable(tx, &row).await?;
    }
    let revision = bump_revision(tx, &environment).await?;
    let set: Vec<&String> = variables.keys().collect();
    let metadata = json!({ "revision": revision, "set": set, "unset": [], "eraseRecorded": [] });
    let project = Some(environment.project_id.as_str());
    audited(tx, "variables.written", ("environment", &environment.id), project, metadata).await?;
    Ok(EnvironmentRow { values_revision: revision, ..environment })
}

/// What a step after the deployment says, once it is committed.
enum Said {
    Refused(String),
    Failed { deployment: String, app: String },
}

/// Makes the offering once the environment is healthy.
async fn offer(host: &Host, lease: &Lease, name: &str) -> Result<(), Failure> {
    let said = in_write!(&host.store, tx => {
        guard(&tx, lease).await?;
        offered(&tx, host, name).await
    })?;
    match said {
        Some(Said::Refused(reason)) => warn_refused(name, &reason),
        Some(Said::Failed { deployment, app }) => tracing::warn!(
            "The offering {name} waits: deployment {deployment} of the app {app} failed. To deploy it again: \
             {DOCS}#deploying-a-seeded-provisioner-again"
        ),
        None => {}
    }
    Ok(())
}

async fn offered(tx: &Tx<'_>, host: &Host, name: &str) -> Result<Option<Said>, Failure> {
    let Some(record) = current(tx, name).await? else { return Ok(None) };
    let Some(made) = &record.environment_id else { return Ok(None) };
    let environment: Option<EnvironmentRow> = by_id(tx, made).await?;
    // A deleted app takes its environments with it.
    let Some(environment) = environment.filter(|environment| environment.deleted_at.is_none()) else {
        end(tx, host, name).await?;
        return Ok(None);
    };
    let app: Option<AppRow> = by_id(tx, &environment.app_id).await?;
    let app = app.ok_or_else(|| Failure::internal("an environment's app is not there"))?.slug;
    if environment.current_deployment_id.is_none() {
        let deployment: Option<DeploymentRow> = match &record.deployment_id {
            Some(id) => by_id(tx, id).await?,
            None => None,
        };
        let failed = deployment.filter(|row| row.status == DeploymentStatus::Failed.as_str());
        let Some(failed) = failed.filter(|_| !record.failure_told) else { return Ok(None) };
        tx.run("UPDATE seeded_offerings SET failure_told = 1 WHERE name = ?", values![name]).await?;
        host.faults.reached("seeding.told")?;
        return Ok(Some(Said::Failed { deployment: failed.id, app }));
    }
    let reason = match registrable(tx, name, &environment.id).await? {
        Ok(environment) => {
            let allowed = [environment.project_id.clone()];
            let row = register(tx, host, name.to_owned(), &environment, Some(&allowed)).await?;
            let metadata =
                json!({ "name": row.name, "environmentId": environment.id, "allowedProjectIds": allowed });
            audited(tx, "need_offering.created", ("need_offering", &row.id), None, metadata).await?;
            end(tx, host, name).await?;
            host.faults.reached("seeding.offered")?;
            return Ok(None);
        }
        // Passing: looked at again.
        Err(Unregistrable::NoEnvironment | Unregistrable::NeverHealthy | Unregistrable::Draining) => return Ok(None),
        Err(Unregistrable::NoPort) => {
            Some(format!("the app {app} declares no single telo.run/provisioner+http port"))
        }
        // Registered by hand under this name already: nothing is left to do.
        Err(Unregistrable::Held) => offering_on(tx, &environment.id)
            .await?
            .filter(|held| held.name != name)
            .map(|held| format!("the environment of the app {app} holds the need offering {}", held.name)),
        Err(Unregistrable::NameTaken) => Some(format!("there is a need offering {name} already")),
    };
    end(tx, host, name).await?;
    Ok(reason.map(Said::Refused))
}
