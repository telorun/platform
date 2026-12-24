//! The identity providers people sign in through: Google, GitHub, Microsoft and any OpenID Connect issuer, each
//! kept under a name with its client secret sealed under the control plane's own key, and how a person is
//! verified by each. No Node twin.

pub mod flow;
mod github;
pub mod hosts;
mod http;
mod microsoft;
mod openid;
pub mod registration;

pub use microsoft::is_tenant_id;
pub use openid::issuer_refusal;

use serde::Deserialize;
use serde_json::json;
use telorun_deploy_protocol::shapes::Role;
use telorun_deploy_protocol::decode_base64url;
use url::Url;

use super::accounts::audited_host_about;
use super::refresh_grants::end_where;
use super::tokens::{ids_json, ids_of, role_of, Grant};
use crate::bounds::{IDENTITY_PROVIDERS, IDENTITY_PROVIDER_NAME_CHARACTERS};
use crate::error::Failure;
use crate::random::new_own_id;
use crate::record;
use crate::sealing::data_keys::{DataKeys, SealedField};
use crate::store::records::{by_id, insert, select, select_one};
use crate::store::{host_state, Tx};
use crate::values;

/// Where a provider sends a person back, below the address: every provider's, so the answer is judged by the
/// provider the sign-in was sent to.
pub const CALLBACK_PATH: &str = "/oauth/callback";

/// The setting an earlier release kept its one provider in, and the mark that it was moved here.
const OLD_SETTING: &str = "identity_provider";
const MOVED: &str = "identity_provider_moved";

/// What kind of provider it is, which says how a person is verified and what identifies them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Google,
    Github,
    Microsoft,
    Oidc,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Github => "github",
            Self::Microsoft => "microsoft",
            Self::Oidc => "oidc",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Google, Self::Github, Self::Microsoft, Self::Oidc].into_iter().find(|kind| kind.as_str() == text)
    }

    /// What people call it, and the name of a provider added with none; `oidc` has none but its issuer's host.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Google => Some("Google"),
            Self::Github => Some("GitHub"),
            Self::Microsoft => Some("Microsoft"),
            Self::Oidc => None,
        }
    }

    /// The restrictions registration may be narrowed by.
    pub fn restrictions(self) -> &'static [RestrictionKind] {
        match self {
            Self::Google => &[RestrictionKind::HostedDomain, RestrictionKind::EmailDomain],
            Self::Github => &[RestrictionKind::Organization, RestrictionKind::EmailDomain],
            Self::Microsoft => &[RestrictionKind::Tenant],
            Self::Oidc => &[RestrictionKind::EmailDomain],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestrictionKind {
    HostedDomain,
    EmailDomain,
    Tenant,
    Organization,
}

impl RestrictionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HostedDomain => "hosted_domain",
            Self::EmailDomain => "email_domain",
            Self::Tenant => "tenant",
            Self::Organization => "organization",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::HostedDomain, Self::EmailDomain, Self::Tenant, Self::Organization]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }

    /// The flag that gives it.
    pub fn flag(self) -> &'static str {
        match self {
            Self::HostedDomain => "--hosted-domain",
            Self::EmailDomain => "--email-domain",
            Self::Tenant => "--tenant",
            Self::Organization => "--organization",
        }
    }

    /// As `list` says it, in the singular.
    pub fn words(self) -> &'static str {
        match self {
            Self::HostedDomain => "hosted domain",
            Self::EmailDomain => "email domain",
            Self::Tenant => "tenant",
            Self::Organization => "organization",
        }
    }
}

/// Whether people a provider signs in get an account by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Registration {
    Open,
    Closed,
}

impl Registration {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "open" => Some(Self::Open),
            "closed" => Some(Self::Closed),
            _ => None,
        }
    }
}

/// One value of a restriction as the operator wrote it, and what it was resolved to where a name can be handed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub value: String,
    pub id: Option<String>,
}

/// What registration is narrowed to: any value of one kind is enough, and every kind given must be met.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Restrictions {
    pub hosted_domains: Vec<Entry>,
    pub email_domains: Vec<Entry>,
    pub tenants: Vec<Entry>,
    pub organizations: Vec<Entry>,
}

impl Restrictions {
    pub fn of(&self, kind: RestrictionKind) -> &Vec<Entry> {
        match kind {
            RestrictionKind::HostedDomain => &self.hosted_domains,
            RestrictionKind::EmailDomain => &self.email_domains,
            RestrictionKind::Tenant => &self.tenants,
            RestrictionKind::Organization => &self.organizations,
        }
    }

    pub fn of_mut(&mut self, kind: RestrictionKind) -> &mut Vec<Entry> {
        match kind {
            RestrictionKind::HostedDomain => &mut self.hosted_domains,
            RestrictionKind::EmailDomain => &mut self.email_domains,
            RestrictionKind::Tenant => &mut self.tenants,
            RestrictionKind::Organization => &mut self.organizations,
        }
    }

    pub fn is_empty(&self) -> bool {
        [RestrictionKind::HostedDomain, RestrictionKind::EmailDomain, RestrictionKind::Tenant, RestrictionKind::Organization]
            .into_iter()
            .all(|kind| self.of(kind).is_empty())
    }
}

record! {
    pub struct ProviderRow of "identity_providers" {
        id: String,
        name: String,
        name_key: String,
        kind: String,
        issuer: String,
        client_id: String,
        client_secret_sealed: Vec<u8>,
        registration: String,
        role: String,
        project_ids_json: Option<String>,
        stage_ids_json: Option<String>,
        created_at: i64,
        updated_at: i64,
    }
}

record! {
    pub struct RestrictionRow of "identity_provider_restrictions" {
        provider_id: String,
        kind: String,
        value: String,
        external_id: Option<String>,
        position: i64,
    }
}

/// A provider as it is kept, its client secret still sealed.
#[derive(Debug, Clone)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// The one issuer a provider holds: for Microsoft, whose tokens each name their tenant's, the one every tenant is
    /// signed in through.
    pub issuer: String,
    pub client_id: String,
    pub registration: Registration,
    /// What an account that registered through it may do.
    pub grant: Grant,
    pub restrictions: Restrictions,
    pub created_at: i64,
    sealed: Vec<u8>,
}

/// A provider's own client secret: what a flow with it needs.
pub struct Loaded {
    pub provider: Provider,
    pub client_secret: String,
}

fn secret_field(id: &str) -> SealedField {
    SealedField { of: "identity_provider", id: id.to_owned(), field: "client_secret" }
}

impl Provider {
    /// A provider that is not kept yet.
    pub fn new(
        name: &str,
        kind: Kind,
        issuer: &str,
        client_id: &str,
        registration: Registration,
        grant: Grant,
        restrictions: Restrictions,
    ) -> Self {
        Self {
            id: String::new(),
            name: name.to_owned(),
            kind,
            issuer: issuer.to_owned(),
            client_id: client_id.to_owned(),
            registration,
            grant,
            restrictions,
            created_at: 0,
            sealed: Vec::new(),
        }
    }

    pub async fn loaded(&self, tx: &Tx<'_>, keys: &DataKeys) -> Result<Loaded, Failure> {
        let client_secret = keys.system(tx).await?.unseal(&self.sealed, &secret_field(&self.id))?;
        Ok(Loaded { provider: self.clone(), client_secret })
    }

    /// What it says it is where it is named in a sentence: the issuer of an `oidc` provider, else its type.
    pub fn of_what(&self) -> String {
        match self.kind.label() {
            Some(label) => label.to_owned(),
            None => self.issuer.clone(),
        }
    }

    fn read(row: ProviderRow, restrictions: Vec<RestrictionRow>) -> Result<Self, Failure> {
        let kind = Kind::parse(&row.kind).ok_or_else(|| Failure::internal("a stored provider type is none"))?;
        let registration = Registration::parse(&row.registration)
            .ok_or_else(|| Failure::internal("a stored registration is none"))?;
        let mut kept = Restrictions::default();
        for restriction in restrictions {
            let of = RestrictionKind::parse(&restriction.kind)
                .ok_or_else(|| Failure::internal("a stored restriction is none"))?;
            kept.of_mut(of).push(Entry { value: restriction.value, id: restriction.external_id });
        }
        Ok(Self {
            id: row.id,
            name: row.name,
            kind,
            issuer: row.issuer,
            client_id: row.client_id,
            registration,
            grant: Grant {
                role: role_of(&row.role)?,
                projects: ids_of(row.project_ids_json.as_deref())?,
                stages: ids_of(row.stage_ids_json.as_deref())?,
            },
            restrictions: kept,
            created_at: row.created_at,
            sealed: row.client_secret_sealed,
        })
    }
}

async fn restrictions_of(tx: &Tx<'_>, provider_id: &str) -> Result<Vec<RestrictionRow>, Failure> {
    select(tx, "WHERE provider_id = ? ORDER BY kind, position", values![provider_id]).await
}

/// Every provider, in the order they were added.
pub async fn providers(tx: &Tx<'_>) -> Result<Vec<Provider>, Failure> {
    let rows: Vec<ProviderRow> = select(tx, "ORDER BY created_at, id", values![]).await?;
    let mut providers = Vec::with_capacity(rows.len());
    for row in rows {
        let restrictions = restrictions_of(tx, &row.id).await?;
        providers.push(Provider::read(row, restrictions)?);
    }
    Ok(providers)
}

pub async fn provider_by_id(tx: &Tx<'_>, id: &str) -> Result<Option<Provider>, Failure> {
    let Some(row) = by_id::<ProviderRow>(tx, id).await? else { return Ok(None) };
    let restrictions = restrictions_of(tx, id).await?;
    Provider::read(row, restrictions).map(Some)
}

/// The provider that holds `issuer`, which an account made through it names; `None` once it was removed.
pub async fn provider_by_issuer(tx: &Tx<'_>, issuer: &str) -> Result<Option<Provider>, Failure> {
    let Some(row) = select_one::<ProviderRow>(tx, "WHERE issuer = ?", values![issuer]).await? else { return Ok(None) };
    let restrictions = restrictions_of(tx, &row.id).await?;
    Provider::read(row, restrictions).map(Some)
}

/// The provider a name names, whatever its case.
pub async fn provider_by_name(tx: &Tx<'_>, name: &str) -> Result<Option<Provider>, Failure> {
    let Some(row) = select_one::<ProviderRow>(tx, "WHERE name_key = ?", values![name_key(name)]).await? else {
        return Ok(None);
    };
    let restrictions = restrictions_of(tx, &row.id).await?;
    Provider::read(row, restrictions).map(Some)
}

fn name_key(name: &str) -> String {
    name.to_lowercase()
}

/// A name as it may be kept: trimmed, shown as written.
pub fn name_refusal(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > IDENTITY_PROVIDER_NAME_CHARACTERS || name.chars().any(char::is_control)
    {
        return Some(format!(
            "A provider's name is 1 to {IDENTITY_PROVIDER_NAME_CHARACTERS} characters, none of them a control character."
        ));
    }
    None
}

/// What a provider is called where it is given no name: its type's, or its issuer's host.
pub fn default_name(kind: Kind, issuer: &str) -> String {
    match kind.label() {
        Some(label) => label.to_owned(),
        None => Url::parse(issuer).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_else(|| issuer.to_owned()),
    }
}

/// A provider as `add` and `update` hand it over.
pub struct Written {
    pub provider: Provider,
    /// The client secret, where it is new.
    pub client_secret: Option<String>,
}

/// Keeps a provider added: `Err` naming why it is not, where the store holds as many as it may or a name or an
/// issuer is another's.
pub async fn add_provider(tx: &Tx<'_>, keys: &DataKeys, written: Written) -> Result<Result<Provider, String>, Failure> {
    let Written { mut provider, client_secret } = written;
    let held: i64 = match tx.get("SELECT count(*) AS held FROM identity_providers", values![]).await? {
        Some(mut row) => row.take("held")?,
        None => 0,
    };
    if held >= IDENTITY_PROVIDERS as i64 {
        return Ok(Err(format!("There are {IDENTITY_PROVIDERS} providers, the most there may be; remove one first.")));
    }
    if let Some(why) = clash(tx, &provider).await? {
        return Ok(Err(why));
    }
    let secret = client_secret.ok_or_else(|| Failure::internal("a provider is added with no client secret"))?;
    provider.id = new_own_id("idp")?;
    provider.created_at = tx.now;
    provider.sealed = keys.system(tx).await?.seal(&secret, &secret_field(&provider.id))?;
    let row = row_of(&provider, tx.now)?;
    insert(tx, &row, "").await?;
    write_restrictions(tx, &provider).await?;
    audited_host_about(tx, "identity_provider.added", ("identity_provider", &provider.id), choices(&provider, json!({}))).await?;
    Ok(Ok(provider))
}

/// Keeps a provider as it is now, its client secret replaced where one is given; `Err` naming why it is not.
pub async fn update_provider(
    tx: &Tx<'_>,
    keys: &DataKeys,
    written: Written,
    changed: &[&str],
) -> Result<Result<Provider, String>, Failure> {
    let Written { mut provider, client_secret } = written;
    if let Some(why) = clash(tx, &provider).await? {
        return Ok(Err(why));
    }
    if let Some(secret) = client_secret {
        provider.sealed = keys.system(tx).await?.seal(&secret, &secret_field(&provider.id))?;
    }
    let row = row_of(&provider, tx.now)?;
    let sql = "UPDATE identity_providers SET name = ?, name_key = ?, client_id = ?, client_secret_sealed = ?, \
               registration = ?, role = ?, project_ids_json = ?, stage_ids_json = ?, updated_at = ? WHERE id = ?";
    let set = tx
        .run(
            sql,
            values![
                &row.name,
                &row.name_key,
                &row.client_id,
                &row.client_secret_sealed,
                &row.registration,
                &row.role,
                &row.project_ids_json,
                &row.stage_ids_json,
                tx.now,
                &row.id
            ],
        )
        .await?;
    if set != 1 {
        return Ok(Err(format!("There is no provider {}.", provider.name)));
    }
    tx.run("DELETE FROM identity_provider_restrictions WHERE provider_id = ?", values![&provider.id]).await?;
    write_restrictions(tx, &provider).await?;
    let metadata = json!({ "changed": changed });
    audited_host_about(tx, "identity_provider.updated", ("identity_provider", &provider.id), choices(&provider, metadata)).await?;
    Ok(Ok(provider))
}

/// Takes a provider away, the sign-ins of its accounts with it: the accounts stay, and a provider of the same issuer
/// finds them. Whether there was one.
pub async fn remove_provider(tx: &Tx<'_>, provider: &Provider) -> Result<bool, Failure> {
    let removed = tx.run("DELETE FROM identity_providers WHERE id = ?", values![&provider.id]).await? == 1;
    if !removed {
        return Ok(false);
    }
    let of_provider = "account_id IN (SELECT id FROM accounts WHERE kind = 'federated' AND (provider_issuer = ? OR (provider_issuer IS NULL AND issuer = ?)))";
    end_where(tx, of_provider, values![&provider.issuer, &provider.issuer]).await?;
    let metadata = json!({ "name": provider.name, "type": provider.kind.as_str() });
    audited_host_about(tx, "identity_provider.removed", ("identity_provider", &provider.id), metadata).await?;
    Ok(true)
}

/// Why a provider cannot be kept beside the others: its name or its issuer is another's.
async fn clash(tx: &Tx<'_>, provider: &Provider) -> Result<Option<String>, Failure> {
    let named = select_one::<ProviderRow>(tx, "WHERE name_key = ? AND id <> ?", values![name_key(&provider.name), &provider.id]).await?;
    if let Some(other) = named {
        return Ok(Some(format!("There is a provider {} already.", other.name)));
    }
    let held = select_one::<ProviderRow>(tx, "WHERE issuer = ? AND id <> ?", values![&provider.issuer, &provider.id]).await?;
    Ok(held.map(|other| format!("There is a provider {} for {} already.", other.name, provider.of_what())))
}

fn row_of(provider: &Provider, now: i64) -> Result<ProviderRow, Failure> {
    Ok(ProviderRow {
        id: provider.id.clone(),
        name: provider.name.clone(),
        name_key: name_key(&provider.name),
        kind: provider.kind.as_str().to_owned(),
        issuer: provider.issuer.clone(),
        client_id: provider.client_id.clone(),
        client_secret_sealed: provider.sealed.clone(),
        registration: provider.registration.as_str().to_owned(),
        role: provider.grant.role.as_str().to_owned(),
        project_ids_json: ids_json(provider.grant.projects.as_deref())?,
        stage_ids_json: ids_json(provider.grant.stages.as_deref())?,
        created_at: provider.created_at,
        updated_at: now,
    })
}

async fn write_restrictions(tx: &Tx<'_>, provider: &Provider) -> Result<(), Failure> {
    for kind in [RestrictionKind::HostedDomain, RestrictionKind::EmailDomain, RestrictionKind::Tenant, RestrictionKind::Organization] {
        for (position, entry) in provider.restrictions.of(kind).iter().enumerate() {
            let row = RestrictionRow {
                provider_id: provider.id.clone(),
                kind: kind.as_str().to_owned(),
                value: entry.value.clone(),
                external_id: entry.id.clone(),
                position: position as i64,
            };
            insert(tx, &row, "").await?;
        }
    }
    Ok(())
}

/// What the audit log says of a provider: names and choices, never a secret.
fn choices(provider: &Provider, mut more: serde_json::Value) -> serde_json::Value {
    more["name"] = json!(provider.name);
    more["type"] = json!(provider.kind.as_str());
    more["registration"] = json!(provider.registration.as_str());
    more["role"] = json!(provider.grant.role.as_str());
    more
}

/// The provider an earlier release kept as its one, moved into the table at the first start that finds it: as
/// `google` where its issuer is Google's, else `oidc`, registration closed, with its secret as it was. Its accounts
/// and trusts are bound to its issuer, so they work on. The old setting stays, unread, so an older replica still
/// works through a rolling upgrade; a later release deletes it.
pub async fn move_old_setting(tx: &Tx<'_>, keys: &DataKeys, hosts: &hosts::ProviderHosts) -> Result<(), Failure> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Kept {
        issuer: String,
        client_id: String,
        client_secret: String,
    }
    if host_state::read::<serde_json::Value>(tx, MOVED).await?.is_some() {
        return Ok(());
    }
    let Some(kept) = host_state::read::<Kept>(tx, OLD_SETTING).await? else { return Ok(()) };
    let system = keys.system(tx).await?;
    let sealed = decode_base64url(&kept.client_secret).ok_or_else(|| Failure::internal("the client secret does not read"))?;
    let old = SealedField { of: "identity_provider", id: "1".to_owned(), field: "client_secret" };
    let secret = system.unseal(&sealed, &old)?;
    let kind = if kept.issuer == hosts.google { Kind::Google } else { Kind::Oidc };
    let mut name = default_name(kind, &kept.issuer);
    if let Some(other) = provider_by_name(tx, &name).await? {
        name = format!("{name} ({})", other.id);
    }
    let provider = Provider {
        id: String::new(),
        name,
        kind,
        issuer: kept.issuer.clone(),
        client_id: kept.client_id,
        registration: Registration::Closed,
        grant: Grant { role: Role::Viewer, projects: Some(Vec::new()), stages: None },
        restrictions: Restrictions::default(),
        created_at: tx.now,
        sealed: Vec::new(),
    };
    match add_provider(tx, keys, Written { provider, client_secret: Some(secret) }).await? {
        Ok(provider) => {
            tracing::info!(provider = %provider.name, issuer = %kept.issuer, "the identity provider kept before was moved");
        }
        Err(why) => {
            return Err(Failure::internal(format!("the identity provider kept before cannot be moved: {why}")));
        }
    }
    host_state::write(tx, MOVED, &json!({ "movedAt": tx.now })).await
}
