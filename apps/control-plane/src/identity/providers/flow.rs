//! Signing a person in through a provider: where they are sent, and who the provider's answer says they are, as
//! one interface over the four types. No Node twin.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use telorun_http_transport::HttpClient;

use super::hosts::ProviderHosts;
pub use super::http::Trouble;
use super::openid::{self, Expected};
use super::{github, microsoft, Kind, Loaded, Provider};
use crate::bounds::SHOWN_NAME_CHARACTERS;
use crate::identity::accounts::normalized_email;
use crate::identity::issuer_keys::{IssuerKeys, IssuerSource};
use telorun_http_transport::http::StatusCode;

use super::http::get_json;

/// What a flow is asked through.
pub struct Context<'a> {
    pub http: &'a HttpClient,
    pub issuers: &'a IssuerKeys,
    pub hosts: &'a ProviderHosts,
    pub now: i64,
}

/// What a provider said of a person that registration is judged by and people are shown by. A fact that is none was
/// never asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Facts {
    /// Whom the provider names the person: shown, never matched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
    /// Google's `hd`: the Workspace the account belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosted_domain: Option<String>,
    /// The addresses the provider says are verified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_emails: Option<Vec<String>>,
    /// The tenant that issued the sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    /// The ids of the organizations the person is an active member of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organizations: Option<Vec<String>>,
}

/// A stranger's name for a person as it may be kept and printed: every control character (C0, C1, the line and
/// paragraph separators and the bidirectional controls) a space, cut to `SHOWN_NAME_CHARACTERS`; `None` for none left.
pub fn shown_name(text: &str) -> Option<String> {
    let bidirectional = |letter: char| matches!(letter, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let spaced = |letter: char| match letter.is_control() || matches!(letter, '\u{2028}' | '\u{2029}') || bidirectional(letter) {
        true => ' ',
        false => letter,
    };
    let shown: String = text.chars().take(SHOWN_NAME_CHARACTERS).map(spaced).collect();
    let shown = shown.trim();
    (!shown.is_empty()).then(|| shown.to_owned())
}

/// Who a provider says a person is.
#[derive(Debug)]
pub struct Identity {
    /// The issuer an account and a trust name.
    pub issuer: String,
    pub subject: String,
    /// What a trust is matched against.
    pub claims: Map<String, Value>,
    /// The address the provider verified, where one is kept at all: Microsoft's is dropped and GitHub's never kept.
    pub email: Option<String>,
    pub facts: Facts,
}

/// Where a person is sent to sign in at `loaded`'s provider, asked which account to use where `select_account` and
/// the provider honours that: Google, Microsoft and GitHub do, an `oidc` issuer where its metadata says so.
pub async fn begin(
    ctx: &Context<'_>,
    loaded: &Loaded,
    redirect_uri: &str,
    state: &str,
    nonce: &str,
    challenge: &str,
    select_account: bool,
) -> Result<String, Trouble> {
    let provider = &loaded.provider;
    match provider.kind {
        Kind::Google | Kind::Oidc => {
            let endpoints = openid::endpoints(ctx.http, &provider.issuer).await.map_err(Trouble::Unreachable)?;
            let mut more = vec![("scope", "openid email profile"), ("nonce", nonce)];
            if select_account && (provider.kind == Kind::Google || endpoints.selects_account) {
                more.push(("prompt", "select_account"));
            }
            openid::authorization_url(&endpoints.authorization, &provider.client_id, redirect_uri, state, challenge, &more)
                .map_err(Trouble::Refused)
        }
        Kind::Microsoft => microsoft::begin(ctx, loaded, redirect_uri, state, nonce, challenge, select_account),
        Kind::Github => github::begin(ctx, loaded, redirect_uri, state, challenge, select_account).await,
    }
}

/// Who the answer to a sign-in is of, its code exchanged and what the provider says verified.
pub async fn identify(
    ctx: &Context<'_>,
    loaded: &Loaded,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
    nonce: &str,
) -> Result<Identity, Trouble> {
    match loaded.provider.kind {
        Kind::Google | Kind::Oidc => identify_openid(ctx, loaded, code, redirect_uri, verifier, nonce).await,
        Kind::Microsoft => microsoft::identify(ctx, loaded, code, redirect_uri, verifier, nonce).await,
        Kind::Github => github::identify(ctx, loaded, code, redirect_uri, verifier).await,
    }
}

async fn identify_openid(
    ctx: &Context<'_>,
    loaded: &Loaded,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
    nonce: &str,
) -> Result<Identity, Trouble> {
    let provider = &loaded.provider;
    let endpoints = openid::endpoints(ctx.http, &provider.issuer).await.map_err(Trouble::Unreachable)?;
    let id_token = openid::exchange_code(
        ctx.http,
        &endpoints.token,
        &provider.client_id,
        &loaded.client_secret,
        code,
        redirect_uri,
        verifier,
    )
    .await?;
    let source = IssuerSource { issuer: provider.issuer.clone(), jwks: None, ca: None, keys_url: None };
    let expected = Expected { source: &source, client_id: &provider.client_id, nonce, now: ctx.now };
    let claims = openid::verified_claims(ctx.issuers, &expected, |_| Ok(provider.issuer.clone()), &id_token).await?;
    let text = |name: &str| claims.get(name).and_then(Value::as_str).filter(|value| !value.is_empty());
    let subject = text("sub").unwrap_or_default().to_owned();
    let verified = claims.get("email_verified").and_then(Value::as_bool) == Some(true);
    let email = text("email").filter(|_| verified).and_then(normalized_email);
    let facts = Facts {
        shown: text("name").or(text("preferred_username")).or(text("email")).and_then(shown_name),
        hosted_domain: (provider.kind == Kind::Google).then(|| text("hd").map(str::to_owned)).flatten(),
        verified_emails: Some(email.iter().cloned().collect()),
        ..Facts::default()
    };
    Ok(Identity { issuer: provider.issuer.clone(), subject, claims, email, facts })
}

/// Whether an answer carrying `iss` (RFC 9207) is of the authorization server the sign-in was sent to; one that
/// carries none is judged by the exchange alone.
pub fn answers_for(hosts: &ProviderHosts, provider: &Provider, iss: Option<&str>) -> bool {
    let Some(iss) = iss else { return true };
    match provider.kind {
        Kind::Google | Kind::Oidc => iss == provider.issuer,
        Kind::Github => iss == hosts.github_issuer(),
        // Microsoft's answers carry none; one that does names a tenant's.
        Kind::Microsoft => iss.starts_with(&format!("{}/", hosts.microsoft)),
    }
}

/// The provider is asked before anything is written: whether it can be signed in through. `Err` is why not.
pub async fn ask(http: &HttpClient, hosts: &ProviderHosts, kind: Kind, issuer: &str) -> Result<(), String> {
    let asked = match kind {
        Kind::Google | Kind::Oidc => openid::endpoints(http, issuer).await.map(drop),
        Kind::Github => github::endpoints(http, &hosts.github_metadata(), &hosts.github_issuer()).await.map(drop),
        Kind::Microsoft => {
            let url = format!("{}/common/v2.0/.well-known/openid-configuration", hosts.microsoft);
            match get_json(http, &url).await {
                Ok(answer) if answer.status == StatusCode::OK => Ok(()),
                Ok(answer) => Err(format!("{url} answered {}", answer.status.as_u16())),
                Err(why) => Err(why),
            }
        }
    };
    let what = kind.label().map_or_else(|| issuer.to_owned(), str::to_owned);
    asked.map_err(|why| format!("{what} cannot be used: {why}"))
}

pub use github::resolve_organization;
pub use microsoft::resolve_tenant;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_its_control_characters_spaced_and_is_cut() {
        let controls = "a\u{1b}[2J\u{85}b\u{2028}c\u{2029}d\u{202e}e\u{2066}f\u{200f}g\nh";
        assert_eq!(shown_name(controls).as_deref(), Some("a [2J b c d e f g h"));
        assert_eq!(shown_name("\u{7}\n "), None);
        let long = "é".repeat(SHOWN_NAME_CHARACTERS + 50);
        assert_eq!(shown_name(&long).map(|name| name.chars().count()), Some(SHOWN_NAME_CHARACTERS));
    }
}
