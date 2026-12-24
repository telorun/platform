//! Microsoft. Any account signs in, and each tenant has its own issuer, so an ID token is verified by the keys of
//! `common` and held to the issuer of the tenant it names. A person is told by `oid`, which an app registration does
//! not change, and Microsoft's address is dropped: it vouches for none. No Node twin.

use serde_json::Value;
use telorun_http_transport::http::StatusCode;
use telorun_http_transport::HttpClient;

use super::flow::{shown_name, Context, Facts, Identity};
use super::http::{get_json, Trouble};
use super::hosts::ProviderHosts;
use super::openid::{authorization_url, exchange_code, verified_claims, Expected};
use super::{Loaded, RestrictionKind};
use crate::identity::issuer_keys::IssuerSource;

/// The tenant a sign-in is sent to: the one tenant registration is narrowed to, else Microsoft's common sign-in.
fn authority(loaded: &Loaded) -> String {
    match &loaded.provider.restrictions.of(RestrictionKind::Tenant)[..] {
        [only] => only.id.clone().unwrap_or_else(|| only.value.clone()),
        _ => "common".to_owned(),
    }
}

pub fn begin(
    ctx: &Context<'_>,
    loaded: &Loaded,
    redirect_uri: &str,
    state: &str,
    nonce: &str,
    challenge: &str,
    select_account: bool,
) -> Result<String, Trouble> {
    let endpoint = format!("{}/{}/oauth2/v2.0/authorize", ctx.hosts.microsoft, authority(loaded));
    let mut more = vec![("scope", "openid profile"), ("nonce", nonce)];
    if select_account {
        more.push(("prompt", "select_account"));
    }
    authorization_url(&endpoint, &loaded.provider.client_id, redirect_uri, state, challenge, &more)
        .map_err(Trouble::Refused)
}

pub async fn identify(
    ctx: &Context<'_>,
    loaded: &Loaded,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
    nonce: &str,
) -> Result<Identity, Trouble> {
    let token_endpoint = format!("{}/{}/oauth2/v2.0/token", ctx.hosts.microsoft, authority(loaded));
    let provider = &loaded.provider;
    let id_token = exchange_code(ctx.http, &token_endpoint, &provider.client_id, &loaded.client_secret, code, redirect_uri, verifier).await?;
    let source = IssuerSource {
        issuer: ctx.hosts.microsoft_issuer(),
        jwks: None,
        ca: None,
        keys_url: Some(ctx.hosts.microsoft_keys()),
    };
    let expected = Expected { source: &source, client_id: &provider.client_id, nonce, now: ctx.now };
    let hosts = ctx.hosts;
    let tenant_issuer = |claims: &serde_json::Map<String, Value>| {
        let tenant = claims.get("tid").and_then(Value::as_str).filter(|tid| is_tenant_id(tid));
        tenant.map(|tid| hosts.microsoft_tenant_issuer(tid)).ok_or_else(|| "the ID token names no tenant".to_owned())
    };
    let mut claims = verified_claims(ctx.issuers, &expected, tenant_issuer, &id_token).await?;
    let text = |name: &str| claims.get(name).and_then(Value::as_str).filter(|value| !value.is_empty());
    let Some(subject) = text("oid").map(str::to_owned) else {
        return Err(Trouble::Refused("the ID token carries no 'oid'".to_owned()));
    };
    let issuer = text("iss").unwrap_or_default().to_owned();
    let facts = Facts {
        shown: text("name").or(text("preferred_username")).and_then(shown_name),
        tenant: text("tid").map(str::to_owned),
        ..Facts::default()
    };
    claims.remove("email");
    Ok(Identity { issuer, subject, claims, email: None, facts })
}

/// A tenant's id: a GUID.
pub fn is_tenant_id(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&groups).all(|(length, group)| {
            group.len() == *length && group.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
}

/// A tenant named by its id or a domain, resolved to its id through the issuer Microsoft names for it.
pub async fn resolve_tenant(http: &HttpClient, hosts: &ProviderHosts, tenant: &str) -> Result<String, String> {
    let url = format!("{}/{tenant}/v2.0/.well-known/openid-configuration", hosts.microsoft);
    let answer = get_json(http, &url).await?;
    if answer.status != StatusCode::OK {
        return Err(format!("{tenant} is no tenant of Microsoft: {url} answered {}", answer.status.as_u16()));
    }
    let issuer = answer.json.as_ref().and_then(|json| json.get("issuer")).and_then(Value::as_str);
    let prefix = format!("{}/", hosts.microsoft);
    let id = issuer
        .and_then(|issuer| issuer.strip_prefix(&prefix))
        .and_then(|rest| rest.strip_suffix("/v2.0"))
        .filter(|id| is_tenant_id(id));
    id.map(str::to_owned).ok_or_else(|| format!("{url} names no tenant"))
}
