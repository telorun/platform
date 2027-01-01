//! The control plane as the authorization server of its own accounts: sign-in, DPoP-bound tokens, their ends,
//! origins, the identity provider and devices.

mod support;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use aws_lc_rs::digest::{digest, SHA256};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde_json::{json, Value};
use base64::Engine;
use support::{text, workspace, Answered, Client, Options, Running};
use telo_control_plane::bounds::{DAY, MINUTE};
use telo_control_plane::identity::accounts::account_by_id;
use telo_control_plane::identity::providers::hosts::ProviderHosts;
use telo_control_plane::identity::providers::{provider_by_name, Kind};
use telo_control_plane::identity::sign_in_codes::create_sign_in_code;
use telo_control_plane::maintenance::Maintenance;
use telo_control_plane::provider_commands::{self, ProviderArguments};
use telo_control_plane::sealing::data_keys::SealedField;
use telo_control_plane::sign_in_commands::{
    add_user, block_user, listed_users, remove_user, reset_user, unblock_user, UserArguments,
};
use telorun_deploy_protocol::encode_base64url;
use telorun_http_transport::http::{Method, Request};
use telorun_http_transport::{Body, EgressPolicy, HttpClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

const VERIFIER: &str = "a-code-verifier-of-at-least-forty-three-characters";

fn challenge() -> String {
    encode_base64url(digest(&SHA256, VERIFIER.as_bytes()).as_ref())
}

fn form(fields: &[(&str, &str)]) -> String {
    let mut text = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in fields {
        text.append_pair(name, value);
    }
    text.finish()
}

/// A browser page of Studio, or the CLI: a DPoP key of its own and the nonce last given.
struct Studio<'a> {
    running: &'a Running,
    client: Client,
    key: EcdsaKeyPair,
    nonce: Mutex<Option<String>>,
}

/// What a sign-in gives.
struct Tokens {
    access: String,
    refresh: String,
}

impl<'a> Studio<'a> {
    fn new(running: &'a Running) -> Self {
        let key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
        Self { running, client: Client::of(&running.address), key, nonce: Mutex::new(None) }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.running.address)
    }

    /// A proof made now, by the store's clock.
    fn proof(&self, method: &str, url: &str, token: Option<&str>) -> String {
        let point = self.key.public_key().as_ref();
        let jwk = json!({ "kty": "EC", "crv": "P-256", "x": encode_base64url(&point[1..33]), "y": encode_base64url(&point[33..]) });
        let now = (telo_control_plane::instants::now() + self.running.ahead.load(Ordering::SeqCst)) / 1000;
        let mut claims =
            json!({ "htm": method, "htu": url, "iat": now, "jti": telo_control_plane::random::random_hex().unwrap() });
        if let Some(token) = token {
            claims["ath"] = json!(encode_base64url(digest(&SHA256, token.as_bytes()).as_ref()));
        }
        if let Some(nonce) = self.nonce.lock().unwrap().clone() {
            claims["nonce"] = json!(nonce);
        }
        let part = |value: Value| encode_base64url(value.to_string().as_bytes());
        let signed = format!("{}.{}", part(json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": jwk })), part(claims));
        let signature = self.key.sign(&SystemRandom::new(), signed.as_bytes()).unwrap();
        format!("{signed}.{}", encode_base64url(signature.as_ref()))
    }

    fn noted(&self, answer: &Answered) {
        if let Some(nonce) = answer.headers.get("dpop-nonce").and_then(|value| value.to_str().ok()) {
            *self.nonce.lock().unwrap() = Some(nonce.to_owned());
        }
    }

    async fn post(&self, path: &str, fields: &[(&str, &str)], headers: &[(&str, String)]) -> Answered {
        let mut request = Request::post(self.url(path)).header("content-type", "application/x-www-form-urlencoded");
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        self.client.send(request.body(form(fields).into()).unwrap()).await
    }

    async fn get(&self, path: &str, headers: &[(&str, String)]) -> Answered {
        let mut request = Request::get(self.url(path));
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        self.client.send(request.body(Body::empty()).unwrap()).await
    }

    /// A token request with a proof, made again once with the nonce a refusal gives.
    async fn token(&self, fields: &[(&str, &str)]) -> Answered {
        for _ in 0..2 {
            let proof = self.proof("POST", &self.url("/oauth/token"), None);
            let answer = self.post("/oauth/token", fields, &[("dpop", proof)]).await;
            self.noted(&answer);
            if answer.body["error"] != "use_dpop_nonce" {
                return answer;
            }
        }
        panic!("the nonce given was refused");
    }

    async fn refresh(&self, refresh: &str) -> Answered {
        let address = self.running.address.clone();
        self.token(&[
            ("grant_type", "refresh_token"),
            ("client_id", "studio"),
            ("refresh_token", refresh),
            ("resource", &address),
        ])
        .await
    }

    /// A deploy request with an access token and its proof, made again once with the nonce a refusal gives.
    async fn call(&self, path: &str, access: &str) -> Answered {
        for _ in 0..2 {
            let url = self.url(&format!("/deploy/v1/{path}"));
            let proof = self.proof("GET", &url, Some(access));
            let answer = self
                .get(&format!("/deploy/v1/{path}"), &[("authorization", format!("DPoP {access}")), ("dpop", proof)])
                .await;
            let retry = answer.status == 401 && answer.headers.contains_key("dpop-nonce");
            self.noted(&answer);
            if !retry {
                return answer;
            }
        }
        panic!("the nonce given was refused");
    }

    fn authorize_path(&self, redirect: &str, more: &[(&str, &str)]) -> String {
        let challenge = challenge();
        let mut fields = vec![
            ("response_type", "code"),
            ("client_id", "studio"),
            ("redirect_uri", redirect),
            ("state", "s1"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        for (name, value) in more {
            fields.retain(|(known, _)| known != name);
            fields.push((name, value));
        }
        fields.retain(|(_, value)| !value.is_empty());
        format!("/oauth/authorize?{}", form(&fields))
    }

    /// The authorization request kept for the sign-in page, by its id.
    async fn begun(&self, redirect: &str) -> String {
        let answer = self.get(&self.authorize_path(redirect, &[]), &[]).await;
        assert_eq!(answer.status, 303, "{}", String::from_utf8_lossy(&answer.bytes));
        let location = Url::parse(&location(&answer)).unwrap();
        assert_eq!(location.path(), "/sign-in");
        query(&location, "request").unwrap()
    }

    async fn exchange(&self, code: &str, redirect: &str) -> Answered {
        let address = self.running.address.clone();
        let fields = [
            ("grant_type", "authorization_code"),
            ("client_id", "studio"),
            ("code", code),
            ("redirect_uri", redirect),
            ("code_verifier", VERIFIER),
            ("resource", &address),
        ];
        self.token(&fields).await
    }

    /// Signed in on the page by `fields` (a sign-in code, or an email and a password), and the code exchanged.
    async fn signed_in(&self, fields: &[(&str, &str)]) -> Tokens {
        let redirect = self.url("/studio/callback");
        let request = self.begun(&redirect).await;
        let mut posted = vec![("request", request.as_str())];
        posted.extend_from_slice(fields);
        let answer = self.post("/sign-in", &posted, &[]).await;
        assert_eq!(answer.status, 303, "{}", String::from_utf8_lossy(&answer.bytes));
        let code = query(&Url::parse(&location(&answer)).unwrap(), "code").unwrap();
        let issued = self.exchange(&code, &redirect).await.ok();
        assert_eq!(issued["token_type"], "DPoP");
        assert_eq!(issued["expires_in"], 300);
        Tokens { access: text(&issued, "access_token"), refresh: text(&issued, "refresh_token") }
    }

    async fn owner(&self) -> Tokens {
        let code = create_sign_in_code(&self.running.host.store, &self.running.host.tokens).await.unwrap().code;
        self.signed_in(&[("code", &code)]).await
    }
}

fn location(answer: &Answered) -> String {
    answer.headers.get("location").and_then(|value| value.to_str().ok()).unwrap_or_default().to_owned()
}

fn query(url: &Url, name: &str) -> Option<String> {
    url.query_pairs().find(|(known, _)| known == name).map(|(_, value)| value.into_owned())
}

fn page_text(answer: &Answered) -> String {
    String::from_utf8_lossy(&answer.bytes).into_owned()
}

#[tokio::test]
async fn discovery_offers_the_authorization_server_first_and_its_metadata_says_how() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let address = running.address.clone();
    let discovery = studio.get("/.well-known/telo-deploy", &[("origin", "https://anyone.example".to_owned())]).await;
    assert_eq!(discovery.headers["access-control-allow-origin"], "*");
    let ways: Vec<&str> =
        discovery.body["authorization"].as_array().unwrap().iter().map(|way| way["type"].as_str().unwrap()).collect();
    assert_eq!(ways, ["oauth", "sign-in-code", "token", "id-token"]);
    let expected =
        json!({ "type": "oauth", "issuer": address, "clientId": "studio", "resource": address, "scopes": [] });
    assert_eq!(discovery.body["authorization"][0], expected);
    let metadata = studio.get("/.well-known/oauth-authorization-server", &[]).await.ok();
    assert_eq!(metadata["issuer"], json!(address));
    for (member, path) in [
        ("authorization_endpoint", "/oauth/authorize"),
        ("token_endpoint", "/oauth/token"),
        ("revocation_endpoint", "/oauth/revoke"),
        ("device_authorization_endpoint", "/oauth/device/code"),
        ("jwks_uri", "/oauth/jwks"),
    ] {
        assert_eq!(metadata[member], json!(format!("{address}{path}")), "{member}");
    }
    assert_eq!(metadata["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        metadata["grant_types_supported"],
        json!(["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:device_code"])
    );
    assert_eq!(metadata["dpop_signing_alg_values_supported"], json!(["ES256"]));
}

#[tokio::test]
async fn pkce_is_s256_only_and_a_code_works_once() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let redirect = studio.url("/studio/callback");
    for (more, error) in [
        (&[("code_challenge_method", "plain")][..], "invalid_request"),
        (&[("code_challenge", ""), ("code_challenge_method", "")][..], "invalid_request"),
        (&[("response_type", "token")][..], "unsupported_response_type"),
        (&[("resource", "https://elsewhere.example")][..], "invalid_target"),
    ] {
        let answer = studio.get(&studio.authorize_path(&redirect, more), &[]).await;
        assert_eq!(answer.status, 303, "{more:?}");
        let back = Url::parse(&location(&answer)).unwrap();
        assert_eq!(query(&back, "error").as_deref(), Some(error), "{more:?}");
        assert_eq!(query(&back, "state").as_deref(), Some("s1"));
        assert_eq!(query(&back, "iss"), Some(running.address.clone()));
    }
    let code = create_sign_in_code(&running.host.store, &running.host.tokens).await.unwrap().code;
    let request = studio.begun(&redirect).await;
    let answer = studio.post("/sign-in", &[("request", &request), ("code", &code)], &[]).await;
    let issued = query(&Url::parse(&location(&answer)).unwrap(), "code").unwrap();
    let address = running.address.clone();
    let wrong = [
        ("grant_type", "authorization_code"),
        ("client_id", "studio"),
        ("code", issued.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("code_verifier", "another-verifier-of-at-least-forty-three-characters"),
        ("resource", address.as_str()),
    ];
    assert_eq!(studio.token(&wrong).await.body["error"], "invalid_grant");
    // Taken by the try that failed.
    assert_eq!(studio.exchange(&issued, &redirect).await.body["error"], "invalid_grant");
}

#[tokio::test]
async fn every_token_is_bound_to_its_key() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let address = running.address.clone();
    let fields = [
        ("grant_type", "refresh_token"),
        ("client_id", "studio"),
        ("refresh_token", "trt_x"),
        ("resource", address.as_str()),
    ];
    let unproved = studio.post("/oauth/token", &fields, &[]).await;
    assert_eq!(unproved.body["error"], "invalid_dpop_proof");
    let unnonced = studio
        .post("/oauth/token", &fields, &[("dpop", studio.proof("POST", &studio.url("/oauth/token"), None))])
        .await;
    assert_eq!(unnonced.body["error"], "use_dpop_nonce");
    assert!(unnonced.headers.contains_key("dpop-nonce"));
    let tokens = studio.owner().await;
    let access = studio.call("access", &tokens.access).await.ok();
    assert_eq!(access["principal"]["type"], "user");
    assert_eq!(access["role"], "admin");
    let thief = Studio::new(&running);
    *thief.nonce.lock().unwrap() = studio.nonce.lock().unwrap().clone();
    assert_eq!(thief.refresh(&tokens.refresh).await.body["error"], "invalid_grant");
    let stolen = thief.call("access", &tokens.access).await;
    assert_eq!(stolen.refused(), (401, "unauthorized"));
    assert!(stolen.headers["www-authenticate"].to_str().unwrap().contains("invalid_token"));
    let bearer = studio.client.with_token(&tokens.access).get("access").await;
    assert_eq!(bearer.refused(), (401, "unauthorized"));
    let as_bearer = studio.client.with_token(&tokens.refresh).get("access").await;
    assert_eq!(as_bearer.refused(), (401, "unauthorized"));
}

#[tokio::test]
async fn a_refresh_token_is_never_rotated_so_concurrent_refreshes_both_succeed() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let tokens = studio.owner().await;
    studio.refresh(&tokens.refresh).await.ok();
    let (one, other) = tokio::join!(studio.refresh(&tokens.refresh), studio.refresh(&tokens.refresh));
    for answer in [one, other] {
        let answer = answer.ok();
        assert!(answer.get("refresh_token").is_none(), "{answer}");
        studio.call("access", &text(&answer, "access_token")).await.ok();
    }
}

#[tokio::test]
async fn a_refresh_token_ends_14_days_after_its_last_use_and_90_after_its_sign_in() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let kept = studio.owner().await;
    let idle = studio.owner().await;
    running.forward(13 * DAY);
    studio.refresh(&kept.refresh).await.ok();
    running.forward(DAY);
    assert_eq!(studio.refresh(&idle.refresh).await.body["error"], "invalid_grant");
    for days in [12, 13, 13, 13, 13] {
        running.forward(days * DAY);
        studio.refresh(&kept.refresh).await.ok();
    }
    running.forward(12 * DAY);
    assert_eq!(studio.refresh(&kept.refresh).await.body["error"], "invalid_grant");
}

#[tokio::test]
async fn signing_out_ends_the_sign_in_and_its_access_tokens_at_once() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let by_refresh = studio.owner().await;
    let by_access = studio.owner().await;
    for (token, tokens) in [(&by_refresh.refresh, &by_refresh), (&by_access.access, &by_access)] {
        studio.call("access", &tokens.access).await.ok();
        let revoked = studio.post("/oauth/revoke", &[("token", token), ("client_id", "studio")], &[]).await;
        assert_eq!(revoked.status, 200);
        assert_eq!(studio.call("access", &tokens.access).await.refused(), (401, "unauthorized"));
        assert_eq!(studio.refresh(&tokens.refresh).await.body["error"], "invalid_grant");
    }
    let unknown = studio.post("/oauth/revoke", &[("token", "anything"), ("client_id", "studio")], &[]).await;
    assert_eq!(unknown.status, 200);
}

#[tokio::test]
async fn studio_desktops_origins_are_admitted_with_no_origin_listed_and_cannot_be_listed() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    for desktop in ["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"] {
        let preflight = Request::builder()
            .method(Method::OPTIONS)
            .uri(studio.url("/oauth/token"))
            .header("origin", desktop)
            .header("access-control-request-method", "POST")
            .body(Body::empty())
            .unwrap();
        let preflight = studio.client.send(preflight).await;
        assert_eq!(preflight.status, 204, "{desktop}");
        assert_eq!(preflight.headers["access-control-allow-origin"], desktop);
        let credentialed = studio.get("/deploy/v1/access", &[("origin", desktop.to_owned())]).await;
        assert_ne!(credentialed.status, 403, "{desktop}");
        assert_eq!(credentialed.headers["access-control-allow-origin"], desktop);
        let state = tempfile::tempdir().unwrap();
        let config = telo_control_plane::config::Config::from_env(|name| match name {
            "TELO_CONTROL_PLANE_STATE_DIR" => Some(state.path().display().to_string()),
            "TELO_CONTROL_PLANE_PUBLIC_URL" => Some(running.address.clone()),
            _ => None,
        })
        .map_err(|error| error.0)
        .unwrap();
        let added = telo_control_plane::sign_in_commands::origins_add(&config, desktop).await.unwrap_err();
        assert_eq!(added.message, format!("{desktop} is Studio desktop's origin, which always may"));
        let removed = telo_control_plane::sign_in_commands::origins_remove(&config, desktop).await.unwrap_err();
        assert!(removed.message.contains("cannot be removed"), "{}", removed.message);
    }
}

#[tokio::test]
async fn an_unlisted_origin_gets_no_redirect_and_no_token_and_removing_one_ends_its_sign_ins() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let attacker = "https://studio.attacker.example";
    let refused = studio.get(&studio.authorize_path(&format!("{attacker}/callback"), &[]), &[]).await;
    assert_eq!(refused.status, 400);
    assert!(!refused.headers.contains_key("location"));
    assert_eq!(refused.headers["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"), true);
    let from_attacker =
        studio.post("/oauth/token", &[("client_id", "studio")], &[("origin", attacker.to_owned())]).await;
    assert_eq!(from_attacker.refused(), (403, "origin_not_allowed"));
    assert!(!from_attacker.headers.contains_key("access-control-allow-origin"));
    let deploy = studio.get("/deploy/v1/access", &[("origin", attacker.to_owned())]).await;
    assert_eq!(deploy.refused(), (403, "origin_not_allowed"));

    let listed = "https://studio.example.org";
    telo_control_plane::in_write!(&running.host.store, tx => {
        telo_control_plane::identity::origins::add_origin(&tx, listed).await.map(drop)
    })
    .unwrap();
    let preflight = Request::builder()
        .method(Method::OPTIONS)
        .uri(studio.url("/oauth/token"))
        .header("origin", listed)
        .header("access-control-request-method", "POST")
        .body(Body::empty())
        .unwrap();
    let preflight = studio.client.send(preflight).await;
    assert_eq!(preflight.status, 204);
    assert_eq!(preflight.headers["access-control-allow-origin"], listed);
    assert!(preflight.headers["access-control-allow-headers"].to_str().unwrap().contains("DPoP"));
    assert!(preflight.headers["access-control-allow-headers"].to_str().unwrap().contains("Last-Event-ID"));
    assert!(!preflight.headers.contains_key("access-control-allow-credentials"));
    let redirect = format!("{listed}/callback");
    let request = studio.begun(&redirect).await;
    let code = create_sign_in_code(&running.host.store, &running.host.tokens).await.unwrap().code;
    let answer = studio.post("/sign-in", &[("request", &request), ("code", &code)], &[]).await;
    assert!(location(&answer).starts_with(&redirect), "{}", location(&answer));
    let code = query(&Url::parse(&location(&answer)).unwrap(), "code").unwrap();
    let issued = studio.exchange(&code, &redirect).await.ok();
    let (access, refresh) = (text(&issued, "access_token"), text(&issued, "refresh_token"));
    telo_control_plane::in_write!(&running.host.store, tx => {
        telo_control_plane::identity::origins::remove_origin(&tx, listed).await.map(drop)
    })
    .unwrap();
    assert_eq!(studio.call("access", &access).await.refused(), (401, "unauthorized"));
    assert_eq!(studio.refresh(&refresh).await.body["error"], "invalid_grant");
}

/// A password account's link, used to set its password.
async fn with_password(running: &Running, studio: &Studio<'_>, email: &str, role: &str, password: &str) -> String {
    let invite = invited(running, email, role).await;
    let set = studio
        .post("/sign-in", &[("invite", &invite), ("password", password), ("password_again", password)], &[])
        .await;
    assert_eq!(set.status, 200, "{}", page_text(&set));
    invite
}

/// A password account `users add` makes, and its set-password link's token.
async fn invited(running: &Running, email: &str, role: &str) -> String {
    let arguments = UserArguments { email: email.to_owned(), role: Some(role.to_owned()), ..UserArguments::default() };
    add_user(&running.host.store, &running.host.tokens, &arguments).await.unwrap().unwrap().token
}

/// Where Studio opening a set-password link is sent: the page, with the authorization begun and the link's token.
async fn begun_with(studio: &Studio<'_>, redirect: &str, invite: &str) -> Url {
    let answer = studio.get(&studio.authorize_path(redirect, &[("invite", invite)]), &[]).await;
    assert_eq!(answer.status, 303, "{}", page_text(&answer));
    let at = Url::parse(&location(&answer)).unwrap();
    assert_eq!((at.path(), query(&at, "invite").as_deref()), ("/sign-in", Some(invite)));
    at
}

async fn page_at(studio: &Studio<'_>, at: &Url) -> Answered {
    studio.get(&format!("{}?{}", at.path(), at.query().unwrap()), &[]).await
}

/// The set-password form sent, with the authorization `at` names.
async fn password_set(studio: &Studio<'_>, at: &Url, password: &str, again: &str) -> Answered {
    let (request, invite) = (query(at, "request").unwrap(), query(at, "invite").unwrap());
    studio
        .post(
            "/sign-in",
            &[("request", &request), ("invite", &invite), ("password", password), ("password_again", again)],
            &[],
        )
        .await
}

/// Where **Open Studio** leads on a page; `None` where it has no such button.
fn opens_studio(page: &str) -> Option<&str> {
    let (_, rest) = page.split_once("<a class=\"button\" href=\"")?;
    rest.split_once("\">Open Studio</a>").map(|(href, _)| href)
}

// codeql[rust/hard-coded-cryptographic-value] a test's password.
const PASSWORD: &str = "correct horse battery staple";

#[tokio::test]
async fn a_set_password_link_opened_in_studio_sets_the_password_and_signs_in_as_that_account() {
    for own_host in [None, Some("https://studio.example.org")] {
        let mut options = Options::default();
        options.variables.extend(own_host.map(|url| ("TELO_CONTROL_PLANE_STUDIO_URL", url.to_owned())));
        let running = Running::start(options).await.unwrap();
        let studio = Studio::new(&running);
        let invite = invited(&running, "ana@example.com", "viewer").await;
        let redirect = format!("{}/", own_host.unwrap_or(&running.address));
        let at = begun_with(&studio, &redirect, &invite).await;
        let shown = page_at(&studio, &at).await;
        let page = page_text(&shown);
        assert_eq!(shown.status, 200);
        assert!(!shown.headers.contains_key("set-cookie"));
        let words = "<p>Choose the password ana@example.com signs in with. You are then signed in to localhost as \
                     ana@example.com; any other sign-in to it in this browser ends.</p>";
        assert!(page.contains(words) && page.contains(">Set password and sign in</button>"), "{page}");
        // codeql[rust/hard-coded-cryptographic-value] a test of the length rule.
        for (password, again, why) in [(PASSWORD, "another", "The two passwords differ."), ("short", "short", "12")] {
            let refused = password_set(&studio, &at, password, again).await;
            let page = page_text(&refused);
            assert_eq!(refused.status, 400, "{page}");
            assert!(page.split("role=\"alert\">").nth(1).unwrap().split("</p>").next().unwrap().contains(why), "{page}");
            for name in ["request", "invite"] {
                let field = format!("name=\"{name}\" value=\"{}\"", query(&at, name).unwrap());
                assert!(page.contains(&field), "{field}: {page}");
            }
        }
        let answer = password_set(&studio, &at, PASSWORD, PASSWORD).await;
        assert_eq!(answer.status, 303, "{}", page_text(&answer));
        let back = Url::parse(&location(&answer)).unwrap();
        assert!(back.as_str().starts_with(&redirect), "{back}");
        assert_eq!(query(&back, "state").as_deref(), Some("s1"));
        let issued = studio.exchange(&query(&back, "code").unwrap(), &redirect).await.ok();
        let who = studio.call("access", &text(&issued, "access_token")).await.ok();
        assert_eq!((&who["principal"]["name"], &who["role"]), (&json!("ana@example.com"), &json!("viewer")), "{who}");
        // Single use, whichever authorization it comes with.
        let again = begun_with(&studio, &redirect, &invite).await;
        assert_eq!(password_set(&studio, &again, PASSWORD, PASSWORD).await.status, 410);
        studio.signed_in(&[("email", "ana@example.com"), ("password", PASSWORD)]).await;
    }
}

#[tokio::test]
async fn a_set_password_link_whose_authorization_is_over_still_sets_the_password() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let request = studio.begun(&studio.url("/")).await;
    running.forward(10 * MINUTE);
    let invite = invited(&running, "ana@example.com", "viewer").await;
    running.forward(6 * MINUTE);
    let at = Url::parse(&studio.url(&format!("/sign-in?{}", form(&[("request", &request), ("invite", &invite)])))).unwrap();
    let page = page_text(&page_at(&studio, &at).await);
    assert!(page.contains("<p>Choose the password ana@example.com signs in with.</p>"), "{page}");
    assert!(page.contains(">Set password</button>"), "{page}");
    let set = password_set(&studio, &at, PASSWORD, PASSWORD).await;
    assert_eq!(set.status, 200);
    assert!(page_text(&set).contains("<h1>Your password is set</h1>"), "{}", page_text(&set));
    studio.signed_in(&[("email", "ana@example.com"), ("password", PASSWORD)]).await;
}

#[tokio::test]
async fn the_page_of_a_set_password_and_of_a_used_link_open_studio_where_it_is_served() {
    let own_host = ("TELO_CONTROL_PLANE_STUDIO_URL", "https://studio.example.org");
    let off = ("TELO_CONTROL_PLANE_STUDIO_ENABLED", "false");
    for (variable, embedded) in [(None, true), (Some(own_host), true), (Some(off), true), (None, false), (Some(own_host), false)] {
        let mut options = Options { studio_embedded: Some(embedded), ..Options::default() };
        options.variables.extend(variable.map(|(name, value)| (name, value.to_owned())));
        let running = Running::start(options).await.unwrap();
        let studio = Studio::new(&running);
        let invite = invited(&running, "ana@example.com", "admin").await;
        let fields = [("invite", invite.as_str()), ("password", PASSWORD), ("password_again", PASSWORD)];
        let set = studio.post("/sign-in", &fields, &[]).await;
        let used = studio.get(&format!("/sign-in?invite={invite}"), &[]).await;
        assert_eq!((set.status, used.status), (200, 410));
        let own = format!("{}/", running.address);
        let expected = match variable {
            _ if !embedded => None,
            None => Some(own.as_str()),
            Some(given) if given == own_host => Some("https://studio.example.org/"),
            Some(_) => None,
        };
        let (set, used) = (page_text(&set), page_text(&used));
        assert_eq!((opens_studio(&set), opens_studio(&used)), (expected, expected), "{set} {used}");
        assert!(used.contains("If you just set it, sign in with it."), "{used}");
        assert_eq!(set.contains("Studio desktop"), expected.is_none(), "{set}");
    }
}

#[tokio::test]
async fn a_set_password_link_of_another_control_plane_is_refused() {
    let (running, other) = (Running::sqlite().await, Running::sqlite().await);
    let studio = Studio::new(&running);
    invited(&running, "ana@example.com", "viewer").await;
    let foreign = invited(&other, "ana@example.com", "admin").await;
    let at = begun_with(&studio, &studio.url("/"), &foreign).await;
    assert_eq!(page_at(&studio, &at).await.status, 410);
    assert_eq!(password_set(&studio, &at, PASSWORD, PASSWORD).await.status, 410);
}

#[tokio::test]
async fn a_blocked_account_s_set_password_link_signs_nobody_in() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let invite = invited(&running, "ana@example.com", "viewer").await;
    block_user(&running.host.store, "ana@example.com").await.unwrap().unwrap();
    let at = begun_with(&studio, &studio.url("/"), &invite).await;
    let answer = password_set(&studio, &at, PASSWORD, PASSWORD).await;
    assert_eq!((answer.status, location(&answer).as_str()), (403, ""));
    assert!(page_text(&answer).contains("<p>Your account on localhost is blocked.</p>"), "{}", page_text(&answer));
}

#[tokio::test]
async fn an_invite_works_once_for_15_minutes_and_removing_the_user_ends_every_sign_in() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    // codeql[rust/hard-coded-cryptographic-value] a test's password.
    let password = "correct horse battery staple";
    let invite = with_password(&running, &studio, "Ana@Example.com", "deployer", password).await;
    let again = studio
        .post("/sign-in", &[("invite", &invite), ("password", password), ("password_again", password)], &[])
        .await;
    assert_eq!(again.status, 410);
    let late = UserArguments {
        email: "bo@example.com".to_owned(),
        role: Some("viewer".to_owned()),
        ..UserArguments::default()
    };
    let invited = add_user(&running.host.store, &running.host.tokens, &late).await.unwrap().unwrap();
    running.forward(15 * MINUTE);
    assert_eq!(studio.get(&format!("/sign-in?invite={}", invited.token), &[]).await.status, 410);
    let lines = listed_users(&running.host.store).await.unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with("acc_") && lines[0].contains("ana@example.com") && lines[0].contains("deployer") && lines[0].ends_with("password set")
    );
    assert!(
        lines[1].contains("bo@example.com")
            && lines[1].contains("all projects")
            && lines[1].ends_with("invited, link expired")
    );
    let tokens = studio.signed_in(&[("email", "ana@example.com"), ("password", password)]).await;
    let access = studio.call("access", &tokens.access).await.ok();
    assert_eq!(
        (access["role"].as_str(), access["principal"]["name"].as_str()),
        (Some("deployer"), Some("ana@example.com"))
    );
    assert_eq!(remove_user(&running.host.store, "ana@example.com").await.unwrap().ok().as_deref(), Some("ana@example.com"));
    assert_eq!(studio.call("access", &tokens.access).await.refused(), (401, "unauthorized"));
    assert_eq!(studio.refresh(&tokens.refresh).await.body["error"], "invalid_grant");
}

#[tokio::test]
async fn failed_passwords_of_an_account_wait_longer_each_time() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    // codeql[rust/hard-coded-cryptographic-value] a test's password.
    let password = "correct horse battery staple";
    with_password(&running, &studio, "ana@example.com", "viewer", password).await;
    let redirect = studio.url("/studio/callback");
    let request = studio.begun(&redirect).await;
    let attempt = |password: &'static str| {
        let request = request.clone();
        let studio = &studio;
        async move {
            studio
                .post("/sign-in", &[("request", &request), ("email", "ana@example.com"), ("password", password)], &[])
                .await
        }
    };
    for _ in 0..4 {
        assert_eq!(attempt("wrong password!!").await.status, 401);
    }
    let waiting = attempt("correct horse battery staple").await;
    assert!(page_text(&waiting).contains("Try again in 2 seconds"), "{}", page_text(&waiting));
    running.forward(2000);
    assert_eq!(attempt("correct horse battery staple").await.status, 303);
}

/// The providers' vendors as one fake of the test's own, over TLS by its own authority: an OpenID Connect issuer, and
/// the parts of Google, GitHub and Microsoft a sign-in asks, each answered by the origin it is served at.
struct Provider {
    origin: String,
    key: EcdsaKeyPair,
    ca: String,
    /// The claims the next ID token carries.
    claims: Arc<Mutex<Value>>,
    /// What GitHub's `GET /user` is answered with: a status and the user.
    github_user: Mutex<(u16, Value)>,
    /// What GitHub's lists answer.
    github_emails: Mutex<Value>,
    github_organizations: Mutex<Value>,
    /// The status GitHub's lists answer with where it is not 200.
    github_list_status: Mutex<u16>,
    /// The organizations GitHub knows by login, and their ids.
    github_logins: Mutex<Vec<(String, u64)>>,
    /// Whether every request is answered `503`.
    down: Mutex<bool>,
    /// Every request taken: its method, path and, of those that carry one, its credential or body.
    seen: Mutex<Vec<String>>,
    /// Where the next exchange of a code is held: it tells it was reached, and waits to be let go.
    hold: Mutex<Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>,
}

const TENANT: &str = "11111111-1111-1111-1111-111111111111";
const OTHER_TENANT: &str = "22222222-2222-2222-2222-222222222222";

/// The tenant a Microsoft sign-in path names, by its id or a domain of it.
fn tenant_of(segment: &str) -> Option<&str> {
    match segment {
        "acme.example" => Some(TENANT),
        "other.example" => Some(OTHER_TENANT),
        TENANT | OTHER_TENANT => Some(segment),
        "common" => Some("common"),
        _ => None,
    }
}

impl Provider {
    async fn start() -> Arc<Self> {
        let certificate_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let certificate =
            rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap().self_signed(&certificate_key).unwrap();
        let der = rustls::pki_types::PrivateKeyDer::try_from(certificate_key.serialize_der()).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(telo_control_plane::outbound::provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], der)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("https://localhost:{}", listener.local_addr().unwrap().port());
        let provider = Arc::new(Self {
            origin,
            key: EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap(),
            ca: certificate.pem(),
            claims: Arc::new(Mutex::new(json!({}))),
            github_user: Mutex::new((200, json!({ "id": 583231, "login": "octocat" }))),
            github_emails: Mutex::new(json!([{ "email": "Octo@Acme.com", "verified": true, "primary": true }])),
            github_organizations: Mutex::new(json!([{ "state": "active", "organization": { "id": 1234, "login": "acme" } }])),
            github_list_status: Mutex::new(200),
            github_logins: Mutex::new(vec![("acme".to_owned(), 1234), ("beta".to_owned(), 5678)]),
            down: Mutex::new(false),
            seen: Mutex::new(Vec::new()),
            hold: Mutex::new(None),
        });
        let serving = Arc::clone(&provider);
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let Ok(mut stream) = acceptor.accept(stream).await else { continue };
                let (method, target, credential, body) = read_request(&mut stream).await;
                let held = if method == "POST" && target.ends_with("/token") { serving.hold.lock().unwrap().take() } else { None };
                if let Some((reached, released)) = held {
                    reached.notify_one();
                    released.notified().await;
                }
                let (status, body) = serving.answer(&method, &target, &credential, &body);
                let answer =
                    format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(answer.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        provider
    }

    /// Where Google, GitHub and Microsoft are asked in a test that serves this fake in their place.
    fn hosts(&self) -> ProviderHosts {
        ProviderHosts {
            google: self.origin.clone(),
            microsoft: self.origin.clone(),
            github: self.origin.clone(),
            github_api: self.origin.clone(),
        }
    }

    fn answer(&self, method: &str, target: &str, credential: &str, body: &str) -> (&'static str, String) {
        let path = target.split('?').next().unwrap_or("");
        let origin = &self.origin;
        let mut seen = format!("{method} {path}");
        if method == "DELETE" || path.ends_with("/token") || path.ends_with("/access_token") {
            seen.push_str(&format!(" {credential} {body}"));
        }
        self.seen.lock().unwrap().push(seen);
        if *self.down.lock().unwrap() {
            return ("503 Service Unavailable", String::new());
        }
        let ok = |body: Value| ("200 OK", body.to_string());
        let first = path.trim_start_matches('/').split('/').next().unwrap_or("");
        if let Some(rest) = path.strip_suffix("/v2.0/.well-known/openid-configuration") {
            return match tenant_of(rest.trim_start_matches('/')) {
                Some(tenant) => ok(json!({ "issuer": format!("{origin}/{tenant}/v2.0") })),
                None => ("400 Bad Request", "{}".to_owned()),
            };
        }
        if let Some(prefix) = path.strip_suffix("/.well-known/openid-configuration") {
            if prefix == "/down" {
                return ("503 Service Unavailable", String::new());
            }
            let issuer = format!("{origin}{prefix}");
            return ok(json!({
                "issuer": issuer, "jwks_uri": format!("{origin}/keys"),
                "authorization_endpoint": format!("{origin}/authorize"), "token_endpoint": format!("{origin}/token"),
            }));
        }
        match (method, path) {
            (_, "/keys" | "/common/discovery/v2.0/keys") => ok(self.jwks()),
            ("POST", "/token") => ok(json!({ "id_token": self.id_token(), "token_type": "Bearer" })),
            ("POST", path) if path.ends_with("/oauth2/v2.0/token") && tenant_of(first).is_some() => {
                ok(json!({ "id_token": self.id_token(), "token_type": "Bearer" }))
            }
            (_, "/.well-known/oauth-authorization-server/login/oauth") => ok(json!({
                "issuer": format!("{origin}/login/oauth"),
                "authorization_endpoint": format!("{origin}/login/oauth/authorize"),
                "token_endpoint": format!("{origin}/login/oauth/access_token"),
            })),
            ("POST", "/login/oauth/access_token") => ok(json!({ "access_token": "gho_token", "token_type": "bearer" })),
            ("GET", "/user" | "/user/emails" | "/user/memberships/orgs") if credential != "Bearer gho_token" => {
                ("401 Unauthorized", "{}".to_owned())
            }
            ("GET", "/user") => {
                let (status, user) = self.github_user.lock().unwrap().clone();
                match status {
                    200 => ok(user),
                    503 => ("503 Service Unavailable", "{}".to_owned()),
                    _ => ("403 Forbidden", "{}".to_owned()),
                }
            }
            ("GET", "/user/emails" | "/user/memberships/orgs") if *self.github_list_status.lock().unwrap() == 403 => {
                ("403 Forbidden", "{}".to_owned())
            }
            ("GET", "/user/emails" | "/user/memberships/orgs") if *self.github_list_status.lock().unwrap() == 503 => {
                ("503 Service Unavailable", "{}".to_owned())
            }
            ("GET", "/user/emails") => ok(self.github_emails.lock().unwrap().clone()),
            ("GET", "/user/memberships/orgs") => ok(self.github_organizations.lock().unwrap().clone()),
            ("DELETE", path) if path.starts_with("/applications/") && path.ends_with("/token") => {
                ("204 No Content", String::new())
            }
            ("GET", path) if path.starts_with("/orgs/") => {
                let login = path.trim_start_matches("/orgs/");
                match self.github_logins.lock().unwrap().iter().find(|(known, _)| known == login) {
                    Some((_, id)) => ok(json!({ "id": id })),
                    None => ("404 Not Found", String::new()),
                }
            }
            _ => ("404 Not Found", String::new()),
        }
    }

    fn jwks(&self) -> Value {
        let point = self.key.public_key().as_ref();
        json!({ "keys": [{ "kty": "EC", "crv": "P-256", "kid": "k", "x": encode_base64url(&point[1..33]), "y": encode_base64url(&point[33..]) }] })
    }

    fn id_token(&self) -> String {
        let now = telo_control_plane::instants::now() / 1000;
        let mut claims = json!({ "iss": self.origin, "aud": "telo", "exp": now + 300, "iat": now });
        claims.as_object_mut().unwrap().extend(self.claims.lock().unwrap().as_object().unwrap().clone());
        let part = |value: Value| encode_base64url(value.to_string().as_bytes());
        let signed = format!("{}.{}", part(json!({ "alg": "ES256", "kid": "k" })), part(claims));
        let signature = self.key.sign(&SystemRandom::new(), signed.as_bytes()).unwrap();
        format!("{signed}.{}", encode_base64url(signature.as_ref()))
    }

    fn was_asked(&self, what: &str) -> bool {
        self.seen.lock().unwrap().iter().any(|seen| seen.contains(what))
    }
}

/// A request's method, target, `authorization` and body, once all of it has arrived.
async fn read_request<S: AsyncReadExt + Unpin>(stream: &mut S) -> (String, String, String, String) {
    let mut bytes = Vec::new();
    let mut chunk = vec![0; 16384];
    let head_end = loop {
        if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
        let read = stream.read(&mut chunk).await.unwrap_or(0);
        if read == 0 {
            break bytes.len();
        }
        bytes.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&bytes[..head_end.min(bytes.len())]).into_owned();
    let header = |name: &str| {
        head.lines()
            .find_map(|line| line.to_ascii_lowercase().strip_prefix(&format!("{name}:")).map(|_| line[name.len() + 1..].trim().to_owned()))
            .unwrap_or_default()
    };
    let length: usize = header("content-length").parse().unwrap_or(0);
    while bytes.len() < head_end + 4 + length {
        let read = stream.read(&mut chunk).await.unwrap_or(0);
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or("").to_owned(), first.next().unwrap_or("").to_owned());
    let body = String::from_utf8_lossy(bytes.get(head_end + 4..).unwrap_or(&[])).into_owned();
    (method, target, header("authorization"), body)
}

/// A control plane that asks the fakes, which it trusts, where it asks Google, GitHub and Microsoft.
struct World {
    running: Running,
    http: HttpClient,
    hosts: ProviderHosts,
    certificates: std::path::PathBuf,
    database: Option<String>,
    terms: Option<std::path::PathBuf>,
    _directories: (tempfile::TempDir, tempfile::TempDir),
}

fn options_of(
    state: &std::path::Path,
    certificates: &std::path::Path,
    hosts: &ProviderHosts,
    database: Option<String>,
    terms: Option<&std::path::Path>,
) -> Options {
    let mut options = Options {
        state: Some(state.to_owned()),
        issuer_egress: Some(EgressPolicy::open()),
        provider_hosts: Some(hosts.clone()),
        ..Options::on(database)
    };
    options.variables.push(("SSL_CERT_FILE", certificates.display().to_string()));
    if let Some(terms) = terms {
        options.variables.push(("TELO_CONTROL_PLANE_TERMS_FILE", terms.display().to_string()));
    }
    options
}

/// A control plane on a PostgreSQL where one is named, else on SQLite.
async fn world(fakes: &[&Provider], hosts: ProviderHosts) -> World {
    world_with_terms(fakes, hosts, None).await
}

async fn world_with_terms(fakes: &[&Provider], hosts: ProviderHosts, terms: Option<std::path::PathBuf>) -> World {
    let database = match std::env::var(support::POSTGRES) {
        Ok(_) => support::postgres().await,
        Err(_) => None,
    };
    let (state, certificates) = (support::state_dir(), support::state_dir());
    let file = certificates.path().join("providers.pem");
    let pem: String = fakes.iter().map(|fake| fake.ca.clone()).collect();
    std::fs::write(&file, &pem).unwrap();
    let running = Running::start(options_of(state.path(), &file, &hosts, database.clone(), terms.as_deref())).await.unwrap_or_else(|refusal| panic!("{refusal}"));
    let roots = telorun_http_transport::Roots::pinned(pem.as_bytes()).unwrap();
    let tls = telorun_http_transport::ClientTls::new(telo_control_plane::outbound::provider(), roots).unwrap();
    World {
        running,
        http: HttpClient::tcp(Some(tls), EgressPolicy::open()),
        hosts,
        certificates: file,
        database,
        terms,
        _directories: (state, certificates),
    }
}

fn flags(change: impl FnOnce(&mut ProviderArguments)) -> ProviderArguments {
    let mut arguments = ProviderArguments {
        client_id: Some("telo".to_owned()),
        client_secret: Some("s".to_owned()),
        ..ProviderArguments::default()
    };
    change(&mut arguments);
    arguments
}

fn updates(change: impl FnOnce(&mut ProviderArguments)) -> ProviderArguments {
    let mut arguments = ProviderArguments::default();
    change(&mut arguments);
    arguments
}

impl World {
    /// Stopped and started again on the store it left.
    async fn restarted(self) -> World {
        let World { running, http, hosts, certificates, database, terms, _directories } = self;
        let state = running.state.clone();
        drop(running);
        for _ in 0..200 {
            if telo_control_plane::store::StateLock::acquire(&state).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let running = Running::start(options_of(&state, &certificates, &hosts, database.clone(), terms.as_deref())).await.unwrap_or_else(|refusal| panic!("{refusal}"));
        World { running, http, hosts, certificates, database, terms, _directories }
    }

    async fn add(&self, kind: Kind, arguments: ProviderArguments) -> Result<Vec<String>, String> {
        let host = &self.running.host;
        provider_commands::add(&host.store, &host.keys, &self.http, &self.hosts, &host.address, kind, &arguments)
            .await
            .unwrap()
    }

    async fn update(&self, name: &str, arguments: ProviderArguments) -> Result<Vec<String>, String> {
        let host = &self.running.host;
        provider_commands::update(&host.store, &host.keys, &self.http, &self.hosts, &host.address, name, &arguments)
            .await
            .unwrap()
    }

    async fn id_of(&self, name: &str) -> String {
        telo_control_plane::in_read!(&self.running.host.store, tx => provider_by_name(&tx, name).await).unwrap().unwrap().id
    }
}

fn gives(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}

/// Where a browser asking `/oauth/authorize` is sent at last: the provider named, from the page, or the one
/// provider straight.
async fn sent_to(studio: &Studio<'_>, name: &str) -> Url {
    let mut at = authorized_to(studio).await;
    if at.path() == "/sign-in" {
        let request = query(&at, "request").unwrap();
        let id = telo_control_plane::in_read!(&studio.running.host.store, tx => provider_by_name(&tx, name).await)
            .unwrap()
            .unwrap()
            .id;
        let begun = studio.post("/sign-in", &[("request", &request), ("identity_provider", &id)], &[]).await;
        assert_eq!(begun.status, 303, "{}", page_text(&begun));
        at = Url::parse(&location(&begun)).unwrap();
    }
    at
}

/// The answer a provider gives at the control plane's callback for the sign-in `at` began, with the claims its
/// next ID token carries.
async fn answered_by(studio: &Studio<'_>, provider: &Provider, at: &Url, claims: Value, more: &[(&str, &str)]) -> Answered {
    let mut claims = claims;
    if let Some(nonce) = query(at, "nonce") {
        claims["nonce"] = json!(nonce);
    }
    // The provider's tokens are made by the control plane's clock, which a test moves.
    let now = (telo_control_plane::instants::now() + studio.running.ahead.load(Ordering::SeqCst)) / 1000;
    claims["iat"] = json!(now);
    claims["exp"] = json!(now + 300);
    *provider.claims.lock().unwrap() = claims;
    let state = query(at, "state").unwrap();
    let mut fields = vec![("state", state.as_str()), ("code", "c")];
    fields.extend_from_slice(more);
    studio.get(&format!("/oauth/callback?{}", form(&fields)), &[]).await
}

/// A sign-in through the provider named, answered as the provider's fake answers.
async fn through_provider(studio: &Studio<'_>, provider: &Provider, name: &str, claims: Value) -> Answered {
    let at = sent_to(studio, name).await;
    answered_by(studio, provider, &at, claims, &[]).await
}

/// Where `/oauth/authorize` sends a browser now.
async fn authorized_to(studio: &Studio<'_>) -> Url {
    let answer = studio.get(&studio.authorize_path(&studio.url("/studio/callback"), &[]), &[]).await;
    assert_eq!(answer.status, 303, "{}", page_text(&answer));
    Url::parse(&location(&answer)).unwrap()
}

/// The access token a sign-in's answer ends with.
async fn access_of(studio: &Studio<'_>, admitted: &Answered) -> String {
    assert_eq!(admitted.status, 303, "{}", page_text(admitted));
    let code = query(&Url::parse(&location(admitted)).unwrap(), "code").unwrap();
    text(&studio.exchange(&code, &studio.url("/studio/callback")).await.ok(), "access_token")
}

async fn trust(admin: &support::Client, issuer: &str, claims: Value, role: &str) -> String {
    static TRUSTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let name = format!("Trust {}", TRUSTS.fetch_add(1, Ordering::SeqCst));
    let body = json!({ "type": "oidc", "name": name, "issuer": issuer, "claims": claims, "role": role, "projects": [] });
    text(&admin.post("trusts", body).await.ok(), "id")
}

#[tokio::test]
async fn an_identity_provider_s_user_signs_in_only_by_a_trust_and_loses_it_with_the_trust() {
    let provider = Provider::start().await;
    let hosts = ProviderHosts::default();
    let world = world(&[&provider], hosts).await;
    let running = &world.running;
    let arguments = flags(|arguments| arguments.issuer = Some(provider.origin.clone()));
    world.add(Kind::Oidc, arguments).await.unwrap();
    let studio = Studio::new(running);
    // No account signs in with a password and no code waits: the request goes to the provider at once.
    assert_eq!(authorized_to(&studio).await.as_str().split('?').next().unwrap(), format!("{}/authorize", provider.origin));
    // A code waiting to be redeemed shows the page, and redeeming it signs the owner in; then it is straight again.
    let code = create_sign_in_code(&running.host.store, &running.host.tokens).await.unwrap().code;
    assert_eq!(authorized_to(&studio).await.path(), "/sign-in");
    studio.signed_in(&[("code", &code)]).await;
    assert_eq!(authorized_to(&studio).await.path(), "/authorize");
    let name = provider.origin.strip_prefix("https://").unwrap().split(':').next().unwrap().to_owned();
    let editor = json!({ "sub": "u-1", "groups": "telo-editors", "email": "cy@example.com", "email_verified": true });
    let nobody = through_provider(&studio, &provider, &name, editor.clone()).await;
    assert_eq!(nobody.status, 403, "{}", page_text(&nobody));
    assert!(page_text(&nobody).contains("cannot register on"), "{}", page_text(&nobody));
    assert!(!page_text(&nobody).contains("trust"));

    let admin = running.admin().await;
    let editors = json!({ "type": "oidc", "name": "Editors", "issuer": provider.origin, "claims": { "groups": ["telo-editors"] }, "role": "deployer", "projects": [] });
    let editors = text(&admin.post("trusts", editors).await.ok(), "id");
    let other = through_provider(&studio, &provider, &name, json!({ "sub": "u-2", "groups": "others" })).await;
    assert_eq!(other.status, 403);
    let admitted = through_provider(&studio, &provider, &name, editor.clone()).await;
    assert_eq!(admitted.status, 303, "{}", page_text(&admitted));
    let code = query(&Url::parse(&location(&admitted)).unwrap(), "code").unwrap();
    let issued = studio.exchange(&code, &studio.url("/studio/callback")).await.ok();
    let (access, refresh) = (text(&issued, "access_token"), text(&issued, "refresh_token"));
    let granted = studio.call("access", &access).await.ok();
    assert_eq!((granted["role"].as_str(), granted["projects"].clone()), (Some("deployer"), json!([])));
    assert_eq!(studio.call("projects", &access).await.ok()["items"], json!([]));

    // A viewer trust with no projects: signed in, it reaches nothing and may deploy nothing.
    let viewers = json!({ "type": "oidc", "name": "Viewers", "issuer": provider.origin, "claims": { "groups": ["viewers"] }, "role": "viewer", "projects": [] });
    admin.post("trusts", viewers).await.ok();
    let viewer = through_provider(&studio, &provider, &name, json!({ "sub": "u-4", "groups": "viewers" })).await;
    let viewer = access_of(&studio, &viewer).await;
    let reach = studio.call("access", &viewer).await.ok();
    assert_eq!((reach["role"].as_str(), reach["projects"].clone()), (Some("viewer"), json!([])));

    // A user `users add` made is matched by their verified email and keeps their own grant.
    // codeql[rust/hard-coded-cryptographic-value] a test's password.
    let password = "correct horse battery staple";
    with_password(running, &studio, "dee@example.com", "admin", password).await;
    // A password account is a sign-in the page serves, so the page is shown.
    assert_eq!(authorized_to(&studio).await.path(), "/sign-in");
    let dee = through_provider(
        &studio,
        &provider,
        &name,
        json!({ "sub": "u-3", "email": "Dee@example.com", "email_verified": true }),
    )
    .await;
    let dee = access_of(&studio, &dee).await;
    assert_eq!(studio.call("access", &dee).await.ok()["role"], "admin");

    admin.delete(&format!("trusts/{editors}")).await.ok();
    assert_eq!(studio.call("access", &access).await.refused(), (401, "unauthorized"));
    assert_eq!(studio.refresh(&refresh).await.body["error"], "invalid_grant");
    assert_eq!(through_provider(&studio, &provider, &name, editor).await.status, 403);
}

#[tokio::test]
async fn a_trust_admits_a_person_of_google_microsoft_and_github_by_what_each_gives() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let running = &world.running;
    world.add(Kind::Google, flags(|_| {})).await.unwrap();
    world.add(Kind::Microsoft, flags(|_| {})).await.unwrap();
    world
        .add(Kind::Github, flags(|arguments| {
            arguments.email_domain.values = vec!["acme.com".to_owned()];
            arguments.organization.values = vec!["acme".to_owned()];
        }))
        .await
        .unwrap();
    let studio = Studio::new(running);
    let admin = running.admin().await;

    // Google: an ID token of Google's issuer, matched by its claims.
    trust(&admin, &provider.origin, json!({ "hd": ["acme.com"] }), "deployer").await;
    let google = through_provider(&studio, &provider, "Google", json!({ "sub": "g-1", "hd": "acme.com" })).await;
    let access = access_of(&studio, &google).await;
    assert_eq!(studio.call("access", &access).await.ok()["role"], "deployer");
    let consumer = through_provider(&studio, &provider, "Google", json!({ "sub": "g-2" })).await;
    assert_eq!(consumer.status, 403);

    // Microsoft: the issuer of the token's own tenant, the person told by `oid`, their address dropped.
    let tenant_issuer = format!("{}/{TENANT}/v2.0", provider.origin);
    trust(&admin, &tenant_issuer, json!({ "tid": [TENANT] }), "deployer").await;
    let token = |client: &str| json!({ "iss": tenant_issuer, "aud": client, "tid": TENANT, "oid": "oid-1", "sub": "pairwise-1" });
    let microsoft = through_provider(&studio, &provider, "Microsoft", token("telo")).await;
    let access = access_of(&studio, &microsoft).await;
    let person = studio.call("access", &access).await.ok()["principal"]["id"].clone();
    // Another tenant's token is not the tenant's issuer's.
    let wrong = json!({ "iss": format!("{}/{OTHER_TENANT}/v2.0", provider.origin), "aud": "telo", "tid": TENANT, "oid": "oid-1" });
    assert_eq!(through_provider(&studio, &provider, "Microsoft", wrong).await.status, 502);
    // The app registration's id changes, and the person is the same account.
    world.update("Microsoft", updates(|arguments| arguments.client_id = Some("telo-2".to_owned()))).await.unwrap();
    let again = through_provider(&studio, &provider, "Microsoft", token("telo-2")).await;
    let access = access_of(&studio, &again).await;
    assert_eq!(studio.call("access", &access).await.ok()["principal"]["id"], person);
    // Microsoft's address is dropped: the person is not signed in as the account `users add` made for it, but as
    // what the trust gives.
    // codeql[rust/hard-coded-cryptographic-value] a test's password.
    with_password(running, &studio, "dee@example.com", "admin", "correct horse battery staple").await;
    let mut dee = token("telo-2");
    (dee["oid"], dee["email"], dee["email_verified"]) = (json!("oid-9"), json!("dee@example.com"), json!(true));
    let dee = access_of(&studio, &through_provider(&studio, &provider, "Microsoft", dee).await).await;
    assert_eq!(studio.call("access", &dee).await.ok()["role"], "deployer");

    // GitHub: no ID token; the person is the numeric id, and a login only shown.
    let github_issuer = format!("{}/login/oauth", provider.origin);
    trust(&admin, &github_issuer, json!({ "preferred_username": ["octocat"] }), "deployer").await;
    let nobody = through_provider(&studio, &provider, "GitHub", json!({})).await;
    assert_eq!(nobody.status, 403, "{}", page_text(&nobody));
    let by_id = trust(&admin, &github_issuer, json!({ "sub": ["583231"] }), "deployer").await;
    let github = through_provider(&studio, &provider, "GitHub", json!({})).await;
    let access = access_of(&studio, &github).await;
    let octocat = studio.call("access", &access).await.ok()["principal"]["id"].clone();
    // Renamed, and the same person; the access token GitHub gave was deleted there, and only it.
    *provider.github_user.lock().unwrap() = (200, json!({ "id": 583231, "login": "renamed" }));
    let renamed = through_provider(&studio, &provider, "GitHub", json!({})).await;
    let access = access_of(&studio, &renamed).await;
    assert_eq!(studio.call("access", &access).await.ok()["principal"]["id"], octocat);
    assert!(provider.was_asked("DELETE /applications/telo/token Basic dGVsbzpz {\"access_token\":\"gho_token\"}"));
    assert!(!provider.was_asked("/grant"));
    // What a restriction asks of GitHub is kept as it answered.
    let facts = telo_control_plane::in_read!(&running.host.store, tx => {
        let mut row = tx.get("SELECT facts_json FROM accounts WHERE subject = '583231'", telo_control_plane::values![]).await?.unwrap();
        row.take::<String>("facts_json")
    })
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&facts).unwrap(),
        json!({ "shown": "renamed", "verifiedEmails": ["octo@acme.com"], "organizations": ["1234"] })
    );
    admin.delete(&format!("trusts/{by_id}")).await.ok();
    assert_eq!(through_provider(&studio, &provider, "GitHub", json!({})).await.status, 403);
}

#[tokio::test]
async fn github_that_cannot_be_reached_is_told_so_and_asked_for_a_scope_only_where_a_restriction_needs_it() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    world.add(Kind::Github, flags(|_| {})).await.unwrap();
    let studio = Studio::new(&world.running);
    let at = sent_to(&studio, "GitHub").await;
    assert_eq!(at.as_str().split('?').next().unwrap(), format!("{}/login/oauth/authorize", provider.origin));
    assert_eq!(query(&at, "scope"), None);
    *provider.github_user.lock().unwrap() = (503, json!({}));
    let down = answered_by(&studio, &provider, &at, json!({}), &[]).await;
    assert_eq!(down.status, 502);
    assert!(page_text(&down).contains("<p>GitHub cannot be reached now. Try again shortly.</p>"), "{}", page_text(&down));
    world
        .update("GitHub", updates(|arguments| {
            arguments.email_domain.values = vec!["acme.com".to_owned()];
            arguments.organization.values = vec!["acme".to_owned()];
        }))
        .await
        .unwrap();
    assert_eq!(query(&sent_to(&studio, "GitHub").await, "scope").as_deref(), Some("user:email read:org"));
    world.update("GitHub", updates(|arguments| arguments.organization.cleared = true)).await.unwrap();
    assert_eq!(query(&sent_to(&studio, "GitHub").await, "scope").as_deref(), Some("user:email"));
}

#[tokio::test]
async fn the_sign_in_page_offers_each_provider_by_a_button_with_its_icon_and_folds_the_other_ways() {
    let provider = Provider::start().await;
    let other = Provider::start().await;
    let world = world(&[&provider, &other], provider.hosts()).await;
    let running = &world.running;
    for (kind, name) in [(Kind::Google, "Google"), (Kind::Github, "GitHub"), (Kind::Microsoft, "Microsoft")] {
        world.add(kind, flags(|arguments| arguments.name = Some(name.to_owned()))).await.unwrap();
    }
    let acme = flags(|arguments| {
        (arguments.name, arguments.issuer) = (Some("Acme Login".to_owned()), Some(format!("{}/acme", other.origin)));
    });
    world.add(Kind::Oidc, acme).await.unwrap();
    let studio = Studio::new(running);
    let page = studio.get(&format!("/sign-in?request={}", studio.begun(&studio.url("/studio/callback")).await), &[]).await;
    assert_eq!(page.status, 200);
    let html = page_text(&page);
    assert!(html.contains("<h1>Sign in to localhost</h1>"), "{html}");
    // One button each, in the order the providers were added, its type's icon before its text.
    let buttons: Vec<&str> = html.split("<button type=\"submit\" name=\"identity_provider\"").skip(1).collect();
    assert_eq!(buttons.len(), 4);
    let marks = ["#4285F4", "M8 0C3.58 0", "#F25022", "M2.586 17.414"];
    let names = ["Continue with Google", "Continue with GitHub", "Continue with Microsoft", "Continue with Acme Login"];
    for ((button, mark), name) in buttons.iter().zip(marks).zip(names) {
        let button = button.split("</button>").next().unwrap();
        let (icon, label) = button.split_once("</svg>").unwrap();
        assert!(icon.contains(mark) && icon.contains("aria-hidden=\"true\""), "{button}");
        assert_eq!(label, format!("<span>{name}</span>"));
    }
    // Nothing is fetched, and the policy is the page's own.
    assert!(!html.contains("src=") && !html.contains("href=") && !html.contains("url("), "{html}");
    assert_eq!(
        page.headers["content-security-policy"],
        "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'"
    );
    // The other ways are folded, and open once something went wrong.
    let ways = html.split("<details").nth(1).unwrap();
    assert!(ways.starts_with("><summary>Other ways to sign in</summary>") && ways.contains("name=\"password\""));
    assert!(ways.contains("Sign in with a code"));
    let request = html.split("name=\"request\" value=\"").nth(1).unwrap().split('"').next().unwrap();
    let wrong = studio.post("/sign-in", &[("request", request), ("email", "no@example.com"), ("password", "x")], &[]).await;
    assert_eq!(wrong.status, 401);
    assert!(page_text(&wrong).contains("<details open><summary>Other ways to sign in</summary>"));
    // A renamed provider keeps its type's icon.
    world.update("Acme Login", updates(|arguments| arguments.name = Some("Keys".to_owned()))).await.unwrap();
    let renamed = page_text(&studio.get(&format!("/sign-in?request={request}"), &[]).await);
    let key = renamed.split("Continue with Keys").next().unwrap().rsplit("<button").next().unwrap();
    assert!(key.contains("M2.586 17.414"), "{key}");
    // Without a provider it is as it was: the forms, with no fold.
    for name in ["Google", "GitHub", "Microsoft", "Keys"] {
        provider_commands::remove(&running.host.store, name).await.unwrap().unwrap();
    }
    let bare = page_text(&studio.get(&format!("/sign-in?request={request}"), &[]).await);
    assert!(!bare.contains("<details") && bare.contains("name=\"password\""));
}

#[tokio::test]
async fn an_answer_is_taken_once_and_only_from_the_provider_the_sign_in_was_sent_to() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    world.add(Kind::Google, flags(|_| {})).await.unwrap();
    world.add(Kind::Github, flags(|_| {})).await.unwrap();
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    trust(&admin, &provider.origin, json!({ "sub": ["g-1"] }), "viewer").await;
    let claims = json!({ "sub": "g-1" });

    // An answer that says it is of another provider than the one asked is refused, and ends the sign-in.
    let at = sent_to(&studio, "Google").await;
    let mixed = answered_by(&studio, &provider, &at, claims.clone(), &[("iss", &format!("{}/login/oauth", provider.origin))]).await;
    assert_eq!(mixed.status, 400, "{}", page_text(&mixed));
    assert_eq!(answered_by(&studio, &provider, &at, claims.clone(), &[]).await.status, 410);

    // Answered once it signs in; answered again, it is over.
    let at = sent_to(&studio, "Google").await;
    assert_eq!(answered_by(&studio, &provider, &at, claims.clone(), &[]).await.status, 303);
    let twice = answered_by(&studio, &provider, &at, claims.clone(), &[]).await;
    assert_eq!(twice.status, 410);
    assert!(page_text(&twice).contains("This sign-in is over. Start it again from Studio or the CLI."));

    // A sign-in begun again from the same request leaves the earlier round's answer too late.
    let redirect = studio.url("/studio/callback");
    let request = studio.begun(&redirect).await;
    let id = world.id_of("Google").await;
    let begin = || async {
        let begun = studio.post("/sign-in", &[("request", &request), ("identity_provider", &id)], &[]).await;
        Url::parse(&location(&begun)).unwrap()
    };
    let (earlier, later) = (begin().await, begin().await);
    assert_eq!(answered_by(&studio, &provider, &earlier, claims.clone(), &[]).await.status, 410);
    assert_eq!(answered_by(&studio, &provider, &later, claims, &[]).await.status, 303);
}

#[tokio::test]
async fn providers_are_added_updated_listed_and_removed_as_the_examples_print_them() {
    let provider = Provider::start().await;
    let other = Provider::start().await;
    let world = world(&[&provider, &other], provider.hosts()).await;
    let running = &world.running;
    let address = running.address.clone();
    let admin = running.admin().await;
    support::enrolled(&running.host.store, &admin, "machine").await;
    let shop = text(&admin.post("projects", json!({ "name": "Shop" })).await.ok(), "id");
    admin.post(&format!("projects/{shop}/stages"), json!({ "name": "Staging", "slug": "staging" })).await.ok();
    let on = |name: &str| format!("{name} is on. Redirect URI to register there: {address}/oauth/callback");
    let guide = "read \"Running a public control plane\": https://github.com/telorun/platform/blob/main/docs/self-hosting.md#running-a-public-control-plane";
    let guest = "A guest of one of them must choose \"Sign-in options\", then \"Sign in to an organization\" on Microsoft's page. With a single --tenant they need not.";
    let acme = format!("{}/acme", other.origin);

    let google = flags(|a| {
        a.registration = Some("open".to_owned());
        a.hosted_domain.values = vec!["acme.com".to_owned()];
        (a.role, a.projects) = (Some("deployer".to_owned()), vec!["shop".to_owned()]);
    });
    assert_eq!(world.add(Kind::Google, google).await, Ok(gives(&[&on("Google"), "Only accounts of acme.com may now register, as deployer of shop."])));
    let microsoft = flags(|a| {
        a.registration = Some("open".to_owned());
        a.tenant.values = vec!["acme.example".to_owned(), OTHER_TENANT.to_owned()];
    });
    let said = format!("Only accounts of the tenants acme.example, {OTHER_TENANT} may now register, as viewer of no project.");
    assert_eq!(world.add(Kind::Microsoft, microsoft).await, Ok(gives(&[&on("Microsoft"), &said, guest])));
    let one = world.update("Microsoft", updates(|a| a.tenant.values = vec!["acme.example".to_owned()])).await;
    assert_eq!(one, Ok(gives(&["Only accounts of the tenant acme.example may now register, as viewer of no project."])));
    let two = updates(|a| a.tenant.values = vec!["acme.example".to_owned(), "other.example".to_owned()]);
    let said = format!("Only accounts of the tenants acme.example, other.example may now register, as viewer of no project.");
    assert_eq!(world.update("Microsoft", two).await, Ok(gives(&[&said, guest])));
    let github = flags(|a| {
        a.registration = Some("open".to_owned());
        (a.organization.values, a.email_domain.values) = (vec!["acme".to_owned()], vec!["acme.com".to_owned()]);
    });
    let register = "Register the app under the organization acme (its settings, Developer settings, OAuth Apps). An app registered elsewhere needs an owner's approval, or nobody of acme can register.";
    let said = "Only members of acme with a verified address at acme.com may now register, as viewer of no project.";
    assert_eq!(world.add(Kind::Github, github).await, Ok(gives(&[&on("GitHub"), register, said])));
    let login = flags(|a| {
        (a.name, a.issuer, a.registration) = (Some("Acme Login".to_owned()), Some(acme.clone()), Some("open".to_owned()));
        (a.email_domain.values, a.role, a.all_projects) = (vec!["acme.com".to_owned()], Some("deployer".to_owned()), true);
    });
    let said = "Only accounts with a verified address at acme.com may now register, as deployer of all projects.";
    assert_eq!(world.add(Kind::Oidc, login).await, Ok(gives(&[&on("Acme Login"), said])));
    // A value given to `update` replaces the list.
    let said = "Only accounts with a verified address at acme.org may now register, as deployer of all projects.";
    let replaced = world.update("Acme Login", updates(|a| a.email_domain.values = vec!["acme.org".to_owned()])).await;
    assert_eq!(replaced, Ok(gives(&[said])));
    world.update("Acme Login", updates(|a| a.email_domain.values = vec!["acme.com".to_owned()])).await.unwrap();

    let listed = provider_commands::listed(&running.host.store).await.unwrap();
    let columns = |line: &str| line.split("  ").map(str::trim).filter(|column| !column.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let rows: Vec<Vec<String>> = listed.iter().map(|line| columns(line)).collect();
    let tenants = format!("tenants acme.example, other.example");
    assert_eq!(rows[0], ["Google", "google", "open", "hosted domain acme.com", "deployer", "projects: shop"]);
    assert_eq!(rows[1], ["Microsoft", "microsoft", "open", tenants.as_str(), "viewer", "no project"]);
    assert_eq!(rows[2], ["GitHub", "github", "open", "organization acme; email domain acme.com", "viewer", "no project"]);
    assert_eq!(rows[3], ["Acme Login", "oidc", "open", "email domain acme.com", "deployer", "all projects"]);
    assert!(listed[0].starts_with("Google      google     open    hosted domain acme.com "), "{listed:?}");

    assert_eq!(
        world.update("GitHub", updates(|a| (a.email_domain.cleared, a.name) = (true, Some("Acme on GitHub".to_owned())))).await,
        Ok(gives(&["Only members of acme may now register, as viewer of no project."]))
    );
    let closed = world.update("Acme Login", updates(|a| a.registration = Some("closed".to_owned()))).await;
    assert_eq!(closed, Ok(gives(&["Nobody new may register through Acme Login; the accounts already registered keep working."])));
    let staged = updates(|a| (a.projects, a.stages) = (vec!["shop".to_owned()], vec!["staging".to_owned()]));
    let said = "Nobody new may register through Acme Login; the accounts already registered are deployer of shop in staging.";
    assert_eq!(world.update("Acme Login", staged).await, Ok(gives(&[said])));
    let anyone = world.update("Microsoft", updates(|a| a.tenant.cleared = true)).await;
    assert_eq!(anyone, Ok(gives(&[&format!("Anyone with a Microsoft account may now register and run code on every target that takes sessions. Before you share the address, {guide}")])));
    let said = world.update("Google", updates(|a| (a.hosted_domain.cleared, a.email_domain.values) = (true, vec!["acme.com".to_owned()]))).await;
    assert_eq!(said, Ok(gives(&[
        "Only accounts with a verified address at acme.com may now register, as deployer of shop.",
        "A verified address at acme.com is not membership of its Google Workspace; --hosted-domain acme.com admits only that.",
    ])));
    assert_eq!(
        provider_commands::remove(&running.host.store, "microsoft").await.unwrap(),
        Ok("Microsoft is off. The accounts made through it stay, signed out, and work again once it is added again.".to_owned())
    );

    // What is refused, and why.
    let refused = |why: &str| Err::<Vec<String>, String>(why.to_owned());
    let more = flags(|a| {
        (a.registration, a.role, a.projects) = (Some("open".to_owned()), Some("deployer".to_owned()), vec!["shop".to_owned()]);
        a.name = Some("Second GitHub".to_owned());
    });
    let why = "This would give anyone with a GitHub account the role deployer. Name who may register with --organization or --email-domain.";
    assert_eq!(world.add(Kind::Github, more).await, refused(why));
    let cleared = world.update("Acme Login", updates(|a| a.email_domain.cleared = true)).await;
    assert_eq!(cleared, refused("This would give anyone Acme Login signs in the role deployer. Give --role viewer --no-projects with it, or keep an --email-domain."));
    let both = updates(|a| (a.organization.cleared, a.role, a.projects) = (true, Some("deployer".to_owned()), vec!["shop".to_owned()]));
    assert_eq!(world.update("Acme on GitHub", both).await, refused(why));
    let email = world.add(Kind::Microsoft, flags(|a| a.email_domain.values = vec!["acme.com".to_owned()])).await;
    assert_eq!(email, refused("Microsoft does not vouch for email addresses. Use --tenant."));
    let google_issuer = flags(|a| a.issuer = Some("https://accounts.google.com".to_owned()));
    let host = &running.host;
    let real = provider_commands::add(&host.store, &host.keys, &world.http, &ProviderHosts::default(), &address, Kind::Oidc, &google_issuer).await.unwrap();
    assert_eq!(real, refused("https://accounts.google.com is Google: use identity-providers add google."));
    let issuer = flags(|a| a.issuer = Some("https://login.acme.com".to_owned()));
    assert_eq!(world.add(Kind::Google, issuer).await, refused("--issuer is for oidc; google has its own."));
    assert_eq!(world.add(Kind::Oidc, flags(|_| {})).await, refused("--issuer is required for oidc."));
    let renamed = world.update("Google", updates(|a| a.name = Some("acme login".to_owned()))).await;
    assert_eq!(renamed, refused("There is a provider Acme Login already."));
    let down = format!("{}/down", other.origin);
    let unreachable = world.add(Kind::Oidc, flags(|a| a.issuer = Some(down.clone()))).await;
    assert_eq!(unreachable, refused(&format!("{down} cannot be used: {down}/.well-known/openid-configuration answered 503")));
    let tenant = world.add(Kind::Github, flags(|a| a.tenant.values = vec!["acme.com".to_owned()])).await;
    assert_eq!(tenant, refused("--tenant is for microsoft; github takes --organization and --email-domain."));
    let admin_role = world.update("Google", updates(|a| a.role = Some("admin".to_owned()))).await;
    assert_eq!(admin_role, refused("admin is never granted by registration; --role is viewer or deployer."));
    let scopes = updates(|a| (a.all_projects, a.no_projects) = (true, true));
    assert_eq!(world.update("Google", scopes).await, refused("--project, --all-projects and --no-projects exclude each other."));
    let deployer = world.update("Acme on GitHub", updates(|a| (a.organization.cleared, a.role) = (false, Some("deployer".to_owned())))).await;
    assert_eq!(deployer, refused("--role deployer needs --project or --all-projects."));
    let domain = world.update("Google", updates(|a| a.email_domain.values = vec!["not a domain".to_owned()])).await;
    assert_eq!(domain, refused("not a domain is not a domain, as --email-domain acme.com"));
    assert_eq!(world.update("Nobody", updates(|_| {})).await, refused("There is no provider Nobody."));
}

#[tokio::test]
async fn a_control_plane_keeps_sixteen_providers_one_to_an_issuer_and_one_to_a_name_whatever_its_case() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let named = |number: usize, name: String| {
        let issuer = format!("{}/p{number}", provider.origin);
        flags(|a| (a.name, a.issuer) = (Some(name), Some(issuer)))
    };
    world.add(Kind::Oidc, named(0, "P0".to_owned())).await.unwrap();
    let issuer = format!("{}/p0", provider.origin);
    let held = world.add(Kind::Oidc, named(0, "Again".to_owned())).await;
    assert_eq!(held, Err(format!("There is a provider P0 for {issuer} already.")));
    let cased = world.add(Kind::Oidc, named(1, "p0".to_owned())).await;
    assert_eq!(cased, Err("There is a provider P0 already.".to_owned()));
    for number in 1..16 {
        world.add(Kind::Oidc, named(number, format!("P{number}"))).await.unwrap();
    }
    let seventeenth = world.add(Kind::Oidc, named(16, "P16".to_owned())).await;
    assert_eq!(seventeenth, Err("There are 16 providers, the most there may be; remove one first.".to_owned()));
}

#[tokio::test]
async fn removing_a_provider_ends_its_sign_ins_and_adding_it_again_finds_the_accounts() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    world.add(Kind::Google, flags(|_| {})).await.unwrap();
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    trust(&admin, &provider.origin, json!({ "sub": ["g-1"] }), "viewer").await;
    let claims = json!({ "sub": "g-1" });
    let signed = through_provider(&studio, &provider, "Google", claims.clone()).await;
    let code = query(&Url::parse(&location(&signed)).unwrap(), "code").unwrap();
    let tokens = studio.exchange(&code, &studio.url("/studio/callback")).await.ok();
    let (access, refresh) = (text(&tokens, "access_token"), text(&tokens, "refresh_token"));
    let person = studio.call("access", &access).await.ok()["principal"]["id"].clone();
    provider_commands::remove(&world.running.host.store, "Google").await.unwrap().unwrap();
    assert_eq!(studio.refresh(&refresh).await.body["error"], "invalid_grant");
    // The account stays, signed out.
    assert_eq!(listed_users(&world.running.host.store).await.unwrap().len(), 1);
    world.add(Kind::Google, flags(|_| {})).await.unwrap();
    let again = through_provider(&studio, &provider, "Google", claims).await;
    let access = access_of(&studio, &again).await;
    assert_eq!(studio.call("access", &access).await.ok()["principal"]["id"], person);
}

#[tokio::test]
async fn removing_an_oidc_provider_keeps_the_sign_ins_of_a_microsoft_tenant_it_shares_an_issuer_with() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    world.add(Kind::Microsoft, open(|arguments| arguments.tenant.values = vec![TENANT.to_owned()])).await.unwrap();
    let tenant_issuer = format!("{}/{TENANT}/v2.0", provider.origin);
    let token = json!({ "iss": tenant_issuer, "aud": "telo", "tid": TENANT, "oid": "oid-1", "sub": "pairwise-1" });
    let tokens = studio_tokens(&studio, &provider, "Microsoft", token).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    // An oidc provider of the issuer the tenant's accounts are bound to (the fake serves no oidc discovery under
    // a tenant's path, so the account is bound to the provider's issuer).
    let issuer = format!("{}/tenant", provider.origin);
    world.add(Kind::Oidc, flags(|arguments| (arguments.issuer, arguments.name) = (Some(issuer.clone()), Some("Tenant".to_owned())))).await.unwrap();
    telo_control_plane::in_write!(store, tx => {
        tx.run("UPDATE accounts SET issuer = ? WHERE id = ?", telo_control_plane::values![&issuer, &id]).await.map(drop)
    })
    .unwrap();
    provider_commands::remove(store, "Tenant").await.unwrap().unwrap();
    assert_eq!(studio.refresh(&tokens.refresh).await.status, 200);
}

#[tokio::test]
async fn a_provider_an_earlier_release_kept_moves_with_its_accounts_trusts_and_secret() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    world.add(Kind::Google, flags(|_| {})).await.unwrap();
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    trust(&admin, &provider.origin, json!({ "sub": ["g-1"] }), "deployer").await;
    let signed = through_provider(&studio, &provider, "Google", json!({ "sub": "g-1" })).await;
    let access = access_of(&studio, &signed).await;
    let person = studio.call("access", &access).await.ok()["principal"]["id"].clone();
    // As the store was before this release: the one provider in its setting, its secret sealed as it was, and none
    // in the table.
    let (issuer, keys) = (provider.origin.clone(), &world.running.host.keys);
    telo_control_plane::in_write!(&world.running.host.store, tx => {
        let field = SealedField { of: "identity_provider", id: "1".to_owned(), field: "client_secret" };
        let sealed = keys.system(&tx).await?.seal("kept-secret", &field)?;
        let kept = json!({ "issuer": issuer, "clientId": "telo", "clientSecret": encode_base64url(&sealed) });
        tx.run("DELETE FROM identity_providers", telo_control_plane::values![]).await?;
        telo_control_plane::store::host_state::write(&tx, "identity_provider", &kept).await
    })
    .unwrap();
    drop(studio);
    let world = world.restarted().await;
    let listed = provider_commands::listed(&world.running.host.store).await.unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert!(listed[0].starts_with("Google") && listed[0].contains("google") && listed[0].contains("closed"), "{listed:?}");
    let studio = Studio::new(&world.running);
    let again = through_provider(&studio, &provider, "Google", json!({ "sub": "g-1" })).await;
    let access = access_of(&studio, &again).await;
    assert_eq!(studio.call("access", &access).await.ok()["principal"]["id"], person);
    let basic = base64::engine::general_purpose::STANDARD.encode("telo:kept-secret");
    assert!(provider.was_asked(&format!("POST /token Basic {basic}")));
    // The old setting is left, unread, and nothing is moved twice.
    let world = world.restarted().await;
    assert_eq!(provider_commands::listed(&world.running.host.store).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_device_is_signed_in_once_its_person_approves_its_code() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let address = running.address.clone();
    let asked = studio.post("/oauth/device/code", &[("client_id", "studio"), ("resource", &address)], &[]).await.ok();
    assert_eq!(asked["verification_uri"], json!(format!("{address}/sign-in")));
    assert_eq!(asked["interval"], 5);
    let (device_code, user_code) = (text(&asked, "device_code"), text(&asked, "user_code"));
    let poll = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ("client_id", "studio"),
        ("device_code", device_code.as_str()),
        ("resource", address.as_str()),
    ];
    assert_eq!(studio.token(&poll).await.body["error"], "authorization_pending");
    assert_eq!(studio.token(&poll).await.body["error"], "slow_down");
    let complete = text(&asked, "verification_uri_complete");
    let page = studio.get(complete.strip_prefix(&address).unwrap(), &[]).await;
    assert_eq!(page.status, 200);
    let request =
        page_text(&page).split("name=\"request\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_owned();
    let code = create_sign_in_code(&running.host.store, &running.host.tokens).await.unwrap().code;
    let approve = studio.post("/sign-in", &[("request", &request), ("code", &code)], &[]).await;
    assert!(page_text(&approve).contains(&user_code), "{}", page_text(&approve));
    let consent =
        page_text(&approve).split("name=\"consent\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_owned();
    let wrong =
        studio.post("/sign-in", &[("request", &request), ("consent", &consent), ("user_code", "BCDF-BCDF")], &[]).await;
    assert!(page_text(&wrong).contains("not one a device waits with"));
    let fields = [
        ("request", request.as_str()),
        ("consent", consent.as_str()),
        ("user_code", user_code.as_str()),
        ("decision", "approve"),
    ];
    assert_eq!(studio.post("/sign-in", &fields, &[]).await.status, 200);
    running.forward(5000);
    let issued = studio.token(&poll).await.ok();
    studio.call("access", &text(&issued, "access_token")).await.ok();
    assert_eq!(studio.token(&poll).await.body["error"], "invalid_grant");
}

#[tokio::test]
async fn a_sign_in_code_without_an_authorization_is_handed_to_the_page_by_the_fragment() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let code = create_sign_in_code(&running.host.store, &running.host.tokens).await.unwrap().code;
    let answer = studio.get(&format!("/sign-in?{}", form(&[("code", &code)])), &[]).await;
    assert_eq!(answer.status, 303);
    assert_eq!(location(&answer), format!("{}/#sign-in-code={code}", running.address));
    assert_eq!(answer.headers["referrer-policy"], "no-referrer");
    assert_eq!(answer.headers["cache-control"], "no-store");
    // Nothing was used up.
    studio.signed_in(&[("code", &code)]).await;
}

#[tokio::test]
async fn signing_keys_are_sealed_and_replaced_with_the_one_before_published() {
    let running = Running::sqlite().await;
    let studio = Studio::new(&running);
    let tokens = studio.owner().await;
    let sealed = telo_control_plane::in_read!(&running.host.store, tx => {
        let row = tx.get("SELECT sealed_private_key FROM signing_keys", telo_control_plane::values![]).await?.unwrap();
        let mut row = row;
        row.take::<Vec<u8>>("sealed_private_key")
    })
    .unwrap();
    assert_eq!(sealed[0], 0x01);
    let kid =
        |answer: &Value| answer["keys"].as_array().unwrap().iter().map(|key| text(key, "kid")).collect::<Vec<_>>();
    let first = kid(&studio.get("/oauth/jwks", &[]).await.ok());
    assert_eq!(first.len(), 1);
    // Refreshed within 14 days each time, so that the sign-in lives on while keys are replaced.
    let past = |days: [i64; 3]| {
        let (studio, running, refresh) = (&studio, &running, tokens.refresh.clone());
        async move {
            let mut access = String::new();
            for days in days {
                running.forward(days * DAY);
                access = text(&studio.refresh(&refresh).await.ok(), "access_token");
            }
            access
        }
    };
    let next = past([13, 13, 5]).await;
    let both = kid(&studio.get("/oauth/jwks", &[]).await.ok());
    assert_eq!((both.len(), &both[1]), (2, &first[0]));
    studio.call("access", &next).await.ok();
    past([13, 13, 5]).await;
    let later = kid(&studio.get("/oauth/jwks", &[]).await.ok());
    assert_eq!((later.len(), later.contains(&first[0]), &later[1]), (2, false, &both[0]));
}

#[tokio::test]
async fn origins_listed_stop_where_a_session_front_can_still_be_sent_every_admitted_one() {
    use telo_control_plane::bounds::ORIGINS;
    let running = Running::sqlite().await;
    let mut refusal = None;
    for at in 0..=ORIGINS {
        let origin = format!("https://studio-{at}.example.org");
        refusal = telo_control_plane::in_write!(&running.host.store, tx => {
            telo_control_plane::identity::origins::add_origin(&tx, &origin).await
        })
        .unwrap()
        .err();
    }
    assert_eq!(refusal.unwrap(), format!("{ORIGINS} origins are listed, the most there may be; remove one first"));
}

// ---- registration

fn open(change: impl FnOnce(&mut ProviderArguments)) -> ProviderArguments {
    flags(|arguments| {
        arguments.registration = Some("open".to_owned());
        change(arguments);
    })
}

fn google(sub: &str, email: &str, hosted_domain: Option<&str>) -> Value {
    let mut claims = json!({ "sub": sub, "email": email, "email_verified": true });
    if let Some(domain) = hosted_domain {
        claims["hd"] = json!(domain);
    }
    claims
}

fn microsoft(tenant_host: &Provider, tenant: &str, oid: &str) -> Value {
    json!({ "iss": format!("{}/{tenant}/v2.0", tenant_host.origin), "aud": "telo", "tid": tenant, "oid": oid, "sub": format!("pairwise-{oid}") })
}

/// The principal's id a sign-in's answer ends as, and its role.
async fn signed_as(studio: &Studio<'_>, answered: &Answered) -> (String, String) {
    let access = access_of(studio, answered).await;
    let access = studio.call("access", &access).await.ok();
    (text(&access["principal"], "id"), text(&access, "role"))
}

fn is_refusal(answer: &Answered) -> bool {
    let page = page_text(answer);
    answer.status == 403 && page.contains("Use another account") && !page.to_lowercase().contains("trust")
}

async fn account_of(world: &World, id: &str) -> telo_control_plane::identity::accounts::AccountRow {
    telo_control_plane::in_read!(&world.running.host.store, tx => account_by_id(&tx, id).await).unwrap().unwrap()
}

async fn audited(admin: &support::Client, action: &str) -> Vec<Value> {
    admin.get(&format!("audit?action={action}")).await.ok()["items"].as_array().unwrap().clone()
}

async fn maintained(running: &Running) {
    Maintenance::new(running.host.clone(), running.releases.clone()).unwrap().round().await.unwrap();
}

#[tokio::test]
async fn a_person_registers_at_a_provider_of_each_type_and_signs_in_again_to_the_same_viewer_of_no_project() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    world.add(Kind::Microsoft, open(|_| {})).await.unwrap();
    world.add(Kind::Github, open(|_| {})).await.unwrap();
    let issuer = format!("{}/acme", provider.origin);
    world.add(Kind::Oidc, open(|arguments| arguments.issuer = Some(issuer.clone()))).await.unwrap();
    let oidc = provider.origin.strip_prefix("https://").unwrap().split(':').next().unwrap().to_owned();
    let people = [
        ("Google", google("g-1", "ana@gmail.com", None)),
        ("Microsoft", microsoft(&provider, TENANT, "oid-1")),
        ("GitHub", json!({})),
        (oidc.as_str(), json!({ "iss": issuer, "sub": "o-1" })),
    ];
    for (name, claims) in people {
        let first = through_provider(&studio, &provider, name, claims.clone()).await;
        let access = access_of(&studio, &first).await;
        let granted = studio.call("access", &access).await.ok();
        assert_eq!((granted["role"].as_str(), granted["projects"].clone()), (Some("viewer"), json!([])), "{name}");
        assert_eq!(studio.call("projects", &access).await.ok()["items"], json!([]), "{name}");
        let again = through_provider(&studio, &provider, name, claims).await;
        let again = access_of(&studio, &again).await;
        assert_eq!(studio.call("access", &again).await.ok()["principal"]["id"], granted["principal"]["id"], "{name}");
    }
    // One entry for each account, naming the issuer and the provider and none of their address.
    let made = audited(&admin, "account.created").await;
    assert_eq!(made.len(), 4);
    let google = made.iter().find(|entry| entry["metadata"]["provider"] == "Google").unwrap();
    assert_eq!(google["metadata"], json!({ "issuer": provider.origin, "provider": "Google" }));
    assert!(!json!(made).to_string().contains("gmail.com"));
}

#[tokio::test]
async fn each_restriction_admits_and_refuses_alone_and_combined_and_the_page_offers_another_account() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    world.add(Kind::Google, open(|arguments| arguments.hosted_domain.values = vec!["acme.com".to_owned()])).await.unwrap();
    // A Workspace account registers; a consumer account with a verified address at acme.com does not, and does not
    // reach the admin `users add` made for that address either.
    let member = through_provider(&studio, &provider, "Google", google("g-1", "ana@acme.com", Some("acme.com"))).await;
    assert_eq!(signed_as(&studio, &member).await.1, "viewer");
    let admin = UserArguments { email: "bo@acme.com".to_owned(), role: Some("admin".to_owned()), ..UserArguments::default() };
    add_user(&world.running.host.store, &world.running.host.tokens, &admin).await.unwrap().unwrap();
    let consumer = through_provider(&studio, &provider, "Google", google("g-2", "bo@acme.com", None)).await;
    assert!(is_refusal(&consumer), "{}", page_text(&consumer));
    assert!(page_text(&consumer).contains("Your Google account bo@acme.com cannot register on"));
    let bo = through_provider(&studio, &provider, "Google", google("g-3", "bo@acme.com", Some("acme.com"))).await;
    assert_eq!(signed_as(&studio, &bo).await.1, "admin");

    // The page's button goes back to the provider asking which account to use.
    let page = page_text(&consumer);
    let request = page.split("name=\"request\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_owned();
    let google_id = world.id_of("Google").await;
    let again = studio
        .post("/sign-in", &[("request", &request), ("identity_provider", &google_id), ("select_account", "1")], &[])
        .await;
    assert_eq!(query(&Url::parse(&location(&again)).unwrap(), "prompt").as_deref(), Some("select_account"));

    // Email domains match exactly, any one of them is enough, and a subdomain is none.
    world
        .update("Google", updates(|arguments| {
            arguments.hosted_domain.cleared = true;
            arguments.email_domain.values = vec!["acme.org".to_owned(), "acme.net".to_owned()];
        }))
        .await
        .unwrap();
    let by_email = |sub: &str, email: &str| google(sub, email, None);
    let admitted = through_provider(&studio, &provider, "Google", by_email("g-4", "cy@acme.net")).await;
    assert_eq!(signed_as(&studio, &admitted).await.1, "viewer");
    let subdomain = through_provider(&studio, &provider, "Google", by_email("g-5", "cy@mail.acme.org")).await;
    assert!(is_refusal(&subdomain));

    // GitHub: the organization and the address, both given, both met.
    world
        .add(Kind::Github, open(|arguments| {
            arguments.organization.values = vec!["acme".to_owned()];
            arguments.email_domain.values = vec!["acme.com".to_owned()];
        }))
        .await
        .unwrap();
    let octocat = through_provider(&studio, &provider, "GitHub", json!({})).await;
    assert_eq!(signed_as(&studio, &octocat).await.1, "viewer");
    *provider.github_user.lock().unwrap() = (200, json!({ "id": 7, "login": "other" }));
    *provider.github_emails.lock().unwrap() = json!([{ "email": "o@elsewhere.com", "verified": true }]);
    assert!(is_refusal(&through_provider(&studio, &provider, "GitHub", json!({})).await));
    *provider.github_emails.lock().unwrap() = json!([{ "email": "o@acme.com", "verified": false }]);
    assert!(is_refusal(&through_provider(&studio, &provider, "GitHub", json!({})).await));
    *provider.github_emails.lock().unwrap() = json!([{ "email": "o@acme.com", "verified": true }]);
    *provider.github_organizations.lock().unwrap() = json!([]);
    assert!(is_refusal(&through_provider(&studio, &provider, "GitHub", json!({})).await));

    // Microsoft: the tenant that issued the sign-in, a guest's included.
    world.add(Kind::Microsoft, open(|arguments| arguments.tenant.values = vec!["acme.example".to_owned()])).await.unwrap();
    let guest = through_provider(&studio, &provider, "Microsoft", microsoft(&provider, TENANT, "oid-1")).await;
    assert_eq!(signed_as(&studio, &guest).await.1, "viewer");
    let stranger = through_provider(&studio, &provider, "Microsoft", microsoft(&provider, OTHER_TENANT, "oid-2")).await;
    assert!(is_refusal(&stranger));
}

#[tokio::test]
async fn github_that_lists_nothing_or_refuses_admits_nobody_and_one_that_cannot_be_reached_ends_nobody() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    world.add(Kind::Github, open(|arguments| arguments.organization.values = vec!["acme".to_owned()])).await.unwrap();
    let member = through_provider(&studio, &provider, "GitHub", json!({})).await;
    let access = access_of(&studio, &member).await;
    *provider.github_user.lock().unwrap() = (200, json!({ "id": 9, "login": "nine" }));
    *provider.github_list_status.lock().unwrap() = 403;
    assert!(is_refusal(&through_provider(&studio, &provider, "GitHub", json!({})).await));
    *provider.github_list_status.lock().unwrap() = 503;
    let down = through_provider(&studio, &provider, "GitHub", json!({})).await;
    assert_eq!(down.status, 502);
    assert!(page_text(&down).contains("GitHub cannot be reached now. Try again shortly."));
    // Nobody's sign-in ended, and nothing kept changed.
    assert_eq!(studio.call("access", &access).await.ok()["role"], "viewer");
    *provider.github_list_status.lock().unwrap() = 200;
    *provider.github_organizations.lock().unwrap() = json!([]);
    assert!(is_refusal(&through_provider(&studio, &provider, "GitHub", json!({})).await));
}

#[tokio::test]
async fn tightening_a_restriction_ends_a_sign_in_at_its_next_request_and_closing_registration_does_not() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    world.add(Kind::Google, open(|arguments| arguments.email_domain.values = vec!["acme.com".to_owned()])).await.unwrap();
    let signed = through_provider(&studio, &provider, "Google", google("g-1", "ana@acme.com", None)).await;
    let access = access_of(&studio, &signed).await;
    world.update("Google", updates(|arguments| arguments.registration = Some("closed".to_owned()))).await.unwrap();
    assert_eq!(studio.call("access", &access).await.ok()["role"], "viewer");
    assert!(is_refusal(&through_provider(&studio, &provider, "Google", google("g-2", "bo@acme.com", None)).await));
    let again = through_provider(&studio, &provider, "Google", google("g-1", "ana@acme.com", None)).await;
    assert_eq!(again.status, 303);
    // A restriction never asked for is not met until the person signs in again.
    world.update("Google", updates(|arguments| arguments.hosted_domain.values = vec!["acme.com".to_owned()])).await.unwrap();
    assert_eq!(studio.call("access", &access).await.refused(), (401, "unauthorized"));
    let member = through_provider(&studio, &provider, "Google", google("g-1", "ana@acme.com", Some("acme.com"))).await;
    let access = access_of(&studio, &member).await;
    assert_eq!(studio.call("access", &access).await.ok()["role"], "viewer");
    // A value given to `update` replaces the list: the address that was met is no longer.
    world.update("Google", updates(|arguments| arguments.email_domain.values = vec!["other.com".to_owned()])).await.unwrap();
    assert_eq!(studio.call("access", &access).await.refused(), (401, "unauthorized"));
}

#[tokio::test]
async fn a_sign_in_lasts_7_days_where_a_restriction_or_a_trust_admits_and_90_under_unrestricted_registration() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let person = |sub: &str| google(sub, &format!("{sub}@acme.com"), Some("acme.com"));
    let unrestricted = studio_tokens(&studio, &provider, "Google", person("a")).await;
    // An older sign-in of an account under unrestricted registration: adding a restriction ends it at its next
    // request, since it is now older than the 7 days a restriction allows.
    let older = studio_tokens(&studio, &provider, "Google", person("b")).await;
    world.running.forward(8 * DAY);
    assert_eq!(studio.refresh(&unrestricted.refresh).await.status, 200);
    world.update("Google", updates(|arguments| arguments.email_domain.values = vec!["acme.com".to_owned()])).await.unwrap();
    assert_eq!(studio.call("access", &older.access).await.refused(), (401, "unauthorized"));
    assert_eq!(studio.refresh(&older.refresh).await.body["error"], "invalid_grant");
    // Under the restriction, a new sign-in lasts 7 days.
    let restricted = studio_tokens(&studio, &provider, "Google", person("c")).await;
    world.running.forward(6 * DAY);
    assert_eq!(studio.refresh(&restricted.refresh).await.status, 200);
    world.running.forward(2 * DAY);
    assert_eq!(studio.refresh(&restricted.refresh).await.body["error"], "invalid_grant");
    // And so does a trust's.
    world.update("Google", updates(|arguments| arguments.email_domain.cleared = true)).await.unwrap();
    trust(&admin, &provider.origin, json!({ "hd": ["acme.com"] }), "deployer").await;
    let trusted = studio_tokens(&studio, &provider, "Google", person("d")).await;
    world.running.forward(8 * DAY);
    assert_eq!(studio.refresh(&trusted.refresh).await.body["error"], "invalid_grant");
    // Unrestricted registration and an account's own grant go on to 90 days.
    world.running.forward(DAY);
    let keep = studio.owner().await;
    for _ in 0..6 {
        world.running.forward(13 * DAY);
        assert_eq!(studio.refresh(&keep.refresh).await.status, 200);
    }
}

async fn studio_tokens(studio: &Studio<'_>, provider: &Provider, name: &str, claims: Value) -> Tokens {
    let admitted = through_provider(studio, provider, name, claims).await;
    assert_eq!(admitted.status, 303, "{}", page_text(&admitted));
    let code = query(&Url::parse(&location(&admitted)).unwrap(), "code").unwrap();
    let issued = studio.exchange(&code, &studio.url("/studio/callback")).await.ok();
    Tokens { access: text(&issued, "access_token"), refresh: text(&issued, "refresh_token") }
}

#[tokio::test]
async fn a_deleted_trust_leaves_an_account_that_registered_its_providers_grant_and_one_that_did_not_nothing() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    world.add(Kind::Google, flags(|_| {})).await.unwrap();
    let editors = trust(&admin, &provider.origin, json!({ "hd": ["acme.com"] }), "deployer").await;
    let by_trust = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@acme.com", Some("acme.com"))).await;
    world.update("Google", updates(|arguments| arguments.registration = Some("open".to_owned()))).await.unwrap();
    // A sign-in made while registration is open registers whoever it admits, a trust matching too.
    let registered = studio_tokens(&studio, &provider, "Google", google("g-2", "bo@acme.com", Some("acme.com"))).await;
    assert_eq!(studio.call("access", &registered.access).await.ok()["role"], "deployer");
    admin.delete(&format!("trusts/{editors}")).await.ok();
    assert_eq!(studio.call("access", &registered.access).await.ok()["role"], "viewer");
    assert_eq!(studio.call("access", &by_trust.access).await.refused(), (401, "unauthorized"));
    assert_eq!(studio.refresh(&by_trust.refresh).await.body["error"], "invalid_grant");
}

#[tokio::test]
async fn users_add_for_the_address_of_a_provider_account_makes_it_a_users_add_account_that_keeps_its_id() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    world.add(Kind::Google, open(|arguments| arguments.hosted_domain.values = vec!["acme.com".to_owned()])).await.unwrap();
    let ana = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@acme.com", Some("acme.com"))).await;
    let id = text(&studio.call("access", &ana.access).await.ok()["principal"], "id");
    let arguments = UserArguments { email: "Ana@acme.com".to_owned(), role: Some("admin".to_owned()), ..UserArguments::default() };
    let invited = add_user(&world.running.host.store, &world.running.host.tokens, &arguments).await.unwrap().unwrap();
    assert_eq!(invited.said.as_deref(), Some("ana@acme.com signs in through Google already; it now has the role admin."));
    // The same account with the role given, its sign-in kept, and no restriction of the provider reaches it.
    let access = studio.call("access", &ana.access).await.ok();
    assert_eq!((access["principal"]["id"].as_str(), access["role"].as_str()), (Some(id.as_str()), Some("admin")));
    world.update("Google", updates(|arguments| arguments.hosted_domain.values = vec!["other.com".to_owned()])).await.unwrap();
    assert_eq!(studio.call("access", &ana.access).await.ok()["role"], "admin");
    let updated = audited(&admin, "account.updated").await;
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0]["metadata"], json!({ "role": "admin" }));
    // And it is never deleted as unused.
    world.running.forward(91 * DAY);
    maintained(&world.running).await;
    assert_eq!(account_of(&world, &id).await.kind, "password");
}

#[tokio::test]
async fn an_account_that_registered_is_deleted_once_unused_for_90_days_and_one_in_use_or_another_kind_is_not() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    world.add(Kind::Google, flags(|_| {})).await.unwrap();
    let editors = trust(&admin, &provider.origin, json!({ "hd": ["acme.com"] }), "deployer").await;
    let by_trust = studio_tokens(&studio, &provider, "Google", google("g-t", "t@acme.com", Some("acme.com"))).await;
    let trust_id = text(&studio.call("access", &by_trust.access).await.ok()["principal"], "id");
    admin.delete(&format!("trusts/{editors}")).await.ok();
    world.update("Google", updates(|arguments| arguments.registration = Some("open".to_owned()))).await.unwrap();
    let idle = studio_tokens(&studio, &provider, "Google", google("g-1", "a@gmail.com", None)).await;
    let daily = studio_tokens(&studio, &provider, "Google", google("g-2", "b@gmail.com", None)).await;
    let blocked = studio_tokens(&studio, &provider, "Google", google("g-3", "c@gmail.com", None)).await;
    let id_of = |tokens: &Tokens| {
        let (studio, access) = (&studio, tokens.access.clone());
        async move { text(&studio.call("access", &access).await.ok()["principal"], "id") }
    };
    let (idle_id, daily_id, blocked_id) = (id_of(&idle).await, id_of(&daily).await, id_of(&blocked).await);
    block_user(&world.running.host.store, &blocked_id).await.unwrap().unwrap();
    for _ in 0..8 {
        world.running.forward(10 * DAY);
        assert_eq!(studio.refresh(&daily.refresh).await.status, 200);
    }
    world.running.forward(11 * DAY);
    maintained(&world.running).await;
    let kept = |id: &str| {
        let store = &world.running.host.store;
        let id = id.to_owned();
        async move { telo_control_plane::in_read!(store, tx => account_by_id(&tx, &id).await).unwrap().is_some() }
    };
    assert!(!kept(&idle_id).await);
    assert!(kept(&daily_id).await && kept(&blocked_id).await && kept(&trust_id).await);
    let removed = audited(&world.running.admin().await, "account.removed").await;
    assert_eq!(removed.len(), 1);
    assert_eq!((removed[0]["target"]["id"].as_str(), removed[0]["metadata"].clone()), (Some(idle_id.as_str()), json!({ "reason": "unused" })));
    // Their person registers again at the next sign-in, as another account.
    let back = studio_tokens(&studio, &provider, "Google", google("g-1", "a@gmail.com", None)).await;
    assert_ne!(id_of(&back).await, idle_id);
}

#[tokio::test]
async fn a_blocked_account_is_refused_at_every_sign_in_until_unblocked_and_the_owner_cannot_be_blocked() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let admin = world.running.admin().await;
    let store = &world.running.host.store;
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let person = || json!({ "sub": "g-1", "name": "Ana", "email": "ana@gmail.com", "email_verified": true });
    let tokens = studio_tokens(&studio, &provider, "Google", person()).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    studio.owner().await;
    let owner = listed_users(store).await.unwrap()[0].split_whitespace().next().unwrap().to_owned();
    assert_eq!(block_user(store, &owner).await.unwrap().unwrap_err(), "the owner cannot be blocked");
    assert_eq!(block_user(store, "bo@acme.com").await.unwrap().unwrap_err(), "there is no account bo@acme.com");
    assert_eq!(block_user(store, &id).await.unwrap().unwrap(), "ana@gmail.com");
    assert_eq!(studio.call("access", &tokens.access).await.refused(), (401, "unauthorized"));
    assert_eq!(studio.refresh(&tokens.refresh).await.body["error"], "invalid_grant");
    for _ in 0..2 {
        let refused = through_provider(&studio, &provider, "Google", person()).await;
        assert_eq!(refused.status, 403);
        assert!(page_text(&refused).contains("<p>Your account on localhost is blocked.</p>"));
        assert!(!page_text(&refused).contains("Use another account"));
    }
    assert_eq!(unblock_user(store, &id).await.unwrap().unwrap(), "ana@gmail.com");
    assert_eq!(signed_as(&studio, &through_provider(&studio, &provider, "Google", person()).await).await.0, id);
    assert_eq!(audited(&admin, "account.blocked").await.len(), 1);
    assert_eq!(audited(&admin, "account.unblocked").await.len(), 1);
}

#[tokio::test]
async fn users_list_reset_and_remove_name_accounts_by_id_and_a_provider_account_has_no_password_to_reset() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    world.add(Kind::Github, open(|_| {})).await.unwrap();
    studio.owner().await;
    let tokens = studio_tokens(&studio, &provider, "GitHub", json!({})).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    assert_eq!(block_user(store, "octocat").await.unwrap().unwrap_err(), "there is no account octocat");
    block_user(store, &id).await.unwrap().unwrap();
    let lines = listed_users(store).await.unwrap();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("acc_") && lines[0].ends_with("sign-in code"), "{lines:?}");
    let columns: Vec<&str> = lines[1].split("  ").filter(|column| !column.is_empty()).map(str::trim).collect();
    assert_eq!(columns[..], [id.as_str(), "octocat (GitHub)", "-", "nothing", "GitHub, blocked"], "{lines:?}");
    let reset = reset_user(store, &world.running.host.tokens, &id).await.unwrap();
    assert_eq!(
        reset.err().as_deref(),
        Some("octocat (GitHub) signs in through GitHub and has no password. users add gives an address an account with one.")
    );
    assert_eq!(remove_user(store, &id).await.unwrap().ok().as_deref(), Some("octocat (GitHub)"));
    assert_eq!(listed_users(store).await.unwrap().len(), 1);
}

#[tokio::test]
async fn opening_registration_never_lets_the_id_token_exchange_issue_a_deploy_token() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let address = world.running.address.clone();
    let issuer = format!("{}/acme", provider.origin);
    world.add(Kind::Oidc, open(|arguments| arguments.issuer = Some(issuer.clone()))).await.unwrap();
    *provider.claims.lock().unwrap() = json!({ "iss": issuer, "aud": address, "sub": "ci-1" });
    let refused = support::Client::of(&address).exchange("id-token", json!({ "token": provider.id_token() })).await;
    assert_eq!(refused.status, 401, "{}", refused.body);
}

#[tokio::test]
async fn a_registered_account_is_a_federated_account_of_claims_alone_so_a_release_before_gives_it_nothing() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let tokens = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@gmail.com", None)).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    let account = account_of(&world, &id).await;
    // What that release reads: the kind, the issuer, the subject and the claims, and a trust to match them.
    assert_eq!(account.kind, "federated");
    let claims: serde_json::Map<String, Value> = serde_json::from_str(&account.claims_json.unwrap()).unwrap();
    let issuer = account.issuer.unwrap();
    let matched = telo_control_plane::in_read!(
        &world.running.host.store,
        tx => telo_control_plane::identity::trusts::matching_trust(&tx, &issuer, &claims).await
    )
    .unwrap();
    assert!(matched.is_none());
}

#[tokio::test]
async fn an_address_links_to_a_users_add_account_only_where_the_provider_is_authoritative_for_it() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    let admin_of = |email: &str| UserArguments { email: email.to_owned(), role: Some("admin".to_owned()), ..UserArguments::default() };
    for email in ["ana@gmail.com", "bo@acme.com", "cy@acme.com"] {
        add_user(store, &world.running.host.tokens, &admin_of(email)).await.unwrap().unwrap();
    }
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let issuer = format!("{}/acme", provider.origin);
    world.add(Kind::Oidc, open(|arguments| arguments.issuer = Some(issuer.clone()))).await.unwrap();
    let oidc = provider.origin.strip_prefix("https://").unwrap().split(':').next().unwrap().to_owned();
    // Google vouches for an address at gmail.com, and for one of a Workspace.
    let ana = through_provider(&studio, &provider, "Google", google("g-1", "ana@gmail.com", None)).await;
    assert_eq!(signed_as(&studio, &ana).await.1, "admin");
    let consumer = through_provider(&studio, &provider, "Google", google("g-2", "bo@acme.com", None)).await;
    assert_eq!(signed_as(&studio, &consumer).await.1, "viewer");
    // An `oidc` provider whose registration is open with no restriction vouches for none; once it is restricted it does.
    let any = json!({ "iss": issuer, "sub": "o-1", "email": "cy@acme.com", "email_verified": true });
    assert_eq!(signed_as(&studio, &through_provider(&studio, &provider, &oidc, any.clone()).await).await.1, "viewer");
    world.update(&oidc, updates(|arguments| arguments.email_domain.values = vec!["acme.com".to_owned()])).await.unwrap();
    let other = json!({ "iss": issuer, "sub": "o-2", "email": "cy@acme.com", "email_verified": true });
    assert_eq!(signed_as(&studio, &through_provider(&studio, &provider, &oidc, other).await).await.1, "admin");
}

#[tokio::test]
async fn users_add_gives_its_role_only_to_the_person_a_provider_vouched_the_address_for() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    // An earlier release kept any verified address and no facts: a consumer account's, at acme.com.
    let consumer = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@acme.com", None)).await;
    let consumer_id = text(&studio.call("access", &consumer.access).await.ok()["principal"], "id");
    telo_control_plane::in_write!(store, tx => {
        let sql = "UPDATE accounts SET email = ?, facts_json = NULL WHERE id = ?";
        tx.run(sql, telo_control_plane::values!["ana@acme.com", &consumer_id]).await.map(drop)
    })
    .unwrap();
    let unvouched = format!("ana@acme.com is shown for {consumer_id}, but Google does not vouch for it: name the account by its id, {consumer_id}.");
    assert_eq!(block_user(store, "ana@acme.com").await.unwrap().unwrap_err(), unvouched);
    assert_eq!(unblock_user(store, "ana@acme.com").await.unwrap().unwrap_err(), unvouched);
    assert_eq!(remove_user(store, "ana@acme.com").await.unwrap().unwrap_err(), unvouched);
    assert_eq!(reset_user(store, &world.running.host.tokens, "ana@acme.com").await.unwrap().err(), Some(unvouched));
    let admin_of = |email: &str| UserArguments { email: email.to_owned(), role: Some("admin".to_owned()), ..UserArguments::default() };
    let invited = add_user(store, &world.running.host.tokens, &admin_of("ana@acme.com")).await.unwrap().unwrap();
    assert_eq!(
        invited.said,
        Some(format!("ana@acme.com was shown for {consumer_id}, whose provider does not vouch for it; it no longer shows it."))
    );
    let access = studio.call("access", &consumer.access).await.ok();
    assert_eq!((access["principal"]["id"].as_str(), access["role"].as_str()), (Some(consumer_id.as_str()), Some("viewer")));
    assert_eq!(account_of(&world, &consumer_id).await.email, None);
    assert_eq!(remove_user(store, "ana@acme.com").await.unwrap().ok().as_deref(), Some("ana@acme.com"));
    assert_eq!(account_of(&world, &consumer_id).await.kind, "federated");
}

#[tokio::test]
async fn an_address_handed_on_at_the_provider_names_its_new_holder_to_users_add() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let id_of = |tokens: &Tokens| {
        let (studio, access) = (&studio, tokens.access.clone());
        async move { text(&studio.call("access", &access).await.ok()["principal"], "id") }
    };
    let former = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@gmail.com", None)).await;
    let former_id = id_of(&former).await;
    // The address is handed on: the new holder's sign-in takes it from the account that held it.
    let holder = studio_tokens(&studio, &provider, "Google", google("g-2", "ana@gmail.com", None)).await;
    let holder_id = id_of(&holder).await;
    assert_eq!(account_of(&world, &former_id).await.email, None);
    // And the former holder's own sign-in writes the address it has now.
    studio_tokens(&studio, &provider, "Google", google("g-1", "bo@gmail.com", None)).await;
    assert_eq!(account_of(&world, &former_id).await.email.as_deref(), Some("bo@gmail.com"));
    let arguments = UserArguments { email: "ana@gmail.com".to_owned(), role: Some("admin".to_owned()), ..UserArguments::default() };
    add_user(store, &world.running.host.tokens, &arguments).await.unwrap().unwrap();
    assert_eq!(account_of(&world, &holder_id).await.kind, "password");
    assert_eq!(account_of(&world, &former_id).await.kind, "federated");
}

#[tokio::test]
async fn a_password_an_earlier_release_set_on_a_provider_account_signs_in_only_once_its_provider_is_gone() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    // A password account keeps the sign-in page from forwarding straight to the one provider.
    // codeql[rust/hard-coded-cryptographic-value] a test's password.
    let password = "correct horse battery staple";
    with_password(&world.running, &studio, "bo@example.com", "viewer", password).await;
    // A trust is what admits the person once the provider is gone.
    trust(&world.running.admin().await, &provider.origin, json!({ "sub": ["g-1"] }), "viewer").await;
    let tokens = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@gmail.com", None)).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    // An earlier release's `users reset` gave the provider's account a link, and its person set a password.
    let host = &world.running.host;
    let (link, _) = telo_control_plane::in_write!(store, tx => {
        let account = account_by_id(&tx, &id).await?.unwrap();
        telo_control_plane::identity::accounts::invite(&tx, &host.tokens, &account).await
    })
    .unwrap();
    let set = studio.post("/sign-in", &[("invite", &link), ("password", password), ("password_again", password)], &[]).await;
    assert_eq!(set.status, 200, "{}", page_text(&set));
    let attempt = || async {
        let request = studio.begun(&studio.url("/studio/callback")).await;
        studio.post("/sign-in", &[("request", &request), ("email", "ana@gmail.com"), ("password", password)], &[]).await.status
    };
    let state = || async {
        telo_control_plane::in_read!(store, tx => {
            let account = account_by_id(&tx, &id).await?.unwrap();
            telo_control_plane::identity::accounts::sign_in_state(&tx, &account).await
        })
        .unwrap()
    };
    assert_eq!(attempt().await, 401);
    assert_eq!(state().await, "Google");
    assert_eq!(
        reset_user(store, &host.tokens, &id).await.unwrap().err().as_deref(),
        Some("ana@gmail.com signs in through Google and has no password. users add gives an address an account with one.")
    );
    provider_commands::remove(store, "Google").await.unwrap().unwrap();
    assert_eq!(attempt().await, 303);
    assert!(state().await.starts_with("password set, "));
}

#[tokio::test]
async fn a_set_password_link_never_goes_to_the_provider_and_signs_no_provider_account_in() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let (studio, host) = (Studio::new(&world.running), &world.running.host);
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let tokens = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@gmail.com", None)).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    // The link of an earlier release's `users reset`; with no password account, a sign-in goes straight to Google.
    let (invite, _) = telo_control_plane::in_write!(&host.store, tx => {
        let account = account_by_id(&tx, &id).await?.unwrap();
        telo_control_plane::identity::accounts::invite(&tx, &host.tokens, &account).await
    })
    .unwrap();
    assert_ne!(authorized_to(&studio).await.path(), "/sign-in");
    let at = begun_with(&studio, &studio.url("/"), &invite).await;
    let page = page_text(&page_at(&studio, &at).await);
    assert!(page.contains(">Set password</button>"), "{page}");
    let set = password_set(&studio, &at, PASSWORD, PASSWORD).await;
    assert_eq!((set.status, location(&set).as_str()), (200, ""), "{}", page_text(&set));
}

#[tokio::test]
async fn users_add_tells_that_the_account_it_took_over_is_blocked() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let tokens = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@gmail.com", None)).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    block_user(store, &id).await.unwrap().unwrap();
    let arguments = UserArguments { email: "ana@gmail.com".to_owned(), role: Some("admin".to_owned()), ..UserArguments::default() };
    let invited = add_user(store, &world.running.host.tokens, &arguments).await.unwrap().unwrap();
    assert_eq!(
        invited.said.as_deref(),
        Some("ana@gmail.com signs in through Google already; it now has the role admin. It is blocked: users unblock ana@gmail.com lets them sign in.")
    );
}

#[tokio::test]
async fn an_account_signed_out_is_judged_unused_by_its_last_refresh() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let tokens = studio_tokens(&studio, &provider, "Google", google("g-1", "ana@gmail.com", None)).await;
    let id = text(&studio.call("access", &tokens.access).await.ok()["principal"], "id");
    for _ in 0..8 {
        world.running.forward(11 * DAY);
        assert_eq!(studio.refresh(&tokens.refresh).await.status, 200);
    }
    let signed_out = studio.post("/oauth/revoke", &[("token", &tokens.refresh), ("client_id", "studio")], &[]).await;
    assert_eq!(signed_out.status, 200);
    let kept = || async {
        let store = &world.running.host.store;
        telo_control_plane::in_read!(store, tx => account_by_id(&tx, &id).await).unwrap().is_some()
    };
    world.running.forward(2 * DAY);
    maintained(&world.running).await;
    assert!(kept().await);
    world.running.forward(89 * DAY);
    maintained(&world.running).await;
    assert!(!kept().await);
}

#[tokio::test]
async fn a_provider_removed_or_closed_while_its_answer_is_held_signs_nobody_in() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    world.add(Kind::Google, open(|_| {})).await.unwrap();
    let held = |provider: &Provider| {
        let (reached, released) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
        *provider.hold.lock().unwrap() = Some((Arc::clone(&reached), Arc::clone(&released)));
        (reached, released)
    };
    let at = sent_to(&studio, "Google").await;
    let (reached, released) = held(&provider);
    let answer = answered_by(&studio, &provider, &at, google("g-1", "ana@gmail.com", None), &[]);
    let meanwhile = async {
        reached.notified().await;
        world.update("Google", updates(|arguments| arguments.registration = Some("closed".to_owned()))).await.unwrap();
        released.notify_one();
    };
    let (closed, ()) = tokio::join!(answer, meanwhile);
    assert!(is_refusal(&closed), "{}", page_text(&closed));
    world.update("Google", updates(|arguments| arguments.registration = Some("open".to_owned()))).await.unwrap();
    let at = sent_to(&studio, "Google").await;
    let (reached, released) = held(&provider);
    let answer = answered_by(&studio, &provider, &at, google("g-1", "ana@gmail.com", None), &[]);
    let meanwhile = async {
        reached.notified().await;
        provider_commands::remove(&world.running.host.store, "Google").await.unwrap().unwrap();
        released.notify_one();
    };
    let (removed, ()) = tokio::join!(answer, meanwhile);
    assert_eq!(removed.status, 410, "{}", page_text(&removed));
    let accounts = listed_users(&world.running.host.store).await.unwrap();
    assert_eq!(accounts.len(), 0);
}

#[tokio::test]
async fn what_a_provider_names_a_person_is_kept_and_printed_without_control_characters() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    world.add(Kind::Github, open(|_| {})).await.unwrap();
    *provider.github_user.lock().unwrap() = (200, json!({ "id": 583231, "login": "octo\u{1b}[2Jcat" }));
    studio_tokens(&studio, &provider, "GitHub", json!({})).await;
    let lines = listed_users(&world.running.host.store).await.unwrap();
    assert!(lines[0].contains("octo [2Jcat (GitHub)") && !lines[0].chars().any(char::is_control), "{lines:?}");
}

#[tokio::test]
async fn naming_projects_or_none_to_a_registration_grant_clears_its_stages() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let admin = world.running.admin().await;
    let of = workspace(&world.running, &admin).await;
    world.add(Kind::Google, open(|arguments| arguments.email_domain.values = vec!["acme.com".to_owned()])).await.unwrap();
    let stages_of = || async {
        let store = &world.running.host.store;
        telo_control_plane::in_read!(store, tx => provider_by_name(&tx, "Google").await).unwrap().unwrap().grant.stages
    };
    world
        .update("Google", updates(|arguments| {
            arguments.role = Some("deployer".to_owned());
            arguments.projects = vec![of.project.clone()];
            arguments.stages = vec![of.stage.clone()];
        }))
        .await
        .unwrap();
    assert_eq!(stages_of().await, Some(vec![of.stage.clone()]));
    world.update("Google", updates(|arguments| arguments.all_projects = true)).await.unwrap();
    assert_eq!(stages_of().await, None);
}

#[tokio::test]
async fn an_update_asks_its_provider_only_for_an_organization_it_does_not_keep() {
    let provider = Provider::start().await;
    let world = world(&[&provider], provider.hosts()).await;
    let studio = Studio::new(&world.running);
    let store = &world.running.host.store;
    world.add(Kind::Github, open(|arguments| arguments.organization.values = vec!["acme".to_owned(), "beta".to_owned()])).await.unwrap();
    // A member of beta alone signs in.
    *provider.github_organizations.lock().unwrap() = json!([{ "state": "active", "organization": { "id": 5678, "login": "beta" } }]);
    let member = studio_tokens(&studio, &provider, "GitHub", json!({})).await;
    assert_eq!(studio.call("access", &member.access).await.ok()["role"], "viewer");
    // With GitHub down, everything it need not be asked for is written.
    *provider.down.lock().unwrap() = true;
    world.update("GitHub", updates(|arguments| arguments.registration = Some("closed".to_owned()))).await.unwrap();
    world.update("GitHub", updates(|arguments| arguments.name = Some("Hub".to_owned()))).await.unwrap();
    world
        .update("Hub", updates(|arguments| {
            arguments.role = Some("deployer".to_owned());
            arguments.all_projects = true;
        }))
        .await
        .unwrap();
    world
        .update("Hub", updates(|arguments| {
            arguments.client_id = Some("other".to_owned());
            arguments.client_secret = Some("new".to_owned());
        }))
        .await
        .unwrap();
    world.update("Hub", updates(|arguments| arguments.organization.values = vec!["ACME".to_owned()])).await.unwrap();
    assert_eq!(studio.call("access", &member.access).await.refused(), (401, "unauthorized"));
    // A value kept keeps its id, whatever GitHub says of it now; one not kept is asked for.
    *provider.down.lock().unwrap() = false;
    *provider.github_logins.lock().unwrap() = vec![("acme".to_owned(), 9999), ("beta".to_owned(), 5678)];
    world.update("Hub", updates(|arguments| arguments.organization.values = vec!["acme".to_owned(), "beta".to_owned()])).await.unwrap();
    let ids = || async {
        let provider = telo_control_plane::in_read!(store, tx => provider_by_name(&tx, "Hub").await).unwrap().unwrap();
        provider.restrictions.organizations.iter().map(|entry| (entry.value.clone(), entry.id.clone())).collect::<Vec<_>>()
    };
    let kept = vec![("acme".to_owned(), Some("1234".to_owned())), ("beta".to_owned(), Some("5678".to_owned()))];
    assert_eq!(ids().await, kept);
    // A value not kept cannot be asked for: nothing is written, whatever else the update says.
    *provider.down.lock().unwrap() = true;
    let before = provider_commands::listed(store).await.unwrap();
    let refused = world
        .update("Hub", updates(|arguments| {
            arguments.organization.values = vec!["acme".to_owned(), "gamma".to_owned()];
            arguments.registration = Some("open".to_owned());
        }))
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(provider_commands::listed(store).await.unwrap(), before);
    assert_eq!(ids().await, kept);
    world
        .update("Hub", updates(|arguments| {
            arguments.organization.cleared = true;
            arguments.role = Some("viewer".to_owned());
            arguments.no_projects = true;
        }))
        .await
        .unwrap();
    assert!(ids().await.is_empty());
}

/// A terms file of its own, held by the directory it was written to.
fn terms_file(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = support::state_dir();
    let file = directory.path().join("terms.yaml");
    std::fs::write(&file, format!("title: Playground terms\nbody: {body}\n")).unwrap();
    (directory, file)
}

#[tokio::test]
async fn with_terms_set_a_new_person_meets_the_terms_above_the_buttons_and_nothing_after_one_press_with_one_provider_or_three() {
    for names in [&["Google"][..], &["Google", "GitHub", "Microsoft"][..]] {
        let provider = Provider::start().await;
        let (_directory, file) = terms_file("Store no secrets.");
        let world = world_with_terms(&[&provider], provider.hosts(), Some(file)).await;
        let studio = Studio::new(&world.running);
        for name in names {
            let kind = match *name {
                "Google" => Kind::Google,
                "GitHub" => Kind::Github,
                _ => Kind::Microsoft,
            };
            world.add(kind, open(|arguments| arguments.name = Some((*name).to_owned()))).await.unwrap();
        }
        // The page is shown even with one provider, the sentence and its fold above every way to sign in.
        let at = authorized_to(&studio).await;
        assert_eq!(at.path(), "/sign-in");
        let html = page_text(&studio.get(&format!("{}?{}", at.path(), at.query().unwrap()), &[]).await);
        let sentence = html.find("By signing in you accept the Terms of localhost.").unwrap();
        assert!(html[sentence..].contains("<summary>Terms of localhost</summary>"), "{html}");
        assert!(html.contains("Playground terms") && html.contains("Store no secrets."), "{html}");
        assert!(sentence < html.find("Continue with Google").unwrap() && sentence < html.find("Other ways to sign in").unwrap());
        // One press, the provider's answer, and the sign-in is complete: no page of the control plane between.
        let request = query(&at, "request").unwrap();
        let google_id = world.id_of("Google").await;
        let begun = studio.post("/sign-in", &[("request", &request), ("identity_provider", &google_id)], &[]).await;
        assert_eq!(begun.status, 303, "{}", page_text(&begun));
        let sent = Url::parse(&location(&begun)).unwrap();
        let answered = answered_by(&studio, &provider, &sent, google("g-1", "ana@gmail.com", None), &[]).await;
        let (id, _) = signed_as(&studio, &answered).await;
        let version = world.running.host.terms.as_ref().unwrap().version.clone();
        assert_eq!(account_of(&world, &id).await.terms_version.as_deref(), Some(version.as_str()));
    }
}

#[tokio::test]
async fn a_device_signed_in_with_terms_set_has_its_account_keep_the_version_the_page_showed() {
    let (_directory, file) = terms_file("Be kind.");
    let provider = Provider::start().await;
    let world = world_with_terms(&[&provider], provider.hosts(), Some(file)).await;
    let (running, studio) = (&world.running, Studio::new(&world.running));
    let address = running.address.clone();
    let asked = studio.post("/oauth/device/code", &[("client_id", "studio"), ("resource", &address)], &[]).await.ok();
    let complete = text(&asked, "verification_uri_complete");
    let page = page_text(&studio.get(complete.strip_prefix(&address).unwrap(), &[]).await);
    assert!(page.contains("By signing in you accept the Terms of localhost."), "{page}");
    let request = page.split("name=\"request\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_owned();
    let code = create_sign_in_code(&running.host.store, &running.host.tokens).await.unwrap().code;
    assert_eq!(studio.post("/sign-in", &[("request", &request), ("code", &code)], &[]).await.status, 200);
    let version = running.host.terms.as_ref().unwrap().version.clone();
    let owner = telo_control_plane::in_read!(&running.host.store, tx => telo_control_plane::identity::accounts::owner(&tx).await).unwrap();
    assert_eq!(owner.terms_version.as_deref(), Some(version.as_str()));
}

#[tokio::test]
async fn a_set_password_link_that_signs_in_shows_the_terms_and_its_account_keeps_their_version() {
    let (_directory, file) = terms_file("Store no secrets.");
    let mut options = Options::default();
    options.variables.push(("TELO_CONTROL_PLANE_TERMS_FILE", file.display().to_string()));
    let running = Running::start(options).await.unwrap();
    let studio = Studio::new(&running);
    let invite = invited(&running, "ana@example.com", "viewer").await;
    let at = begun_with(&studio, &studio.url("/"), &invite).await;
    let page = page_text(&page_at(&studio, &at).await);
    assert!(page.contains("By signing in you accept the Terms of localhost.") && page.contains("Store no secrets."), "{page}");
    assert_eq!(password_set(&studio, &at, PASSWORD, PASSWORD).await.status, 303);
    let account = telo_control_plane::in_read!(&running.host.store, tx => {
        telo_control_plane::identity::accounts::account_by_email(&tx, "ana@example.com").await
    });
    let version = running.host.terms.as_ref().unwrap().version.clone();
    assert_eq!(account.unwrap().unwrap().terms_version, Some(version));
}
