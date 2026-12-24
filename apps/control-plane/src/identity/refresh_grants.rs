//! A sign-in's refresh token: DPoP-bound and never rotated, so concurrent refreshes never race; it ends 14 days
//! after its last use, 90 days after its sign-in (7 while a trust or a restriction admits its account), and when it
//! is revoked. No Node twin.

use serde_json::json;
use telorun_deploy_protocol::TokenKind;

use super::accounts::{account_by_id, admission_of, audited, AccountRow};
use super::tokens::{issue_secret, Grant, TokenHost};
use crate::bounds::{REFRESH_ABSOLUTE, REFRESH_IDLE, REFRESH_USE_PRECISION};
use crate::error::Failure;
use crate::random::new_own_id;
use crate::store::records::{insert, select_one};
use crate::store::{Tx, Value};
use crate::{record, values};

record! {
    pub struct RefreshGrantRow of "refresh_grants" {
        id: String,
        account_id: String,
        secret_hash: String,
        client_id: String,
        jkt: String,
        origin: Option<String>,
        created_at: i64,
        last_used_at: i64,
        expires_at: i64,
    }
}

/// What holds of a grant that works, as SQL over `refresh_grants`; its values are [`living_values`].
const LIVING: &str = "expires_at > ? AND last_used_at > ?";

fn living_values(now: i64) -> Vec<Value> {
    values![now, now - REFRESH_IDLE]
}

/// A new sign-in of `account`, bound to the key `jkt` names: its refresh token, shown once.
pub async fn create_grant(
    tx: &Tx<'_>,
    host: &TokenHost,
    account: &AccountRow,
    client_id: &str,
    jkt: &str,
    origin: Option<&str>,
) -> Result<(String, RefreshGrantRow), Failure> {
    let secret = issue_secret(tx, TokenKind::Refresh, host).await?;
    let row = RefreshGrantRow {
        id: new_own_id("grt")?,
        account_id: account.id.clone(),
        secret_hash: secret.hash,
        client_id: client_id.to_owned(),
        jkt: jkt.to_owned(),
        origin: origin.map(str::to_owned),
        created_at: tx.now,
        last_used_at: tx.now,
        expires_at: tx.now + REFRESH_ABSOLUTE,
    };
    insert(tx, &row, "").await?;
    tx.run("UPDATE accounts SET last_sign_in_at = ?, last_used_at = ? WHERE id = ?", values![tx.now, tx.now, &account.id]).await?;
    audited(tx, "session.created", account, json!({ "grantId": row.id, "clientId": client_id })).await?;
    Ok((secret.token, row))
}

/// The living grant a refresh token is of.
pub async fn grant_by_secret(tx: &Tx<'_>, secret_hash: &str) -> Result<Option<RefreshGrantRow>, Failure> {
    let mut values = values![secret_hash];
    values.extend(living_values(tx.now));
    select_one(tx, &format!("WHERE secret_hash = ? AND {LIVING}"), values).await
}

pub async fn grant_by_id(tx: &Tx<'_>, id: &str) -> Result<Option<RefreshGrantRow>, Failure> {
    let mut values = values![id];
    values.extend(living_values(tx.now));
    select_one(tx, &format!("WHERE id = ? AND {LIVING}"), values).await
}

/// Whether a sign-in begun at `created_at` still lasts as long as what admits its account says, judged now.
pub fn lasts(created_at: i64, lasts: i64, now: i64) -> bool {
    created_at + lasts > now
}

/// The account of a living sign-in, and what it may do now; `None` where either is gone, the account is admitted by
/// nothing, or the sign-in is older than what admits the account lets it be.
pub async fn grant_of_sign_in(tx: &Tx<'_>, id: &str) -> Result<Option<(AccountRow, Grant)>, Failure> {
    let Some(grant) = grant_by_id(tx, id).await? else { return Ok(None) };
    let Some(account) = account_by_id(tx, &grant.account_id).await? else { return Ok(None) };
    let admitted = admission_of(tx, &account).await?;
    Ok(admitted.filter(|admitted| lasts(grant.created_at, admitted.lasts, tx.now)).map(|admitted| (account, admitted.grant)))
}

/// Records a use, as precisely as `REFRESH_USE_PRECISION`; the token stays as it is.
pub async fn record_use(tx: &Tx<'_>, grant: &RefreshGrantRow) -> Result<(), Failure> {
    if tx.now - grant.last_used_at >= REFRESH_USE_PRECISION {
        tx.run("UPDATE refresh_grants SET last_used_at = ? WHERE id = ?", values![tx.now, &grant.id]).await?;
    }
    Ok(())
}

/// Ends the grants `filter` holds, a SQL condition over `refresh_grants` written for `bound`: the greatest last use
/// among them first goes to the account that registered itself, in the same transaction, since the account is judged
/// unused by its last use and a sign-out would otherwise lose it. How many ended.
pub async fn end_where(tx: &Tx<'_>, filter: &str, bound: Vec<Value>) -> Result<u64, Failure> {
    let latest = format!("(SELECT max(g.last_used_at) FROM refresh_grants g WHERE g.account_id = accounts.id AND {filter})");
    let sql = format!(
        "UPDATE accounts SET last_used_at = CASE WHEN {latest} > COALESCE(last_used_at, 0) THEN {latest} \
         ELSE last_used_at END \
         WHERE registered_at IS NOT NULL AND id IN (SELECT account_id FROM refresh_grants WHERE {filter})"
    );
    let mut thrice = bound.clone();
    thrice.extend(bound.iter().cloned());
    thrice.extend(bound.iter().cloned());
    tx.run(&sql, thrice).await?;
    tx.run(&format!("DELETE FROM refresh_grants WHERE {filter}"), bound).await
}

/// Ends a sign-in; whether there was one.
pub async fn revoke_grant(tx: &Tx<'_>, id: &str) -> Result<bool, Failure> {
    Ok(end_where(tx, "id = ?", values![id]).await? > 0)
}

/// Ends every sign-in of an account.
pub async fn revoke_account_grants(tx: &Tx<'_>, account_id: &str) -> Result<u64, Failure> {
    end_where(tx, "account_id = ?", values![account_id]).await
}

/// Ends every sign-in a page origin was given.
pub async fn revoke_origin_grants(tx: &Tx<'_>, origin: &str) -> Result<u64, Failure> {
    end_where(tx, "origin = ?", values![origin]).await
}

/// What maintenance forgets: sign-ins that ended by themselves.
pub async fn forget_ended(tx: &Tx<'_>) -> Result<(), Failure> {
    end_where(tx, &format!("NOT ({LIVING})"), living_values(tx.now)).await?;
    Ok(())
}
