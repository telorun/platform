//! GitHub. Its sign-in for OAuth apps gives no ID token, so a person is read from its API with the one access token
//! the authorization code is worth, which is deleted at GitHub once it was used: the person's approval of the app is
//! left. No Node twin.

use serde_json::{json, Map, Value};
use telorun_http_transport::http::{Method, StatusCode};
use telorun_http_transport::{Body, HttpClient, Request};

use super::flow::{shown_name, Context, Facts, Identity};
use super::http::{get_json, send, Answer, Trouble};
use super::openid::{authorization_url, endpoints_of, Endpoints};
use super::{Loaded, RestrictionKind};
use crate::bounds::GITHUB_MEMBERSHIP_PAGES;
use crate::identity::accounts::normalized_email;

const PAGE: usize = 100;

pub async fn endpoints(http: &HttpClient, metadata: &str, issuer: &str) -> Result<Endpoints, String> {
    let answer = get_json(http, metadata).await?;
    if answer.status != StatusCode::OK {
        return Err(format!("{metadata} answered {}", answer.status.as_u16()));
    }
    let Some(Value::Object(document)) = answer.json else { return Err(format!("{metadata} is not a JSON object")) };
    if document.get("issuer").and_then(Value::as_str) != Some(issuer) {
        return Err(format!("{metadata} names another issuer"));
    }
    endpoints_of(&document, metadata)
}

/// What GitHub is asked for, only as restrictions need it: nothing, `user:email` to read the person's addresses and
/// `read:org` their memberships.
fn scopes(loaded: &Loaded) -> String {
    let restrictions = &loaded.provider.restrictions;
    let mut scopes = Vec::new();
    if !restrictions.of(RestrictionKind::EmailDomain).is_empty() {
        scopes.push("user:email");
    }
    if !restrictions.of(RestrictionKind::Organization).is_empty() {
        scopes.push("read:org");
    }
    scopes.join(" ")
}

pub async fn begin(
    ctx: &Context<'_>,
    loaded: &Loaded,
    redirect_uri: &str,
    state: &str,
    challenge: &str,
    select_account: bool,
) -> Result<String, Trouble> {
    let endpoints = endpoints(ctx.http, &ctx.hosts.github_metadata(), &ctx.hosts.github_issuer())
        .await
        .map_err(Trouble::Unreachable)?;
    let scopes = scopes(loaded);
    let mut more: Vec<(&str, &str)> = if scopes.is_empty() { Vec::new() } else { vec![("scope", scopes.as_str())] };
    if select_account {
        more.push(("prompt", "select_account"));
    }
    let client_id = &loaded.provider.client_id;
    authorization_url(&endpoints.authorization, client_id, redirect_uri, state, challenge, &more)
        .map_err(Trouble::Refused)
}

pub async fn identify(
    ctx: &Context<'_>,
    loaded: &Loaded,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<Identity, Trouble> {
    let endpoints = endpoints(ctx.http, &ctx.hosts.github_metadata(), &ctx.hosts.github_issuer())
        .await
        .map_err(Trouble::Unreachable)?;
    let token = exchange(ctx.http, &endpoints.token, loaded, code, redirect_uri, verifier).await?;
    let person = person(ctx, loaded, &token).await;
    delete_token(ctx, loaded, &token).await;
    person
}

async fn exchange(
    http: &HttpClient,
    token_endpoint: &str,
    loaded: &Loaded,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> Result<String, Trouble> {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &loaded.provider.client_id)
        .append_pair("client_secret", &loaded.client_secret)
        .append_pair("code", code)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("code_verifier", verifier)
        .finish();
    let request = Request::builder()
        .method(Method::POST)
        .uri(token_endpoint)
        .header("accept", "application/json")
        .header("content-type", "application/x-www-form-urlencoded");
    let request =
        request.body(Body::from(form)).map_err(|_| Trouble::Refused("its token endpoint is not a URL".to_owned()))?;
    let answer = send(http, request, token_endpoint).await.map_err(Trouble::Unreachable)?;
    if answer.is_passing() {
        return Err(Trouble::Unreachable(format!("its token endpoint answered {}", answer.status.as_u16())));
    }
    let json = answer.json.as_ref();
    let text = |name: &str| json.and_then(|json| json.get(name)).and_then(Value::as_str);
    match (answer.status, text("access_token")) {
        (StatusCode::OK, Some(token)) if !token.is_empty() => Ok(token.to_owned()),
        _ => Err(Trouble::Refused(format!(
            "its token endpoint answered {} {}",
            answer.status.as_u16(),
            text("error").unwrap_or_default()
        ))),
    }
}

fn api_request(method: Method, url: &str, token: &str) -> Result<Request<Body>, Trouble> {
    Request::builder()
        .method(method)
        .uri(url)
        .header("accept", "application/vnd.github+json")
        .header("authorization", format!("Bearer {token}"))
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "telo-control-plane")
        .body(Body::empty())
        .map_err(|_| Trouble::Refused(format!("{url} is not a URL")))
}

/// What GitHub answered of the person's own account: `Unreachable` where it may answer otherwise later.
async fn api(http: &HttpClient, url: &str, token: &str) -> Result<Answer, Trouble> {
    let answer = send(http, api_request(Method::GET, url, token)?, url).await.map_err(Trouble::Unreachable)?;
    if answer.is_passing() {
        return Err(Trouble::Unreachable(format!("{url} answered {}", answer.status.as_u16())));
    }
    Ok(answer)
}

async fn person(ctx: &Context<'_>, loaded: &Loaded, token: &str) -> Result<Identity, Trouble> {
    let base = &ctx.hosts.github_api;
    let user_url = format!("{base}/user");
    let answer = api(ctx.http, &user_url, token).await?;
    let user = match (answer.status, answer.json) {
        (StatusCode::OK, Some(Value::Object(user))) => user,
        (status, _) => return Err(Trouble::Refused(format!("{user_url} answered {}", status.as_u16()))),
    };
    let Some(id) = user.get("id").and_then(Value::as_u64) else {
        return Err(Trouble::Refused(format!("{user_url} names no user id")));
    };
    let text = |name: &str| user.get(name).and_then(Value::as_str).filter(|value| !value.is_empty());
    let restrictions = &loaded.provider.restrictions;
    let mut facts = Facts { shown: text("login").or(text("name")).and_then(shown_name), ..Facts::default() };
    if !restrictions.of(RestrictionKind::EmailDomain).is_empty() {
        let emails = list(ctx.http, &format!("{base}/user/emails"), token).await?;
        let verified = emails.iter().filter(|email| email.get("verified").and_then(Value::as_bool) == Some(true));
        let addresses = verified.filter_map(|email| email.get("email").and_then(Value::as_str).and_then(normalized_email));
        facts.verified_emails = Some(addresses.collect());
    }
    if !restrictions.of(RestrictionKind::Organization).is_empty() {
        let memberships = list(ctx.http, &format!("{base}/user/memberships/orgs?state=active"), token).await?;
        let active = memberships.iter().filter(|member| member.get("state").and_then(Value::as_str) == Some("active"));
        let ids = active.filter_map(|member| member.get("organization")?.get("id")?.as_u64());
        facts.organizations = Some(ids.map(|id| id.to_string()).collect());
    }
    let subject = id.to_string();
    let claims = Map::from_iter([("sub".to_owned(), json!(subject))]);
    Ok(Identity { issuer: ctx.hosts.github_issuer(), subject, claims, email: None, facts })
}

/// Every entry of a list GitHub pages, up to what a person may hold. A 401, 403 or 404 is an empty list, which
/// admits nobody: GitHub says no to the app, and what it said is logged.
async fn list(http: &HttpClient, url: &str, token: &str) -> Result<Vec<Value>, Trouble> {
    let mut entries = Vec::new();
    let joined = if url.contains('?') { '&' } else { '?' };
    for page in 1..=GITHUB_MEMBERSHIP_PAGES {
        let answer = api(http, &format!("{url}{joined}per_page={PAGE}&page={page}"), token).await?;
        match (answer.status, answer.json) {
            (StatusCode::OK, Some(Value::Array(found))) => {
                let last = found.len() < PAGE;
                entries.extend(found);
                if last {
                    break;
                }
            }
            (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND, _) => {
                tracing::warn!(url, status = answer.status.as_u16(), "GitHub does not list what a restriction needs of the person");
                return Ok(Vec::new());
            }
            (status, _) => return Err(Trouble::Refused(format!("{url} answered {}", status.as_u16()))),
        }
    }
    Ok(entries)
}

/// Deletes the access token at GitHub, the person's approval of the app left. It was never stored; GitHub being
/// unable to delete it is told in the log, since the token is then GitHub's to expire.
async fn delete_token(ctx: &Context<'_>, loaded: &Loaded, token: &str) {
    let client_id = &loaded.provider.client_id;
    let url = format!("{}/applications/{client_id}/token", ctx.hosts.github_api);
    let encode = |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
    let basic = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", encode(client_id), encode(&loaded.client_secret)))
    };
    let request = Request::builder()
        .method(Method::DELETE)
        .uri(&url)
        .header("accept", "application/vnd.github+json")
        .header("authorization", format!("Basic {basic}"))
        .header("content-type", "application/json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "telo-control-plane")
        .body(Body::from(json!({ "access_token": token }).to_string()));
    let Ok(request) = request else {
        tracing::warn!("GitHub's token deletion is not a request");
        return;
    };
    match send(ctx.http, request, &url).await {
        Ok(answer) if answer.status == StatusCode::NO_CONTENT => {}
        Ok(answer) => tracing::warn!(status = answer.status.as_u16(), "GitHub did not delete the access token"),
        Err(why) => tracing::warn!(reason = %why, "GitHub's access token could not be deleted"),
    }
}

/// The login of an organization as GitHub keeps it, resolved to its id, which cannot be handed on.
pub async fn resolve_organization(http: &HttpClient, api: &str, login: &str) -> Result<String, String> {
    let url = format!("{api}/orgs/{login}");
    let request = Request::builder()
        .method(Method::GET)
        .uri(&url)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "telo-control-plane")
        .body(Body::empty())
        .map_err(|_| format!("{url} is not a URL"))?;
    let answer = send(http, request, &url).await?;
    match (answer.status, answer.json) {
        (StatusCode::OK, Some(json)) => json
            .get("id")
            .and_then(Value::as_u64)
            .map(|id| id.to_string())
            .ok_or_else(|| format!("{url} names no id")),
        (StatusCode::NOT_FOUND, _) => Err(format!("there is no organization {login} at GitHub ({url} answered 404)")),
        (status, _) => Err(format!("{url} answered {}", status.as_u16())),
    }
}
