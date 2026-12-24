//! Accounts of people: the owner a sign-in code signs in as, those `users add` made, and those made at a
//! provider's sign-in, by a trust or by registration. No Node twin.

use serde_json::{json, Map, Value};
use telorun_deploy_protocol::shapes::{Principal, PrincipalType, Role};
use telorun_deploy_protocol::TokenKind;

use super::audit::{audit, Audited};
use super::caller::{system, Origin};
use super::refresh_grants::revoke_account_grants;
use super::tokens::{ids_json, ids_of, issue_secret, role_of, Grant, TokenHost};
use super::providers::flow::{shown_name, Facts, Identity};
use super::providers::registration::{linkable_email, linkable_email_of_claims, met};
use super::providers::{provider_by_issuer, Provider, Registration};
use super::trusts::{judged_trusts, matching_trust, trust_grant};
use crate::bounds::{EMAIL_BYTES, INVITE_LIFE, REFRESH_ABSOLUTE, REFRESH_ADMITTED};
use crate::error::Failure;
use crate::random::new_own_id;
use crate::record;
use crate::store::records::{by_id, insert, select, select_one};
use crate::store::Tx;
use crate::values;

pub const OWNER: &str = "owner";
pub const PASSWORD: &str = "password";
pub const FEDERATED: &str = "federated";

record! {
    pub struct AccountRow of "accounts" {
        id: String,
        kind: String,
        email: Option<String>,
        role: String,
        project_ids_json: Option<String>,
        stage_ids_json: Option<String>,
        password_sealed: Option<Vec<u8>>,
        password_salt: Option<Vec<u8>>,
        password_iterations: Option<i64>,
        password_set_at: Option<i64>,
        issuer: Option<String>,
        subject: Option<String>,
        claims_json: Option<String>,
        failed_sign_ins: i64,
        sign_in_wait_until: Option<i64>,
        failed_user_codes: i64,
        user_code_wait_until: Option<i64>,
        created_at: i64,
        last_sign_in_at: Option<i64>,
        /// The issuer of the provider it was made through.
        provider_issuer: Option<String>,
        /// What that provider said of the person at their last sign-in.
        facts_json: Option<String>,
        registered_at: Option<i64>,
        blocked_at: Option<i64>,
        terms_version: Option<String>,
        terms_accepted_at: Option<i64>,
        last_used_at: Option<i64>,
    }
}

impl AccountRow {
    fn new(id: String, kind: &str, role: Role, now: i64) -> Self {
        Self {
            id,
            kind: kind.to_owned(),
            email: None,
            role: role.as_str().to_owned(),
            project_ids_json: None,
            stage_ids_json: None,
            password_sealed: None,
            password_salt: None,
            password_iterations: None,
            password_set_at: None,
            issuer: None,
            subject: None,
            claims_json: None,
            failed_sign_ins: 0,
            sign_in_wait_until: None,
            failed_user_codes: 0,
            user_code_wait_until: None,
            created_at: now,
            last_sign_in_at: None,
            provider_issuer: None,
            facts_json: None,
            registered_at: None,
            blocked_at: None,
            terms_version: None,
            terms_accepted_at: None,
            last_used_at: None,
        }
    }

    /// What it is called: its email, the owner, or whom the identity provider named.
    pub fn name(&self) -> String {
        match (&self.email, self.kind.as_str()) {
            (Some(email), _) => email.clone(),
            (None, OWNER) => OWNER.to_owned(),
            (None, _) => self.subject.clone().unwrap_or_default(),
        }
    }

    pub fn principal(&self) -> Principal {
        Principal { r#type: PrincipalType::User, id: self.id.clone(), name: Some(self.name()) }
    }
}

/// An email as accounts are told by: trimmed and lowercase; `None` for what is no email.
pub fn normalized_email(text: &str) -> Option<String> {
    let email = text.trim().to_lowercase();
    let (local, domain) = email.split_once('@')?;
    let fits = !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains('@')
        && email.len() <= EMAIL_BYTES
        && !email.chars().any(|letter| letter.is_whitespace() || letter.is_control());
    fits.then_some(email)
}

pub async fn account_by_email(tx: &Tx<'_>, email: &str) -> Result<Option<AccountRow>, Failure> {
    select_one(tx, "WHERE email = ?", values![email]).await
}

pub async fn account_by_id(tx: &Tx<'_>, id: &str) -> Result<Option<AccountRow>, Failure> {
    by_id(tx, id).await
}

/// What an account may do, and how long a sign-in of it lasts while that is what admits it.
pub struct Admitted {
    pub grant: Grant,
    pub lasts: i64,
}

/// The provider an account was made through: the issuer it names, else the one it is bound to.
pub async fn provider_of(tx: &Tx<'_>, account: &AccountRow) -> Result<Option<Provider>, Failure> {
    match account.provider_issuer.as_deref().or(account.issuer.as_deref()) {
        Some(issuer) => provider_by_issuer(tx, issuer).await,
        None => Ok(None),
    }
}

/// The name of the provider an account was made through, else its issuer.
pub async fn provider_name_of(tx: &Tx<'_>, account: &AccountRow) -> Result<String, Failure> {
    let issuer = account.provider_issuer.as_deref().or(account.issuer.as_deref()).unwrap_or_default();
    Ok(provider_of(tx, account).await?.map_or_else(|| issuer.to_owned(), |provider| provider.name))
}

/// Whether the address a provider's account holds is its person's: always where it kept what its provider said at its
/// last sign-in, which wrote the address only if the provider vouches for it; otherwise the ID token's claims are
/// judged by the same rule, since a release before kept any verified address.
pub async fn address_is_theirs(tx: &Tx<'_>, account: &AccountRow) -> Result<bool, Failure> {
    if account.kind != FEDERATED || account.issuer.is_none() || account.facts_json.is_some() || account.email.is_none() {
        return Ok(true);
    }
    let Some(provider) = provider_of(tx, account).await? else { return Ok(false) };
    let claims: Map<String, Value> = account.claims_json.as_deref().map(serde_json::from_str).transpose()?.unwrap_or_default();
    Ok(linkable_email_of_claims(&provider, &claims).is_some_and(|email| Some(&email) == account.email.as_ref()))
}

/// The address `account` of `issuer` is to keep, `email` being what its provider vouches for now: `email` where nobody
/// else holds it or a federated account of the same issuer does, which the provider no longer vouches for it, and
/// nothing otherwise.
async fn kept_email(tx: &Tx<'_>, account: &str, issuer: &str, email: Option<&str>) -> Result<Option<String>, Failure> {
    let Some(email) = email else { return Ok(None) };
    match account_by_email(tx, email).await? {
        Some(holder) if holder.id != account => {
            if holder.kind != FEDERATED || holder.issuer.as_deref() != Some(issuer) {
                return Ok(None);
            }
            tx.run("UPDATE accounts SET email = NULL WHERE id = ?", values![&holder.id]).await?;
        }
        _ => {}
    }
    Ok(Some(email.to_owned()))
}

/// What an account may do now, the first of these that applies: its own grant (the owner's and a `users add`
/// account's), the grant of a trust that matches it, its provider's registration grant where it registered and still
/// meets the restrictions as they are now; `None` for none. A blocked account is refused before all of them.
pub async fn admission_of(tx: &Tx<'_>, account: &AccountRow) -> Result<Option<Admitted>, Failure> {
    if account.blocked_at.is_some() {
        return Ok(None);
    }
    if account.kind != FEDERATED {
        let grant = match account.kind.as_str() {
            OWNER => Grant { role: Role::Admin, projects: None, stages: None },
            _ => Grant {
                role: role_of(&account.role)?,
                projects: ids_of(account.project_ids_json.as_deref())?,
                stages: ids_of(account.stage_ids_json.as_deref())?,
            },
        };
        return Ok(Some(Admitted { grant, lasts: REFRESH_ABSOLUTE }));
    }
    let (Some(issuer), Some(claims)) = (&account.issuer, &account.claims_json) else { return Ok(None) };
    let claims: Map<String, Value> = serde_json::from_str(claims)?;
    if let Some(trust) = matching_trust(tx, issuer, &claims).await? {
        return Ok(Some(Admitted { grant: trust_grant(&trust)?, lasts: REFRESH_ADMITTED }));
    }
    if account.registered_at.is_none() {
        return Ok(None);
    }
    let Some(provider) = provider_of(tx, account).await? else { return Ok(None) };
    let facts: Facts = account.facts_json.as_deref().map(serde_json::from_str).transpose()?.unwrap_or_default();
    if let Err(reason) = met(&provider.restrictions, &facts) {
        tracing::info!(provider = %provider.name, account = %account.id, reason, "an account no longer meets a restriction");
        return Ok(None);
    }
    let lasts = if provider.restrictions.is_empty() { REFRESH_ABSOLUTE } else { REFRESH_ADMITTED };
    Ok(Some(Admitted { grant: provider.grant, lasts }))
}

/// What an account may do now, whatever a sign-in's age.
pub async fn grant_of(tx: &Tx<'_>, account: &AccountRow) -> Result<Option<Grant>, Failure> {
    Ok(admission_of(tx, account).await?.map(|admitted| admitted.grant))
}

/// Whether anyone may sign in with a password: an account `users add` made, whose link may still be unused. The
/// owner (made by a sign-in code) and a federated account have none.
pub async fn password_sign_in_exists(tx: &Tx<'_>) -> Result<bool, Failure> {
    tx.exists("SELECT 1 FROM accounts WHERE kind = ?", values![PASSWORD]).await
}

/// The owner, made by the first transaction that asks: replicas agree on one.
pub async fn owner(tx: &Tx<'_>) -> Result<AccountRow, Failure> {
    if let Some(owner) = select_one::<AccountRow>(tx, "WHERE kind = ?", values![OWNER]).await? {
        return Ok(owner);
    }
    let row = AccountRow::new(new_own_id("acc")?, OWNER, Role::Admin, tx.now);
    insert(tx, &row, "").await?;
    Ok(row)
}

/// What `users add` made of an address.
pub enum Added {
    /// A new account, and the provider's account it took the address from where it was shown on one.
    Made(AccountRow, Option<AccountRow>),
    /// An account made at a provider's sign-in, now one of `users add`; the provider's name.
    Converted(AccountRow, String),
}

/// A new account of `users add`, or the account a provider's sign-in made for the address, which becomes one:
/// it keeps its id, sessions and provider sign-in, has the grant given, and neither its provider's grant nor its
/// restrictions apply to it any more. `Err` naming why it is not made.
pub async fn add_account(tx: &Tx<'_>, email: &str, grant: &Grant) -> Result<Result<Added, String>, Failure> {
    let mut taken = None;
    if let Some(held) = account_by_email(tx, email).await? {
        if held.kind != FEDERATED || held.issuer.is_none() {
            return Ok(Err(format!(
                "{email} has an account already; `telo-control-plane users reset {email}` prints another set-password link"
            )));
        }
        if address_is_theirs(tx, &held).await? {
            let (projects, stages) = (ids_json(grant.projects.as_deref())?, ids_json(grant.stages.as_deref())?);
            let sql = "UPDATE accounts SET kind = ?, role = ?, project_ids_json = ?, stage_ids_json = ?, \
                       registered_at = NULL WHERE id = ?";
            tx.run(sql, values![PASSWORD, grant.role.as_str(), &projects, &stages, &held.id]).await?;
            let mut account = held;
            account.kind = PASSWORD.to_owned();
            account.role = grant.role.as_str().to_owned();
            (account.project_ids_json, account.stage_ids_json, account.registered_at) = (projects, stages, None);
            audited(tx, "account.updated", &account, json!({ "role": account.role })).await?;
            let provider = provider_of(tx, &account).await?;
            let named = provider.map_or_else(|| account.issuer.clone().unwrap_or_default(), |provider| provider.name);
            return Ok(Ok(Added::Converted(account, named)));
        }
        // A provider's account that never had the address vouched for: it is another person's, and loses it.
        tx.run("UPDATE accounts SET email = NULL WHERE id = ?", values![&held.id]).await?;
        taken = Some(held);
    }
    let mut row = AccountRow::new(new_own_id("acc")?, PASSWORD, grant.role, tx.now);
    row.email = Some(email.to_owned());
    row.project_ids_json = ids_json(grant.projects.as_deref())?;
    row.stage_ids_json = ids_json(grant.stages.as_deref())?;
    insert(tx, &row, "").await?;
    audited(tx, "account.created", &row, json!({ "role": row.role })).await?;
    Ok(Ok(Added::Made(row, taken)))
}

/// A single-use set-password link's token, good for `INVITE_LIFE`; any link before it no longer works.
pub async fn invite(tx: &Tx<'_>, host: &TokenHost, account: &AccountRow) -> Result<(String, i64), Failure> {
    tx.run("DELETE FROM account_invites WHERE account_id = ?", values![&account.id]).await?;
    let secret = issue_secret(tx, TokenKind::Invite, host).await?;
    let expires_at = tx.now + INVITE_LIFE;
    let sql = "INSERT INTO account_invites (secret_hash, account_id, created_at, expires_at) VALUES (?, ?, ?, ?)";
    tx.run(sql, values![&secret.hash, &account.id, tx.now, expires_at]).await?;
    audited(tx, "account.invited", account, json!({})).await?;
    Ok((secret.token, expires_at))
}

/// The account a link is for, while it is unused and young; it is used by the write that sets the password.
pub async fn invited(tx: &Tx<'_>, secret_hash: &str) -> Result<Option<AccountRow>, Failure> {
    let row = tx
        .get(
            "SELECT account_id FROM account_invites WHERE secret_hash = ? AND used_at IS NULL AND expires_at > ?",
            values![secret_hash, tx.now],
        )
        .await?;
    let Some(mut row) = row else { return Ok(None) };
    account_by_id(tx, &row.take::<String>("account_id")?).await
}

/// Uses a link: whether it was still unused and young.
pub async fn use_invite(tx: &Tx<'_>, secret_hash: &str) -> Result<bool, Failure> {
    let sql = "UPDATE account_invites SET used_at = ? WHERE secret_hash = ? AND used_at IS NULL AND expires_at > ?";
    Ok(tx.run(sql, values![tx.now, secret_hash, tx.now]).await? == 1)
}

/// Removes an account, the sign-ins it holds with it. Sessions and shares it owns are deleted first. `reason` is
/// what the audit entry says of why, where it was not asked for.
pub async fn remove_account(tx: &Tx<'_>, account: &AccountRow, reason: Option<&str>) -> Result<(), Failure> {
    revoke_account_grants(tx, &account.id).await?;
    crate::model::sessions::stop_all_of_owner(tx, &account.id).await?;
    crate::model::shares::delete_all_of_owner(tx, &account.id).await?;
    tx.run("DELETE FROM accounts WHERE id = ?", values![&account.id]).await?;
    let metadata = reason.map_or_else(|| json!({}), |reason| json!({ "reason": reason }));
    audited(tx, "account.removed", account, metadata).await
}

/// The account blocked: its sign-ins end, its shares are deleted and it is refused from then on. Its sessions that
/// run are suspended by the next sessions' tend, which holds the host an item is rendered with.
pub async fn block_account(tx: &Tx<'_>, account: &AccountRow) -> Result<(), Failure> {
    tx.run("UPDATE accounts SET blocked_at = ? WHERE id = ?", values![tx.now, &account.id]).await?;
    revoke_account_grants(tx, &account.id).await?;
    crate::model::shares::delete_all_of_owner(tx, &account.id).await?;
    audited(tx, "account.blocked", account, json!({})).await
}

/// The terms an account accepted, and when.
pub async fn accept_terms(tx: &Tx<'_>, account: &str, version: &str) -> Result<(), Failure> {
    tx.run("UPDATE accounts SET terms_version = ?, terms_accepted_at = ? WHERE id = ?", values![version, tx.now, account])
        .await?;
    Ok(())
}

pub async fn unblock_account(tx: &Tx<'_>, account: &AccountRow) -> Result<(), Failure> {
    tx.run("UPDATE accounts SET blocked_at = NULL WHERE id = ?", values![&account.id]).await?;
    audited(tx, "account.unblocked", account, json!({})).await
}

/// The accounts that registered themselves, are not blocked and were not used since `cutoff`, and own no session or
/// share: the next `limit` by id. A sign-in is a use, and so is a refresh, which `refresh_grants` keeps.
pub async fn unused_accounts(tx: &Tx<'_>, cutoff: i64, limit: i64) -> Result<Vec<AccountRow>, Failure> {
    let rest = "WHERE kind = 'federated' AND registered_at IS NOT NULL AND blocked_at IS NULL \
                AND COALESCE(last_used_at, registered_at) <= ? \
                AND NOT EXISTS (SELECT 1 FROM refresh_grants WHERE refresh_grants.account_id = accounts.id \
                                AND refresh_grants.last_used_at > ?) \
                AND NOT EXISTS (SELECT 1 FROM sessions WHERE sessions.owner_id = accounts.id) \
                AND NOT EXISTS (SELECT 1 FROM shares WHERE shares.owner_id = accounts.id) \
                ORDER BY id LIMIT ?";
    select(tx, rest, values![cutoff, cutoff, limit]).await
}

/// What an account is called: its email, the owner, or whom its provider named it with the provider's name.
pub async fn display_name(tx: &Tx<'_>, account: &AccountRow) -> Result<String, Failure> {
    if account.email.is_some() || account.kind == OWNER {
        return Ok(account.name());
    }
    let shown = match account.facts_json.as_deref().map(serde_json::from_str::<Facts>).transpose()? {
        Some(Facts { shown: Some(shown), .. }) => shown_name(&shown),
        _ => None,
    };
    let shown = shown
        .or_else(|| account.subject.as_deref().and_then(shown_name))
        .unwrap_or_else(|| account.id.clone());
    Ok(match provider_of(tx, account).await? {
        Some(provider) => format!("{shown} ({})", provider.name),
        None => shown,
    })
}

/// How an account signs in, for `users list`: its code, its password, the provider it signs in through.
pub async fn sign_in_state(tx: &Tx<'_>, account: &AccountRow) -> Result<String, Failure> {
    let provider = provider_of(tx, account).await?;
    // While its provider is configured, a password set on a provider's account signs nobody in.
    let password_set = account.password_set_at.is_some() && (account.kind != FEDERATED || provider.is_none());
    let through = match (&account.issuer, provider) {
        (Some(_), Some(provider)) => Some(provider.name),
        (Some(issuer), None) => Some(issuer.clone()),
        (None, _) => None,
    };
    let mut state = if account.kind == OWNER {
        "sign-in code".to_owned()
    } else if password_set {
        "password set".to_owned()
    } else if account.kind == FEDERATED {
        String::new()
    } else {
        let live = "SELECT 1 AS live FROM account_invites WHERE account_id = ? AND used_at IS NULL AND expires_at > ?";
        match tx.exists(live, values![&account.id, tx.now]).await? {
            true => "invited".to_owned(),
            false => "invited, link expired".to_owned(),
        }
    };
    for part in through.into_iter().chain(account.blocked_at.map(|_| "blocked".to_owned())) {
        if !state.is_empty() {
            state.push_str(", ");
        }
        state.push_str(&part);
    }
    Ok(state)
}

/// The owner first, then the others as they were made: `limit` accounts after the one `after` names (its time and
/// id), the owner being the one whose time is `None`.
pub async fn list_accounts(tx: &Tx<'_>, after: Option<(i64, &str)>, limit: i64) -> Result<Vec<AccountRow>, Failure> {
    let mut accounts = Vec::new();
    if after.is_none() {
        accounts.extend(select::<AccountRow>(tx, "WHERE kind = 'owner'", values![]).await?);
    }
    let (mut rest, mut bound) = (String::from("WHERE kind <> 'owner' "), values![]);
    if let Some((created_at, id)) = after {
        rest.push_str("AND (created_at > ? OR (created_at = ? AND id > ?)) ");
        bound.extend(values![created_at, created_at, id]);
    }
    rest.push_str("ORDER BY created_at, id LIMIT ?");
    bound.push(limit.into());
    accounts.extend(select::<AccountRow>(tx, &rest, bound).await?);
    Ok(accounts)
}

pub async fn audited(tx: &Tx<'_>, action: &'static str, account: &AccountRow, metadata: Value) -> Result<(), Failure> {
    let actor = system();
    let entry = Audited { actor: &actor, action, target: Some(("account", &account.id)), project: None, metadata };
    audit(tx, entry, &Origin::default()).await
}

/// The account an identity provider's user signs in as: the one bound to their `(iss, sub)`, else the account
/// `users add` made for an address the provider may vouch for, else a new one where a trust admits them or the
/// provider's registration is open and every restriction is met. `registered_at` is set at any sign-in made while
/// registration is open and every restriction is met, whether or not a trust also matches. A blocked account is
/// returned as it is, for the page to say so; `None` when nobody of this control plane is them, the reason in the log.
pub async fn federated_account(
    tx: &Tx<'_>,
    provider: &Provider,
    identity: &Identity,
) -> Result<Option<AccountRow>, Failure> {
    let (issuer, subject) = (identity.issuer.as_str(), identity.subject.as_str());
    let claims_json = serde_json::to_string(&identity.claims)?;
    let facts_json = serde_json::to_string(&identity.facts)?;
    let registers = match (provider.registration, met(&provider.restrictions, &identity.facts)) {
        (Registration::Open, Ok(())) => true,
        (Registration::Open, Err(reason)) => {
            tracing::info!(provider = %provider.name, reason, "a sign-in does not meet the restrictions of registration");
            false
        }
        (Registration::Closed, _) => false,
    };
    let linkable = linkable_email(provider, identity);
    let bound = select_one::<AccountRow>(tx, "WHERE issuer = ? AND subject = ?", values![issuer, subject]).await?;
    if let Some(mut account) = bound {
        if account.kind == OWNER {
            return Ok(Some(account));
        }
        let federated = account.kind == FEDERATED;
        let registered_at = if federated && registers { account.registered_at.or(Some(tx.now)) } else { account.registered_at };
        let sql = "UPDATE accounts SET claims_json = ?, facts_json = ?, provider_issuer = ?, registered_at = ?, \
                   last_used_at = ?, email = ? WHERE id = ?";
        let claims_kept = if federated { Some(claims_json.clone()) } else { account.claims_json.clone() };
        let email = if federated {
            kept_email(tx, &account.id, issuer, linkable.as_deref()).await?
        } else {
            account.email.clone()
        };
        let bound = values![&claims_kept, &facts_json, &provider.issuer, registered_at, tx.now, &email, &account.id];
        tx.run(sql, bound).await?;
        account.email = email;
        account.claims_json = claims_kept;
        (account.facts_json, account.provider_issuer) = (Some(facts_json), Some(provider.issuer.clone()));
        (account.registered_at, account.last_used_at) = (registered_at, Some(tx.now));
        if account.blocked_at.is_some() {
            return Ok(Some(account));
        }
        if admission_of(tx, &account).await?.is_none() {
            tracing::info!(provider = %provider.name, account = %account.id, "an account is admitted by nothing");
            revoke_account_grants(tx, &account.id).await?;
            return Ok(None);
        }
        return Ok(Some(account));
    }
    if let Some(email) = &linkable {
        if let Some(mut account) = account_by_email(tx, email).await? {
            if account.kind == PASSWORD && account.issuer.is_none() {
                let sql = "UPDATE accounts SET issuer = ?, subject = ?, provider_issuer = ?, facts_json = ?, \
                           last_used_at = ? WHERE id = ?";
                tx.run(sql, values![issuer, subject, &provider.issuer, &facts_json, tx.now, &account.id]).await?;
                (account.issuer, account.subject) = (Some(issuer.to_owned()), Some(subject.to_owned()));
                (account.provider_issuer, account.facts_json) = (Some(provider.issuer.clone()), Some(facts_json));
                account.last_used_at = Some(tx.now);
                return Ok(Some(account));
            }
        }
    }
    let (matched, refused) = judged_trusts(tx, issuer, &identity.claims).await?;
    if matched.is_none() && !registers {
        for (trust, reason) in refused {
            tracing::info!(provider = %provider.name, trust, reason, "a sign-in does not meet a trust");
        }
        if provider.registration == Registration::Closed {
            tracing::info!(provider = %provider.name, "a sign-in meets no trust and registration is closed");
        }
        return Ok(None);
    }
    let role = match &matched {
        Some(trust) => role_of(&trust.role)?,
        None => provider.grant.role,
    };
    let mut row = AccountRow::new(new_own_id("acc")?, FEDERATED, role, tx.now);
    row.email = kept_email(tx, &row.id, issuer, linkable.as_deref()).await?;
    (row.issuer, row.subject, row.claims_json) = (Some(issuer.to_owned()), Some(subject.to_owned()), Some(claims_json));
    (row.provider_issuer, row.facts_json) = (Some(provider.issuer.clone()), Some(facts_json));
    row.last_used_at = Some(tx.now);
    row.registered_at = registers.then_some(tx.now);
    insert(tx, &row, "").await?;
    let mut metadata = json!({ "issuer": issuer, "provider": provider.name });
    if let Some(trust) = &matched {
        metadata["trustId"] = json!(trust.id);
    }
    audited(tx, "account.created", &row, metadata).await?;
    Ok(Some(row))
}

/// A change of the host's own, made on its machine.
pub async fn audited_host(tx: &Tx<'_>, action: &'static str, metadata: Value) -> Result<(), Failure> {
    let actor = system();
    audit(tx, Audited { actor: &actor, action, target: None, project: None, metadata }, &Origin::default()).await
}

/// A change of the host's own to one thing of it, made on its machine.
pub async fn audited_host_about(
    tx: &Tx<'_>,
    action: &'static str,
    target: (&'static str, &str),
    metadata: Value,
) -> Result<(), Failure> {
    let actor = system();
    let entry = Audited { actor: &actor, action, target: Some(target), project: None, metadata };
    audit(tx, entry, &Origin::default()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_email_is_told_by_its_lowercase_form() {
        assert_eq!(normalized_email(" Ana@Example.com "), Some("ana@example.com".to_owned()));
        for not in ["ana", "@example.com", "ana@example", "ana@.com", "a na@example.com", "ana@example.com."] {
            assert_eq!(normalized_email(not), None, "{not}");
        }
    }
}
