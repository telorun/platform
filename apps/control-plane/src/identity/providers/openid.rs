//! OpenID Connect: the discovery of an issuer, the authorization code flow with it and the verification of its ID
//! token. Google and every `oidc` provider are asked so; Microsoft's ID token is verified the same way beyond its
//! issuer. No Node twin.

use serde_json::{Map, Value};
use telorun_http_transport::http::{Method, StatusCode};
use telorun_http_transport::{Body, HttpClient, Request};
use url::Url;

use super::http::{get_json, send, Trouble};
use crate::bounds::{ISSUER_CLOCK_SKEW, SECOND};
use crate::identity::issuer_keys::{IssuerKeys, IssuerSource, VerificationFailure};
use crate::identity::jwt::{TokenRefusal, UnverifiedToken};

/// An issuer as it may be named: an https URL.
pub fn issuer_refusal(issuer: &str) -> Option<String> {
    match Url::parse(issuer) {
        Ok(url) if url.scheme() == "https" && url.query().is_none() && url.fragment().is_none() => None,
        _ => Some(format!("{issuer} is not an issuer: it is an https URL, as https://login.example.com")),
    }
}

/// The provider's endpoints, from its OpenID Connect discovery document.
pub struct Endpoints {
    pub authorization: String,
    pub token: String,
    /// Whether the issuer says it honours `prompt=select_account`.
    pub selects_account: bool,
}

pub async fn endpoints(http: &HttpClient, issuer: &str) -> Result<Endpoints, String> {
    let url = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
    let answer = get_json(http, &url).await?;
    if answer.status != StatusCode::OK {
        return Err(format!("{url} answered {}", answer.status.as_u16()));
    }
    let Some(Value::Object(document)) = answer.json else { return Err(format!("{url} is not a JSON object")) };
    if document.get("issuer").and_then(Value::as_str) != Some(issuer) {
        return Err(format!("{url} names another issuer"));
    }
    endpoints_of(&document, &url)
}

/// The authorization and token endpoints a metadata document names, each an https URL.
pub fn endpoints_of(document: &Map<String, Value>, url: &str) -> Result<Endpoints, String> {
    let endpoint = |name: &str| {
        let value = document.get(name).and_then(Value::as_str).filter(|value| value.starts_with("https://"));
        value.map(str::to_owned).ok_or_else(|| format!("{url} carries no https '{name}'"))
    };
    let selects_account = document
        .get("prompt_values_supported")
        .and_then(Value::as_array)
        .is_some_and(|values| values.iter().any(|value| value.as_str() == Some("select_account")));
    Ok(Endpoints { authorization: endpoint("authorization_endpoint")?, token: endpoint("token_endpoint")?, selects_account })
}

/// Where a person is sent: the endpoint with the parameters of an authorization code request with PKCE, and
/// `more` besides.
pub fn authorization_url(
    endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
    more: &[(&str, &str)],
) -> Result<String, String> {
    let mut url = Url::parse(endpoint).map_err(|_| "its authorization endpoint is not a URL".to_owned())?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("response_type", "code")
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("state", state)
            .append_pair("code_challenge", challenge)
            .append_pair("code_challenge_method", "S256");
        for (name, value) in more {
            pairs.append_pair(name, value);
        }
    }
    Ok(url.into())
}

/// The ID token a code is worth, asked of the provider as its client (`client_secret_basic`).
pub async fn exchange_code(
    http: &HttpClient,
    token_endpoint: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<String, Trouble> {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("code", code)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("code_verifier", verifier)
        .finish();
    let encode = |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
    let basic = base64_standard(&format!("{}:{}", encode(client_id), encode(client_secret)));
    let request = Request::builder()
        .method(Method::POST)
        .uri(token_endpoint)
        .header("accept", "application/json")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", format!("Basic {basic}"));
    let request =
        request.body(Body::from(form)).map_err(|_| Trouble::Refused("its token endpoint is not a URL".to_owned()))?;
    let answer = send(http, request, token_endpoint).await.map_err(Trouble::Unreachable)?;
    let error = answer.json.as_ref().and_then(|json| json.get("error")).and_then(Value::as_str).map(str::to_owned);
    if answer.is_passing() {
        return Err(Trouble::Unreachable(format!("its token endpoint answered {}", answer.status.as_u16())));
    }
    if answer.status != StatusCode::OK {
        let why = format!("its token endpoint answered {} {}", answer.status.as_u16(), error.unwrap_or_default());
        return Err(Trouble::Refused(why));
    }
    let token = answer.json.as_ref().and_then(|json| json.get("id_token")).and_then(Value::as_str);
    token.map(str::to_owned).ok_or_else(|| Trouble::Refused("its token endpoint gave no ID token".to_owned()))
}

fn base64_standard(text: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(text)
}

/// What an ID token must be of for a sign-in to take it.
pub struct Expected<'a> {
    pub source: &'a IssuerSource,
    pub client_id: &'a str,
    pub nonce: &'a str,
    pub now: i64,
}

/// An ID token's claims, once its signature, audience, time and nonce hold, and its issuer is `issuer`.
pub async fn verified_claims(
    issuers: &IssuerKeys,
    expected: &Expected<'_>,
    issuer: impl FnOnce(&Map<String, Value>) -> Result<String, String>,
    id_token: &str,
) -> Result<Map<String, Value>, Trouble> {
    let refused = Trouble::Refused;
    let token = UnverifiedToken::read(id_token).map_err(|TokenRefusal(why)| refused(why))?;
    match issuers.verify(expected.source, &token, expected.now).await {
        Ok(()) => {}
        Err(VerificationFailure::Refused(TokenRefusal(why))) => return Err(refused(why)),
        Err(VerificationFailure::Unavailable(unavailable)) => return Err(Trouble::Unreachable(unavailable.reason)),
    }
    let claims = token.claims;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    if text("iss") != Some(issuer(&claims).map_err(refused)?.as_str()) {
        return Err(refused("the ID token is of another issuer".to_owned()));
    }
    let for_us = match claims.get("aud") {
        Some(Value::String(one)) => one == expected.client_id,
        Some(Value::Array(several)) => several.iter().any(|one| one.as_str() == Some(expected.client_id)),
        _ => false,
    };
    if !for_us {
        return Err(refused("the ID token is for another client".to_owned()));
    }
    let expires_at = claims.get("exp").and_then(Value::as_f64).map(|seconds| (seconds * SECOND as f64) as i64);
    if !expires_at.is_some_and(|at| at > expected.now - ISSUER_CLOCK_SKEW) {
        return Err(refused("the ID token is over".to_owned()));
    }
    if text("nonce") != Some(expected.nonce) {
        return Err(refused("the ID token is not the answer to this sign-in".to_owned()));
    }
    if !text("sub").is_some_and(|subject| !subject.is_empty()) {
        return Err(refused("the ID token carries no 'sub'".to_owned()));
    }
    Ok(claims)
}
