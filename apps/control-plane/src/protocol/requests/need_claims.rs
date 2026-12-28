//! Need claims: listed, and the detached ones deleted. No Node twin.

use serde_json::json;
use telorun_deploy_protocol::shapes::{NeedClaimPage, NeedClaimState};
use telorun_deploy_protocol::ProblemCode;

use crate::error::Failure;
use crate::model::need_claims::{
    awaits_machine, claim_named, claim_views, delete_claim, wanted_by_deployment, NeedClaimRow,
};
use crate::protocol::handlers::{Answer, Call};
use crate::protocol::refusal::Refusal;
use crate::store::records::select;
use crate::store::Tx;
use crate::values;

async fn page(tx: &Tx<'_>, call: &Call<'_>, column: &'static str, of: &str) -> Result<Answer, Failure> {
    let (mut rest, mut values) = (format!("WHERE {column} = ?"), values![of]);
    if let Some(after) = call.page.after_text() {
        rest.push_str(" AND id > ?");
        values.push(after.into());
    }
    rest.push_str(" ORDER BY id LIMIT ?");
    values.push(call.page.asked().into());
    let mut rows: Vec<NeedClaimRow> = select(tx, &rest, values).await?;
    let next_cursor = call.page.cut(&mut rows, |row| vec![row.id.as_str().into()]);
    Answer::of(&NeedClaimPage { items: claim_views(tx, &rows).await?, next_cursor })
}

pub async fn list(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    page(tx, call, "environment_id", &call.scope.environment()?.id).await
}

pub async fn list_of_project(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    page(tx, call, "project_id", &call.scope.project()?.id).await
}

/// One being deleted already is answered as it stands.
pub async fn delete(tx: &Tx<'_>, call: &Call<'_>) -> Result<Answer, Failure> {
    let environment = call.scope.environment()?;
    let claim = claim_named(tx, &environment.id, call.parameter("claim")?).await?;
    let mut claim = claim.ok_or_else(|| Refusal::new(ProblemCode::NotFound))?;
    if !claim.is(NeedClaimState::Deleting) {
        let attached = |detail: String| Failure::from(Refusal::new(ProblemCode::NeedClaimAttached).detail(detail));
        if let Some(need) = &claim.need {
            return Err(attached(format!("The claim is attached to the need {need}.")));
        }
        if let Some(need) = wanted_by_deployment(tx, &claim).await? {
            return Err(attached(format!("A deployment on its way uses the claim for the need {need}.")));
        }
        // A target with no agent has no machine left to hear from: deleting here is the admin's word for it.
        let agent = "SELECT 1 AS found FROM agents WHERE target_id = ?";
        if awaits_machine(tx, &environment.id).await? && tx.exists(agent, values![&environment.target_id]).await? {
            let detail = "The environment's machine has not yet said what it runs since the restore. Where that \
                          machine is gone for good, revoke its target's agent.";
            return Err(attached(detail.to_owned()));
        }
        delete_claim(tx, &claim).await?;
        let metadata = json!({ "environmentId": environment.id, "need": claim.detached_from });
        call.audited(tx, "need_claim.deleted", ("need_claim", &claim.id), metadata).await?;
        // Answered as it was asked for, also where nobody has to be asked and it is gone already.
        claim.state = NeedClaimState::Deleting.as_str().to_owned();
        claim.message = None;
        claim.deletes_at = Some(tx.now);
    }
    Answer::of(&claim_views(tx, std::slice::from_ref(&claim)).await?.pop())
}
