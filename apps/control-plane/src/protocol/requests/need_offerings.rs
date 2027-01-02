//! Need offerings: registered, listed, opened to projects and deleted by the host's administrators. No Node twin.

use serde_json::json;
use telorun_deploy_protocol::shapes::{CreateNeedOffering, NeedOfferingPage, UpdateNeedOffering};
use telorun_deploy_protocol::ProblemCode;

use crate::error::Failure;
use crate::identity::tokens::ids_json;
use crate::model::need_claims::refuse_holding;
use crate::model::need_offerings::{
    offerings_where, refuse_held, register, registrable, Offering, Unregistrable,
};
use crate::model::publication::publish_environment;
use crate::model::targets::check_projects;
use crate::protocol::handlers::{Answer, Call};
use crate::protocol::refusal::Refusal;
use crate::store::Tx;
use crate::values;

async fn standing(tx: &Tx<'_>, id: &str) -> Result<Option<Offering>, Failure> {
    Ok(offerings_where(tx, "WHERE id = ?", values![id]).await?.pop())
}

async fn named(tx: &Tx<'_>, call: &Call<'_>) -> Result<Offering, Failure> {
    let offering = standing(tx, call.parameter("offering")?).await?;
    offering.ok_or_else(|| Refusal::new(ProblemCode::NotFound).into())
}

async fn answer(tx: &Tx<'_>, id: &str) -> Result<Answer, Failure> {
    let offering = standing(tx, id).await?;
    Answer::of(&offering.ok_or_else(|| Failure::internal("an offering is gone while it is answered"))?.view())
}

pub async fn list(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    let (mut rest, mut values) = (String::new(), values![]);
    if let Some((at, id)) = call.page.after_pair() {
        rest.push_str("WHERE created_at > ? OR (created_at = ? AND id > ?) ");
        values.extend(values![at, at, id]);
    }
    rest.push_str("ORDER BY created_at, id LIMIT ?");
    values.push(call.page.asked().into());
    let mut offerings = offerings_where(tx, &rest, values).await?;
    let next_cursor =
        call.page.cut(&mut offerings, |one| vec![one.row.created_at.into(), one.row.id.as_str().into()]);
    Answer::of(&NeedOfferingPage { items: offerings.iter().map(Offering::view).collect(), next_cursor })
}

pub async fn get(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    Answer::of(&named(tx, call).await?.view())
}

pub async fn create(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    let CreateNeedOffering { name, environment_id, allowed_project_ids } = call.body()?;
    let allowed = allowed_project_ids.flatten();
    check_projects(tx, allowed.as_deref(), "/body/allowedProjectIds").await?;
    let environment = match registrable(tx, &name, &environment_id).await? {
        Ok(environment) => environment,
        Err(why) => return Err(refused(tx, &name, &environment_id, why).await?),
    };
    let row = register(tx, call.host, name, &environment, allowed.as_deref()).await?;
    let metadata = json!({ "name": row.name, "environmentId": environment.id, "allowedProjectIds": allowed });
    call.audited(tx, "need_offering.created", ("need_offering", &row.id), metadata).await?;
    Ok(answer(tx, &row.id).await?.created(row.id))
}

/// Why an environment is not registered, as the request is told it.
async fn refused(tx: &Tx<'_>, name: &str, environment: &str, why: Unregistrable) -> Result<Failure, Failure> {
    let unfit = |message: &str| Failure::from(Refusal::unprocessable("/body/environmentId", message));
    Ok(match why {
        Unregistrable::NoEnvironment => unfit("is no app in a stage"),
        Unregistrable::NeverHealthy => unfit("runs no healthy version yet"),
        Unregistrable::NoPort => unfit("runs a version that does not declare exactly one telo.run/provisioner+http port"),
        Unregistrable::Draining => unfit("is on a target that is being drained: an offering's app stays where it is"),
        Unregistrable::Held => refuse_held(tx, "id", environment, "The app in this stage holds the need offering")
            .await
            .err()
            .ok_or_else(|| Failure::internal("an environment holds an offering and does not"))?,
        Unregistrable::NameTaken => {
            let detail = format!("The host has a need offering {name}.");
            Refusal::new(ProblemCode::SlugTaken).detail(detail).into()
        }
    })
}

pub async fn again(tx: &Tx<'_>, _: &Call<'_>, id: &str) -> Result<Option<Answer>, Failure> {
    standing(tx, id).await?.map(|offering| Answer::of(&offering.view())).transpose()
}

pub async fn update(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    let offering = named(tx, call).await?.row;
    let UpdateNeedOffering { allowed_project_ids: allowed } = call.body()?;
    check_projects(tx, allowed.as_deref(), "/body/allowedProjectIds").await?;
    let json = ids_json(allowed.as_deref())?;
    if json != offering.allowed_project_ids_json {
        let sql = "UPDATE need_offerings SET allowed_project_ids_json = ? WHERE id = ?";
        tx.run(sql, values![&json, &offering.id]).await?;
        let metadata = json!({ "name": offering.name, "allowedProjectIds": allowed });
        call.audited(tx, "need_offering.updated", ("need_offering", &offering.id), metadata).await?;
    }
    answer(tx, &offering.id).await
}

pub async fn delete(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    let offering = named(tx, call).await?.row;
    refuse_holding(tx, &offering).await?;
    tx.run("DELETE FROM need_offerings WHERE id = ?", values![&offering.id]).await?;
    publish_environment(tx, &call.host.keys, &offering.environment_id).await?;
    let metadata = json!({ "name": offering.name, "environmentId": offering.environment_id });
    call.audited(tx, "need_offering.deleted", ("need_offering", &offering.id), metadata).await?;
    Ok(Answer::none())
}
