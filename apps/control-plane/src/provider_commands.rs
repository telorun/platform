//! The commands of the machine for the identity providers: `identity-providers add | update | list | remove`. Each
//! is a function over the store a test calls as the command does, and its printing. No Node twin.

use std::collections::BTreeMap;
use std::io::Read;

use telorun_deploy_protocol::shapes::Role;
use telorun_http_transport::HttpClient;

use crate::bounds::IDENTITY_PROVIDER_RESTRICTIONS;
use crate::config::Config;
use crate::error::{Failure, StartRefusal};
use crate::identity::providers::flow::{ask, resolve_organization, resolve_tenant};
use crate::identity::providers::hosts::ProviderHosts;
use crate::identity::providers::{
    add_provider, default_name, name_refusal, provider_by_id, provider_by_name, providers, remove_provider,
    update_provider, Entry, Kind, Provider, Registration, RestrictionKind, Restrictions, Written, CALLBACK_PATH,
};
use crate::identity::tokens::Grant;
use crate::outbound::{network_egress, tls};
use crate::sign_in_commands::{keys_of, limits_of, opened, project_ids, stage_ids, Opened};
use crate::store::{Store, Tx};
use crate::{in_read, in_write};

/// A client secret's file: many times what one holds.
const SECRET_FILE_BYTES: u64 = 64 * 1024;

const PUBLIC_GUIDE: &str =
    "https://github.com/telorun/platform/blob/main/docs/self-hosting.md#running-a-public-control-plane";

/// What one restriction flag and its `--no-` form said.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Given {
    pub values: Vec<String>,
    pub cleared: bool,
}

/// What `identity-providers add` and `update` were given.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProviderArguments {
    pub name: Option<String>,
    pub issuer: Option<String>,
    pub client_id: Option<String>,
    /// The file the client secret is read from, `-` for standard input.
    pub client_secret_file: Option<String>,
    /// The client secret itself, once read.
    pub client_secret: Option<String>,
    pub registration: Option<String>,
    pub hosted_domain: Given,
    pub email_domain: Given,
    pub tenant: Given,
    pub organization: Given,
    pub role: Option<String>,
    /// Ids or slugs.
    pub projects: Vec<String>,
    /// Ids, or slugs of a stage of a project named.
    pub stages: Vec<String>,
    pub all_projects: bool,
    pub no_projects: bool,
}

impl ProviderArguments {
    fn given(&self, kind: RestrictionKind) -> &Given {
        match kind {
            RestrictionKind::HostedDomain => &self.hosted_domain,
            RestrictionKind::EmailDomain => &self.email_domain,
            RestrictionKind::Tenant => &self.tenant,
            RestrictionKind::Organization => &self.organization,
        }
    }

    /// Whether any flag says what an account that registered may do.
    fn gives_grant(&self) -> bool {
        self.role.is_some() || !self.projects.is_empty() || !self.stages.is_empty() || self.all_projects || self.no_projects
    }
}

const RESTRICTIONS: [RestrictionKind; 4] =
    [RestrictionKind::HostedDomain, RestrictionKind::EmailDomain, RestrictionKind::Tenant, RestrictionKind::Organization];

/// What the network says of the values given: a tenant's or an organization's id, which a name cannot be, kept.
#[derive(Default)]
struct Resolved {
    tenants: BTreeMap<String, String>,
    organizations: BTreeMap<String, String>,
}

/// A domain as it is kept: lowercase, labels of letters, digits and hyphens, at least two.
fn domain_of(text: &str) -> Option<String> {
    let domain = text.trim().to_lowercase();
    let label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    let labels: Vec<&str> = domain.split('.').collect();
    (labels.len() >= 2 && domain.len() <= 253 && labels.iter().all(|one| label(one))).then_some(domain)
}

fn organization_of(text: &str) -> Option<String> {
    let login = text.trim();
    let fits = !login.is_empty()
        && login.len() <= 39
        && !login.starts_with('-')
        && login.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    fits.then(|| login.to_owned())
}

/// The values a restriction flag was given, each as it is kept; `Err` naming one that is none.
fn values_of(kind: RestrictionKind, given: &Given) -> Result<Vec<String>, String> {
    if given.values.len() > IDENTITY_PROVIDER_RESTRICTIONS {
        return Err(format!("{} takes at most {IDENTITY_PROVIDER_RESTRICTIONS} values.", kind.flag()));
    }
    let mut kept: Vec<String> = Vec::new();
    for text in &given.values {
        let value = match kind {
            RestrictionKind::HostedDomain | RestrictionKind::EmailDomain => domain_of(text)
                .ok_or_else(|| format!("{text} is not a domain, as {} acme.com", kind.flag()))?,
            RestrictionKind::Tenant => {
                let lower = text.trim().to_lowercase();
                match crate::identity::providers::is_tenant_id(&lower) {
                    true => lower,
                    false => domain_of(text)
                        .ok_or_else(|| format!("{text} is not a tenant: name its id, or a domain of it, as {} acme.com", kind.flag()))?,
                }
            }
            RestrictionKind::Organization => organization_of(text)
                .ok_or_else(|| format!("{text} is not the login of a GitHub organization"))?,
        };
        if !kept.iter().any(|one| one.eq_ignore_ascii_case(&value)) {
            kept.push(value);
        }
    }
    Ok(kept)
}

/// The refusals that need nothing of the store or the network: flags of another type, and flags that exclude each
/// other.
fn flag_refusal(kind: Kind, arguments: &ProviderArguments) -> Option<String> {
    for restriction in RESTRICTIONS {
        let given = arguments.given(restriction);
        if given.values.is_empty() && !given.cleared {
            continue;
        }
        let flag = restriction.flag();
        if !kind.restrictions().contains(&restriction) {
            if kind == Kind::Microsoft && restriction == RestrictionKind::EmailDomain {
                return Some("Microsoft does not vouch for email addresses. Use --tenant.".to_owned());
            }
            let owners: Vec<&str> = [Kind::Google, Kind::Github, Kind::Microsoft, Kind::Oidc]
                .into_iter()
                .filter(|owner| owner.restrictions().contains(&restriction))
                .map(Kind::as_str)
                .collect();
            let own: Vec<&str> = kind.restrictions().iter().map(|own| own.flag()).collect();
            return Some(format!("{flag} is for {}; {} takes {}.", owners.join(" and "), kind.as_str(), own.join(" and ")));
        }
        if given.cleared && !given.values.is_empty() {
            return Some(format!("{flag} and {} exclude each other.", flag.replacen("--", "--no-", 1)));
        }
    }
    let scope = [!arguments.projects.is_empty(), arguments.all_projects, arguments.no_projects];
    if scope.iter().filter(|given| **given).count() > 1 {
        return Some("--project, --all-projects and --no-projects exclude each other.".to_owned());
    }
    None
}

/// The grant the flags give on top of `base`; `Err` naming a refusal that needs the store.
async fn grant_of_flags(tx: &Tx<'_>, arguments: &ProviderArguments, base: &Grant) -> Result<Result<Grant, String>, Failure> {
    let mut grant = base.clone();
    if let Some(role) = &arguments.role {
        grant.role = match role.parse::<Role>() {
            Ok(Role::Admin) => return Ok(Err("admin is never granted by registration; --role is viewer or deployer.".to_owned())),
            Ok(role) => role,
            Err(_) => return Ok(Err("--role must be viewer or deployer".to_owned())),
        };
    }
    if arguments.all_projects {
        grant.projects = None;
    } else if arguments.no_projects {
        grant.projects = Some(Vec::new());
    } else if !arguments.projects.is_empty() {
        match project_ids(tx, &arguments.projects).await? {
            Ok(ids) => grant.projects = Some(ids),
            Err(why) => return Ok(Err(why)),
        }
    }
    if !arguments.stages.is_empty() {
        let projects = grant.projects.clone().unwrap_or_default();
        match stage_ids(tx, &arguments.stages, &projects).await? {
            Ok(ids) => grant.stages = Some(ids),
            Err(why) => return Ok(Err(why)),
        }
    } else if arguments.all_projects || arguments.no_projects || !arguments.projects.is_empty() {
        // Stages belong to the projects they were named with: a new scope names none.
        grant.stages = None;
    }
    if grant.role == Role::Deployer && grant.projects.as_ref().is_some_and(Vec::is_empty) {
        return Ok(Err("--role deployer needs --project or --all-projects.".to_owned()));
    }
    Ok(Ok(grant))
}

/// Whether a grant is more than registration gives by itself: a viewer with no project.
fn is_more(grant: &Grant) -> bool {
    grant.role != Role::Viewer || grant.projects.as_ref().is_none_or(|projects| !projects.is_empty())
}

/// Who a provider signs in, as a sentence's object.
fn anyone(provider: &Provider) -> String {
    match provider.kind {
        Kind::Google => "anyone with a Google account".to_owned(),
        Kind::Github => "anyone with a GitHub account".to_owned(),
        Kind::Microsoft => "anyone with a Microsoft account".to_owned(),
        Kind::Oidc => format!("anyone {} signs in", provider.name),
    }
}

fn or_flags(kinds: &[RestrictionKind]) -> String {
    kinds.iter().map(|kind| kind.flag()).collect::<Vec<_>>().join(" or ")
}

/// Why a grant that is more than registration gives needs a restriction; `Err` is the refusal.
fn grant_refusal(provider: &Provider, cleared: &[RestrictionKind], command_grants: bool) -> Option<String> {
    if !provider.restrictions.is_empty() || !is_more(&provider.grant) {
        return None;
    }
    let granted = match provider.grant.role {
        Role::Viewer => "a view of its deployments".to_owned(),
        role => format!("the role {}", role.as_str()),
    };
    let start = format!("This would give {} {granted}.", anyone(provider));
    Some(match command_grants || cleared.is_empty() {
        true => format!("{start} Name who may register with {}.", or_flags(provider.kind.restrictions())),
        false => format!("{start} Give --role viewer --no-projects with it, or keep an {}.", or_flags(cleared)),
    })
}

/// What a provider's registration is narrowed to, as a sentence's object: "members of acme with a verified address
/// at acme.com".
fn who(provider: &Provider) -> String {
    let values = |kind| provider.restrictions.of(kind).iter().map(|entry| entry.value.as_str()).collect::<Vec<_>>().join(", ");
    let restrictions = &provider.restrictions;
    let mut who = if !restrictions.tenants.is_empty() {
        let many = if restrictions.tenants.len() > 1 { "tenants" } else { "tenant" };
        format!("accounts of the {many} {}", values(RestrictionKind::Tenant))
    } else if !restrictions.organizations.is_empty() {
        format!("members of {}", values(RestrictionKind::Organization))
    } else if !restrictions.hosted_domains.is_empty() {
        format!("accounts of {}", values(RestrictionKind::HostedDomain))
    } else {
        "accounts".to_owned()
    };
    if !restrictions.email_domains.is_empty() {
        who.push_str(&format!(" with a verified address at {}", values(RestrictionKind::EmailDomain)));
    }
    who
}

/// A grant as a sentence says it: "deployer of shop in staging".
async fn grant_words(tx: &Tx<'_>, grant: &Grant) -> Result<String, Failure> {
    let limits = limits_of(tx, grant).await?;
    let limits = match limits.split_once(", stages: ") {
        Some((projects, stages)) => (projects.to_owned(), Some(stages.to_owned())),
        None => (limits, None),
    };
    let projects = limits.0.strip_prefix("projects: ").unwrap_or(&limits.0).replace(',', ", ");
    let mut words = format!("{} of {projects}", grant.role.as_str());
    if let Some(stages) = limits.1 {
        words.push_str(&format!(" in {}", stages.replace(',', ", ")));
    }
    Ok(words)
}

/// What the command says after a change: who may register now.
async fn said(
    tx: &Tx<'_>,
    provider: &Provider,
    arguments: &ProviderArguments,
    added: bool,
    address: &str,
) -> Result<Vec<String>, Failure> {
    let mut lines = Vec::new();
    if added {
        lines.push(format!("{} is on. Redirect URI to register there: {address}{CALLBACK_PATH}", provider.name));
    }
    let organizations = &provider.restrictions.organizations;
    if !arguments.organization.values.is_empty() && !organizations.is_empty() {
        let names: Vec<&str> = organizations.iter().map(|entry| entry.value.as_str()).collect();
        lines.push(match names[..] {
            [only] => format!(
                "Register the app under the organization {only} (its settings, Developer settings, OAuth Apps). An app \
                 registered elsewhere needs an owner's approval, or nobody of {only} can register."
            ),
            _ => format!(
                "Register the app under one of the organizations {} (its settings, Developer settings, OAuth Apps). An \
                 app registered elsewhere needs an owner's approval, or nobody of that organization can register.",
                names.join(", ")
            ),
        });
    }
    let grant = grant_words(tx, &provider.grant).await?;
    lines.push(match (provider.registration, provider.restrictions.is_empty()) {
        (Registration::Closed, _) if added => format!(
            "Nobody may register through {} yet: the accounts that exist, and those a trust admits, sign in through it. \
             --registration open lets people register.",
            provider.name
        ),
        (Registration::Closed, _) if arguments.gives_grant() => {
            format!("Nobody new may register through {}; the accounts already registered are {grant}.", provider.name)
        }
        (Registration::Closed, _) => {
            format!("Nobody new may register through {}; the accounts already registered keep working.", provider.name)
        }
        (Registration::Open, true) => format!(
            "{} may now register and run code on every target that takes sessions. Before you share the address, read \
             \"Running a public control plane\": {PUBLIC_GUIDE}",
            capitalized(&anyone(provider))
        ),
        (Registration::Open, false) => format!("Only {} may now register, as {grant}.", who(provider)),
    });
    if provider.kind == Kind::Microsoft && provider.restrictions.tenants.len() > 1 {
        lines.push(
            "A guest of one of them must choose \"Sign-in options\", then \"Sign in to an organization\" on \
             Microsoft's page. With a single --tenant they need not."
                .to_owned(),
        );
    }
    if provider.kind == Kind::Google && !arguments.email_domain.values.is_empty() {
        let domains: Vec<&str> = provider.restrictions.email_domains.iter().map(|entry| entry.value.as_str()).collect();
        lines.push(format!(
            "A verified address at {} is not membership of its Google Workspace; --hosted-domain {} admits only that.",
            domains.join(", "),
            domains[0]
        ));
    }
    Ok(lines)
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// The ids the tenants and organizations in `arguments` are: those `kept` already holds, ignoring case, keep theirs
/// and the rest are asked of Microsoft and GitHub.
async fn resolved(
    http: &HttpClient,
    hosts: &ProviderHosts,
    kind: Kind,
    arguments: &ProviderArguments,
    kept: &Restrictions,
) -> Result<Result<Resolved, String>, Failure> {
    let held = |restriction: RestrictionKind, value: &str| {
        kept.of(restriction).iter().find(|entry| entry.value.eq_ignore_ascii_case(value)).and_then(|entry| entry.id.clone())
    };
    let mut found = Resolved::default();
    if kind == Kind::Microsoft {
        let values = match values_of(RestrictionKind::Tenant, &arguments.tenant) {
            Ok(values) => values,
            Err(why) => return Ok(Err(why)),
        };
        for tenant in values {
            if let Some(id) = held(RestrictionKind::Tenant, &tenant) {
                found.tenants.insert(tenant, id);
                continue;
            }
            match resolve_tenant(http, hosts, &tenant).await {
                Ok(id) => drop(found.tenants.insert(tenant, id)),
                Err(why) => return Ok(Err(why)),
            }
        }
    }
    if kind == Kind::Github {
        let values = match values_of(RestrictionKind::Organization, &arguments.organization) {
            Ok(values) => values,
            Err(why) => return Ok(Err(why)),
        };
        for login in values {
            if let Some(id) = held(RestrictionKind::Organization, &login) {
                found.organizations.insert(login, id);
                continue;
            }
            match resolve_organization(http, &hosts.github_api, &login).await {
                Ok(id) => drop(found.organizations.insert(login, id)),
                Err(why) => return Ok(Err(why)),
            }
        }
    }
    Ok(Ok(found))
}

/// Puts what the flags say of restrictions onto `restrictions`: a flag given replaces its list, its `--no-` form
/// empties it.
fn restricted(restrictions: &mut Restrictions, arguments: &ProviderArguments, found: &Resolved) -> Result<(), String> {
    for kind in RESTRICTIONS {
        let given = arguments.given(kind);
        if given.cleared {
            restrictions.of_mut(kind).clear();
        }
        if given.values.is_empty() {
            continue;
        }
        let entries = values_of(kind, given)?
            .into_iter()
            .map(|value| {
                let id = match kind {
                    RestrictionKind::Tenant => found.tenants.get(&value).cloned(),
                    RestrictionKind::Organization => found.organizations.get(&value).cloned(),
                    _ => None,
                };
                Entry { value, id }
            })
            .collect();
        *restrictions.of_mut(kind) = entries;
    }
    Ok(())
}

fn client_refusal(client_id: Option<&str>, client_secret: Option<&str>) -> Option<String> {
    let empty = |text: Option<&str>| text.is_some_and(|text| text.trim().is_empty());
    (empty(client_id) || client_secret.is_some_and(str::is_empty))
        .then(|| "--client-id and the client secret must not be empty".to_owned())
}

/// `identity-providers add`: the provider is asked before anything is written; the lines the command prints, or
/// why it is not added.
pub async fn add(
    store: &Store,
    keys: &crate::sealing::data_keys::DataKeys,
    http: &HttpClient,
    hosts: &ProviderHosts,
    address: &str,
    kind: Kind,
    arguments: &ProviderArguments,
) -> Result<Result<Vec<String>, String>, Failure> {
    let issuer = match (kind, arguments.issuer.as_deref()) {
        (Kind::Oidc, None) => return Ok(Err("--issuer is required for oidc.".to_owned())),
        (Kind::Oidc, Some(issuer)) => {
            if let Some(why) = crate::identity::providers::issuer_refusal(issuer) {
                return Ok(Err(why));
            }
            if issuer.trim_end_matches('/') == hosts.google {
                return Ok(Err(format!("{issuer} is Google: use identity-providers add google.")));
            }
            issuer.to_owned()
        }
        (_, Some(_)) => return Ok(Err(format!("--issuer is for oidc; {} has its own.", kind.as_str()))),
        (Kind::Google, None) => hosts.google.clone(),
        (Kind::Github, None) => hosts.github_issuer(),
        (Kind::Microsoft, None) => hosts.microsoft_issuer(),
    };
    let (Some(client_id), Some(secret)) = (arguments.client_id.as_deref(), arguments.client_secret.as_deref()) else {
        return Ok(Err("--client-id and --client-secret-file are required.".to_owned()));
    };
    if let Some(why) = client_refusal(Some(client_id), Some(secret)) {
        return Ok(Err(why));
    }
    let registration = match arguments.registration.as_deref().map(Registration::parse) {
        None => Registration::Closed,
        Some(Some(registration)) => registration,
        Some(None) => return Ok(Err("--registration must be open or closed".to_owned())),
    };
    let name = arguments.name.clone().unwrap_or_else(|| default_name(kind, &issuer)).trim().to_owned();
    if let Some(why) = name_refusal(&name).or_else(|| flag_refusal(kind, arguments)) {
        return Ok(Err(why));
    }
    if let Err(why) = ask(http, hosts, kind, &issuer).await {
        return Ok(Err(why));
    }
    let found = match resolved(http, hosts, kind, arguments, &Restrictions::default()).await? {
        Ok(found) => found,
        Err(why) => return Ok(Err(why)),
    };
    let secret = secret.to_owned();
    in_write!(store, tx => {
        let base = Grant { role: Role::Viewer, projects: Some(Vec::new()), stages: None };
        let grant = match grant_of_flags(&tx, arguments, &base).await? {
            Ok(grant) => grant,
            Err(why) => return Ok(Err(why)),
        };
        let mut restrictions = Restrictions::default();
        if let Err(why) = restricted(&mut restrictions, arguments, &found) {
            return Ok(Err(why));
        }
        let provider = Provider::new(&name, kind, &issuer, client_id, registration, grant, restrictions);
        if let Some(why) = grant_refusal(&provider, &[], true) {
            return Ok(Err(why));
        }
        let provider = match add_provider(&tx, keys, Written { provider, client_secret: Some(secret.clone()) }).await? {
            Ok(provider) => provider,
            Err(why) => return Ok(Err(why)),
        };
        Ok(Ok(said(&tx, &provider, arguments, true, address).await?))
    })
}

/// `identity-providers update`: what the flags say replaces what is kept. The provider is asked for nothing but the id
/// of a `--tenant` or `--organization` value it does not keep yet, so a provider that is down changes nothing else's
/// way; where that cannot be asked the whole update is refused and nothing is written.
pub async fn update(
    store: &Store,
    keys: &crate::sealing::data_keys::DataKeys,
    http: &HttpClient,
    hosts: &ProviderHosts,
    address: &str,
    name: &str,
    arguments: &ProviderArguments,
) -> Result<Result<Vec<String>, String>, Failure> {
    let kept = in_read!(store, tx => provider_by_name(&tx, name).await)?;
    let Some(kept) = kept else { return Ok(Err(format!("There is no provider {name}."))) };
    if let Some(why) = client_refusal(arguments.client_id.as_deref(), arguments.client_secret.as_deref()) {
        return Ok(Err(why));
    }
    if let Some(registration) = &arguments.registration {
        if Registration::parse(registration).is_none() {
            return Ok(Err("--registration must be open or closed".to_owned()));
        }
    }
    if let Some(why) = arguments.name.as_deref().and_then(name_refusal).or_else(|| flag_refusal(kept.kind, arguments)) {
        return Ok(Err(why));
    }
    let found = match resolved(http, hosts, kept.kind, arguments, &kept.restrictions).await? {
        Ok(found) => found,
        Err(why) => return Ok(Err(why)),
    };
    let id = kept.id.clone();
    in_write!(store, tx => {
        let Some(mut provider) = provider_by_id(&tx, &id).await? else {
            return Ok(Err(format!("There is no provider {}.", kept.name)));
        };
        let mut changed: Vec<&str> = Vec::new();
        if let Some(new_name) = &arguments.name {
            provider.name = new_name.trim().to_owned();
            changed.push("name");
        }
        if let Some(client_id) = &arguments.client_id {
            provider.client_id = client_id.clone();
            changed.push("clientId");
        }
        if arguments.client_secret.is_some() {
            changed.push("clientSecret");
        }
        if let Some(registration) = arguments.registration.as_deref().and_then(Registration::parse) {
            provider.registration = registration;
            changed.push("registration");
        }
        if let Err(why) = restricted(&mut provider.restrictions, arguments, &found) {
            return Ok(Err(why));
        }
        if RESTRICTIONS.iter().any(|kind| {
            let given = arguments.given(*kind);
            given.cleared || !given.values.is_empty()
        }) {
            changed.push("restrictions");
        }
        if arguments.gives_grant() {
            provider.grant = match grant_of_flags(&tx, arguments, &provider.grant).await? {
                Ok(grant) => grant,
                Err(why) => return Ok(Err(why)),
            };
            changed.push("grant");
        }
        let cleared: Vec<RestrictionKind> =
            RESTRICTIONS.into_iter().filter(|kind| arguments.given(*kind).cleared).collect();
        if let Some(why) = grant_refusal(&provider, &cleared, arguments.gives_grant()) {
            return Ok(Err(why));
        }
        let written = Written { provider, client_secret: arguments.client_secret.clone() };
        let provider = match update_provider(&tx, keys, written, &changed).await? {
            Ok(provider) => provider,
            Err(why) => return Ok(Err(why)),
        };
        Ok(Ok(said(&tx, &provider, arguments, false, address).await?))
    })
}

/// `identity-providers remove`: the line the command prints, or why nothing was removed.
pub async fn remove(store: &Store, name: &str) -> Result<Result<String, String>, Failure> {
    in_write!(store, tx => {
        let Some(provider) = provider_by_name(&tx, name).await? else {
            return Ok(Err(format!("There is no provider {name}.")));
        };
        remove_provider(&tx, &provider).await?;
        Ok(Ok(format!(
            "{} is off. The accounts made through it stay, signed out, and work again once it is added again.",
            provider.name
        )))
    })
}

/// `identity-providers list`: one line per provider in the order they were added, its columns aligned.
pub async fn listed(store: &Store) -> Result<Vec<String>, Failure> {
    let rows: Vec<[String; 6]> = in_read!(store, tx => {
        let mut rows = Vec::new();
        for provider in providers(&tx).await? {
            let limits = limits_of(&tx, &provider.grant).await?;
            let restrictions = [
                RestrictionKind::HostedDomain,
                RestrictionKind::Tenant,
                RestrictionKind::Organization,
                RestrictionKind::EmailDomain,
            ]
            .into_iter()
            .filter(|kind| !provider.restrictions.of(*kind).is_empty())
            .map(|kind| {
                let entries = provider.restrictions.of(kind);
                let values: Vec<&str> = entries.iter().map(|entry| entry.value.as_str()).collect();
                let plural = if entries.len() > 1 { "s" } else { "" };
                format!("{}{plural} {}", kind.words(), values.join(", "))
            })
            .collect::<Vec<_>>()
            .join("; ");
            rows.push([
                provider.name.clone(),
                provider.kind.as_str().to_owned(),
                provider.registration.as_str().to_owned(),
                restrictions,
                provider.grant.role.as_str().to_owned(),
                limits,
            ]);
        }
        Ok(rows)
    })?;
    let widths: Vec<usize> = (0..5)
        .map(|column| {
            let least = if column == 2 { "closed".len() } else { 0 };
            rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0).max(least)
        })
        .collect();
    Ok(rows
        .iter()
        .map(|row| {
            let mut line = String::new();
            for (column, width) in widths.iter().enumerate() {
                line.push_str(&format!("{:<width$}  ", row[column]));
            }
            line.push_str(&row[5]);
            line
        })
        .collect())
}

fn secret_of(file: &str) -> Result<String, StartRefusal> {
    let unread = |error: std::io::Error| StartRefusal::other(format!("{file} cannot be read: {error}"));
    let mut secret = String::new();
    if file == "-" {
        std::io::stdin().take(SECRET_FILE_BYTES).read_to_string(&mut secret).map_err(unread)?;
    } else {
        std::fs::File::open(file)
            .and_then(|opened| opened.take(SECRET_FILE_BYTES).read_to_string(&mut secret))
            .map_err(unread)?;
    }
    Ok(secret.trim().to_owned())
}

fn http_of(config: &Config) -> Result<HttpClient, StartRefusal> {
    Ok(HttpClient::tcp(Some(tls(config.certificates.as_deref())?), network_egress()))
}

fn print(lines: Vec<String>) {
    for line in lines {
        println!("{line}");
    }
}

pub async fn providers_add(config: &Config, kind: Kind, mut arguments: ProviderArguments) -> Result<(), StartRefusal> {
    if let Some(file) = arguments.client_secret_file.clone() {
        arguments.client_secret = Some(secret_of(&file)?);
    }
    let http = http_of(config)?;
    let Opened { store, host } = opened(config).await?;
    let done = async {
        let keys = keys_of(config, &store).await?;
        let hosts = ProviderHosts::default();
        Ok::<_, StartRefusal>(add(&store, &keys, &http, &hosts, &host.address, kind, &arguments).await?)
    };
    let done = done.await;
    store.close().await;
    print(done?.map_err(StartRefusal::other)?);
    Ok(())
}

pub async fn providers_update(config: &Config, name: &str, mut arguments: ProviderArguments) -> Result<(), StartRefusal> {
    if let Some(file) = arguments.client_secret_file.clone() {
        arguments.client_secret = Some(secret_of(&file)?);
    }
    let http = http_of(config)?;
    let Opened { store, host } = opened(config).await?;
    let done = async {
        let keys = keys_of(config, &store).await?;
        let hosts = ProviderHosts::default();
        Ok::<_, StartRefusal>(update(&store, &keys, &http, &hosts, &host.address, name, &arguments).await?)
    };
    let done = done.await;
    store.close().await;
    print(done?.map_err(StartRefusal::other)?);
    Ok(())
}

pub async fn providers_list(config: &Config) -> Result<(), StartRefusal> {
    let Opened { store, .. } = opened(config).await?;
    let lines = listed(&store).await;
    store.close().await;
    let lines = lines?;
    if lines.is_empty() {
        eprintln!("No identity provider is set; people sign in with a password or a sign-in code.");
    }
    print(lines);
    Ok(())
}

pub async fn providers_remove(config: &Config, name: &str) -> Result<(), StartRefusal> {
    let Opened { store, .. } = opened(config).await?;
    let removed = remove(&store, name).await;
    store.close().await;
    println!("{}", removed?.map_err(StartRefusal::other)?);
    Ok(())
}
