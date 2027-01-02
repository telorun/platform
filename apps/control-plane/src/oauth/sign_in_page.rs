//! The sign-in page and the identity provider's callback: a password, a sign-in code or the identity provider
//! completes an authorization request; a device's user code is verified once its person signed in; a set-password
//! link sets a password and answers the authorization it came with. Everything a later form needs travels in the
//! form, never in a cookie. No Node twin.

use telorun_deploy_protocol::{decode_base64url, encode_base64url, TokenKind};
use telorun_http_transport::http::header::LOCATION;

use super::authorize::redirected;
use super::html::{error, escape, fold, form, link_button, page, prose, provider_buttons, text, Field, ProviderButton};
use super::provider_icons::icon_of;
use super::{endpoint, form as read_form, header_name, Fields, CLIENT_ID, SIGN_IN_PAGE_PATH};
use crate::bounds::{PASSWORD_ITERATIONS, SECOND};
use crate::error::Failure;
use crate::host::Host;
use crate::identity::accounts::{
    accept_terms, account_by_email, account_by_id, audited, federated_account, grant_of, invited, normalized_email, provider_of, use_invite,
    AccountRow, FEDERATED,
};
use crate::identity::authorizations::{
    begin_request, decide_device, end_request, issue_code, new_secret, normalized_user_code, note_identity_round,
    note_terms_shown, request_by_id, request_by_identity_state, s256, secret_hash, shown_user_code, signed_in, take_identity_round,
    waiting_device, NewRequest, RequestRow, AUTHORIZE, DEVICE,
};
use crate::identity::providers::flow::{self, Context, Trouble};
use crate::identity::providers::{provider_by_id, providers, Provider, CALLBACK_PATH};
use crate::identity::passwords::{derive, new_salt, password_field, refused_password, verify, wait_after};
use crate::identity::sign_in_codes::redeem_for_owner;
use crate::identity::tokens::hash_of_ours;
use crate::instants::instant;
use crate::protocol::message::{Incoming, Outgoing};
use crate::store::Tx;
use crate::{in_read, in_write, values};

const OVER: &str = "This sign-in is over. Start it again from Studio or the CLI.";

fn action(host: &Host) -> String {
    endpoint(host, SIGN_IN_PAGE_PATH)
}

/// A sign-in code is never written into a query: the page that started the sign-in reads it from the fragment.
fn to_studio_with_code(host: &Host, code: &str) -> Outgoing {
    let location = format!("{}/#sign-in-code={}", host.address, encode_component(code));
    Outgoing::empty(303).header(LOCATION, location).header(header_name("referrer-policy"), "no-referrer")
}

fn encode_component(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

fn is_sign_in_code(text: &str) -> bool {
    text.starts_with(TokenKind::SignInCode.prefix())
}

pub async fn shown(host: &Host, query: Vec<(String, String)>) -> Result<Outgoing, Failure> {
    let Ok(fields) = Fields::new(query) else {
        return Ok(page(400, "Sign in", &text("The sign-in address is malformed.")));
    };
    if let Some(invite) = fields.get("invite") {
        return invite_page(host, invite, fields.get("request"), None).await;
    }
    if let Some(id) = fields.get("request") {
        let request = in_read!(&host.store, tx => request_by_id(&tx, id).await)?;
        return match request {
            Some(request) if request.account_id.is_none() => sign_in_page(host, &request, None).await,
            _ => Ok(page(410, &titled(host), &text(OVER))),
        };
    }
    if let Some(code) = fields.get("user_code").or_else(|| fields.get("code").filter(|code| !is_sign_in_code(code))) {
        return device_sign_in(host, code).await;
    }
    if let Some(code) = fields.get("code") {
        return Ok(to_studio_with_code(host, code));
    }
    Ok(code_page(host, None))
}

pub async fn posted(host: &Host, incoming: Incoming) -> Result<Outgoing, Failure> {
    let Ok(fields) = Fields::new(read_form(host, incoming).await?) else {
        return Ok(page(400, "Sign in", &text("The form is malformed.")));
    };
    if let Some(invite) = fields.get("invite") {
        return set_password(
            host,
            invite,
            fields.get("request"),
            // codeql[rust/hard-coded-cryptographic-value] an absent field is the empty password, which `refused_password` refuses.
            fields.get("password").unwrap_or(""),
            fields.get("password_again").unwrap_or(""),
        )
        .await;
    }
    let Some(id) = fields.get("request") else {
        return match fields.get("code") {
            Some(code) if is_sign_in_code(code) => Ok(to_studio_with_code(host, code)),
            Some(code) => device_sign_in(host, code).await,
            None => Ok(code_page(host, Some("Enter a code."))),
        };
    };
    if let Some(consent) = fields.get("consent") {
        return device_verification(host, id, consent, fields.get("user_code"), fields.get("decision")).await;
    }
    let request = in_read!(&host.store, tx => request_by_id(&tx, id).await)?;
    let Some(request) = request.filter(|request| request.account_id.is_none()) else {
        return Ok(page(410, &titled(host), &text(OVER)));
    };
    if let Some(provider) = fields.get("identity_provider") {
        return identity_begin(host, &request, provider, fields.get("select_account").is_some()).await;
    }
    if let Some(code) = fields.get("code") {
        return owner_sign_in(host, &request, code).await;
    }
    match (fields.get("email"), fields.get("password")) {
        (Some(email), Some(password)) => password_sign_in(host, &request, email, password).await,
        _ => sign_in_page(host, &request, Some("Enter your email and password.")).await,
    }
}

/// The page that starts with nothing: a code from a terminal, a sign-in code or a device's.
fn code_page(host: &Host, problem: Option<&str>) -> Outgoing {
    let field =
        Field::Text { name: "code", label: "Code from a terminal", value: "", kind: "text", autocomplete: "off" };
    let body = format!(
        "{}{}",
        problem.map(error).unwrap_or_default(),
        form(&action(host), &[field], &[("go", "1", "Continue")])
    );
    page(if problem.is_some() { 400 } else { 200 }, "Sign in", &body)
}

/// What the page and the pages it leads to are titled: the control plane by its name.
fn titled(host: &Host) -> String {
    format!("Sign in to {}", host.name)
}

/// The sentence that signing in accepts the terms, and the terms folded under it.
fn terms_notice(host: &Host) -> String {
    let Some(terms) = &host.terms else { return String::new() };
    let name = &host.name;
    let shown = format!("<p><strong>{}</strong></p>{}", escape(&terms.title), prose(&terms.body));
    let mut notice = text(&format!("By signing in you accept the Terms of {name}."));
    notice.push_str(&fold(&format!("Terms of {name}"), false, &shown));
    notice
}

/// The terms as a page signing in through `request` shows them, the version noted: it is what its account accepts.
async fn terms_shown(host: &Host, request: &RequestRow) -> Result<String, Failure> {
    if let Some(terms) = &host.terms {
        in_write!(&host.store, tx => note_terms_shown(&tx, &request.id, &terms.version).await)?;
    }
    Ok(terms_notice(host))
}

async fn sign_in_page(host: &Host, request: &RequestRow, problem: Option<&str>) -> Result<Outgoing, Failure> {
    let kept = in_read!(&host.store, tx => providers(&tx).await)?;
    let id = request.id.as_str();
    let terms = terms_shown(host, request).await?;
    let mut body = problem.map(error).unwrap_or_default();
    if request.kind == DEVICE {
        body.push_str(&text("Sign in, then approve the device that asked."));
    }
    body.push_str(&terms);
    let mut ways = form(
        &action(host),
        &[
            Field::Hidden("request", id),
            Field::Text { name: "email", label: "Email", value: "", kind: "email", autocomplete: "username" },
            Field::Text {
                name: "password",
                label: "Password",
                value: "",
                kind: "password",
                autocomplete: "current-password",
            },
        ],
        &[("sign_in", "1", "Sign in")],
    );
    let code = Field::Text { name: "code", label: "Sign-in code", value: "", kind: "text", autocomplete: "off" };
    ways.push_str(&form(
        &action(host),
        &[Field::Hidden("request", id), code],
        &[("sign_in_code", "1", "Sign in with a code")],
    ));
    if kept.is_empty() {
        body.push_str(&ways);
    } else {
        let buttons: Vec<ProviderButton<'_>> = kept
            .iter()
            .map(|provider| ProviderButton { id: &provider.id, name: &provider.name, icon: icon_of(provider.kind) })
            .collect();
        body.push_str(&provider_buttons(&action(host), id, &buttons));
        body.push_str(&fold("Other ways to sign in", problem.is_some(), &ways));
    }
    Ok(page(if problem.is_some() { 401 } else { 200 }, &titled(host), &body))
}

/// A device's user code: verified once its person signed in, so it is carried along until then.
async fn device_sign_in(host: &Host, code: &str) -> Result<Outgoing, Failure> {
    let Some(user_code) = normalized_user_code(code) else {
        return Ok(code_page(host, Some("That is no code of this control plane.")));
    };
    let request = NewRequest {
        kind: DEVICE,
        client_id: CLIENT_ID.to_owned(),
        redirect_uri: None,
        state: None,
        code_challenge: None,
        dpop_jkt: None,
        resources: Vec::new(),
        user_code: Some(user_code),
    };
    let request = in_write!(&host.store, tx => begin_request(&tx, request.clone()).await)?;
    sign_in_page(host, &request, None).await
}

/// What a person signed in as an account comes to.
enum Completion {
    /// The sign-in was answered already, or is over.
    Over,
    Blocked,
    /// The account may do nothing here.
    Nothing,
    /// The authorization code, or a device's consent secret.
    Secret(String),
}

fn blocked(host: &Host) -> Outgoing {
    page(403, &titled(host), &text(&format!("Your account on {} is blocked.", host.name)))
}

/// The person signed in as `account`.
async fn complete(host: &Host, request: &RequestRow, account: &AccountRow) -> Result<Outgoing, Failure> {
    let done = completion(host, request, account).await?;
    completed(host, request, done).await
}

async fn completion(host: &Host, request: &RequestRow, account: &AccountRow) -> Result<Completion, Failure> {
    let (id, account_id) = (request.id.clone(), account.id.clone());
    in_write!(&host.store, tx => {
        let Some(request) = request_by_id(&tx, &id).await?.filter(|request| request.account_id.is_none()) else {
            return Ok(Completion::Over);
        };
        let request_terms = request.terms_version.clone();
        let Some(account) = account_by_id(&tx, &account_id).await? else { return Ok(Completion::Over) };
        if account.blocked_at.is_some() {
            return Ok(Completion::Blocked);
        }
        if grant_of(&tx, &account).await?.is_none() {
            return Ok(Completion::Nothing);
        }
        let consent = signed_in(&tx, &id, &account.id).await?;
        // What the page showed is what the account accepted by signing in.
        if let Some(version) = request_terms.as_deref() {
            accept_terms(&tx, &account.id, version).await?;
        }
        Ok(Completion::Secret(match request.kind.as_str() {
            AUTHORIZE => issue_code(&tx, &id).await?,
            _ => consent,
        }))
    })
}

/// The answer to a completion: an authorization request's at its redirect, a device's goes on to its user code.
async fn completed(host: &Host, request: &RequestRow, done: Completion) -> Result<Outgoing, Failure> {
    let secret = match done {
        Completion::Over => return Ok(page(410, &titled(host), &text(OVER))),
        Completion::Blocked => return Ok(blocked(host)),
        Completion::Nothing => return Ok(refusal_page(host, request, None, "")),
        Completion::Secret(secret) => secret,
    };
    if request.kind == AUTHORIZE {
        let redirect =
            request.redirect_uri.as_deref().ok_or_else(|| Failure::internal("an authorization has no redirect"))?;
        return redirected(host, redirect, &[("code", &secret)], request.state.as_deref());
    }
    device_verification(host, &request.id, &secret, request.user_code.as_deref(), None).await
}

/// The one page of a refusal, whatever its reason, which is in the log alone: where a provider's account was the
/// person, **Use another account** goes back to the provider asking which account to use.
fn refusal_page(host: &Host, request: &RequestRow, provider: Option<&Provider>, who: &str) -> Outgoing {
    let name = &host.name;
    let mut body = match provider {
        Some(provider) => text(&format!(
            "Your {} account{who} cannot register on {name}. Use another account, or ask whoever runs {name}.",
            provider.of_what()
        )),
        None => text(&format!("Your account cannot sign in to {name}. Ask whoever runs {name}.")),
    };
    if let Some(provider) = provider {
        body.push_str(&form(
            &action(host),
            &[Field::Hidden("request", &request.id), Field::Hidden("select_account", "1")],
            &[("identity_provider", &provider.id, "Use another account")],
        ));
    }
    page(403, &titled(host), &body)
}

async fn owner_sign_in(host: &Host, request: &RequestRow, code: &str) -> Result<Outgoing, Failure> {
    let Some(hash) = hash_of_ours(code.trim(), TokenKind::SignInCode, &host.address) else {
        return sign_in_page(host, request, Some("That is no sign-in code of this control plane.")).await;
    };
    let owner = in_write!(&host.store, tx => redeem_for_owner(&tx, &hash).await)?;
    match owner {
        Some(owner) => complete(host, request, &owner).await,
        None => sign_in_page(host, request, Some("That sign-in code is used or over; print another.")).await,
    }
}

struct Stored {
    account: AccountRow,
    derived: Vec<u8>,
    salt: Vec<u8>,
    iterations: u32,
}

async fn password_sign_in(host: &Host, request: &RequestRow, email: &str, password: &str) -> Result<Outgoing, Failure> {
    let wrong = "The email or password is wrong.";
    let found: Option<Stored> = match normalized_email(email) {
        None => None,
        Some(email) => in_read!(&host.store, tx => stored_password(&tx, host, &email).await)?,
    };
    let Some(stored) = found else {
        // As long as a password that is wrong: nothing tells which emails have an account.
        // codeql[rust/hard-coded-cryptographic-value] a derivation whose result is discarded, run only so a missing account takes as long as a wrong password.
        derive(&host.limits.password_hashes, password, &[0; 16], PASSWORD_ITERATIONS).await?;
        return sign_in_page(host, request, Some(wrong)).await;
    };
    let now = host.store.now();
    if let Some(until) = stored.account.sign_in_wait_until.filter(|until| *until > now) {
        let seconds = (until - now + SECOND - 1) / SECOND;
        let why = format!("Too many failed sign-ins for this account. Try again in {seconds} seconds.");
        return sign_in_page(host, request, Some(&why)).await;
    }
    let hashes = &host.limits.password_hashes;
    let held = verify(hashes, password, &stored.salt, stored.iterations, stored.derived).await?;
    let rehashed = match held && stored.iterations < PASSWORD_ITERATIONS {
        true => {
            let salt = new_salt()?;
            let derived = derive(hashes, password, &salt, PASSWORD_ITERATIONS).await?;
            Some((salt, derived))
        }
        false => None,
    };
    let id = stored.account.id.clone();
    in_write!(&host.store, tx => {
        if held {
            tx.run("UPDATE accounts SET failed_sign_ins = 0, sign_in_wait_until = NULL WHERE id = ?", values![&id]).await?;
            if let Some((salt, derived)) = &rehashed {
                write_password(&tx, host, &id, salt, derived).await?;
            }
            return Ok(());
        }
        let failures = match tx.get("SELECT failed_sign_ins FROM accounts WHERE id = ?", values![&id]).await? {
            Some(mut row) => row.take::<i64>("failed_sign_ins")? + 1,
            None => return Ok(()),
        };
        let sql = "UPDATE accounts SET failed_sign_ins = ?, sign_in_wait_until = ? WHERE id = ?";
        tx.run(sql, values![failures, wait_after(failures, tx.now), &id]).await?;
        Ok(())
    })?;
    if held {
        complete(host, request, &stored.account).await
    } else {
        sign_in_page(host, request, Some(wrong)).await
    }
}

/// Whether no password signs `account` in. One an earlier release's `users reset` set on a provider's account would
/// renew a sign-in the provider is never asked about; with its provider gone, it is the account's only way in.
async fn signs_in_through_provider(tx: &Tx<'_>, account: &AccountRow) -> Result<bool, Failure> {
    Ok(account.kind == FEDERATED && provider_of(tx, account).await?.is_some())
}

async fn stored_password(tx: &Tx<'_>, host: &Host, email: &str) -> Result<Option<Stored>, Failure> {
    let Some(account) = account_by_email(tx, email).await? else { return Ok(None) };
    if signs_in_through_provider(tx, &account).await? {
        return Ok(None);
    }
    let (Some(sealed), Some(salt), Some(iterations)) =
        (account.password_sealed.clone(), account.password_salt.clone(), account.password_iterations)
    else {
        return Ok(None);
    };
    let derived = host.keys.system(tx).await?.unseal(&sealed, &password_field(&account.id))?;
    let derived = decode_base64url(&derived).ok_or_else(|| Failure::internal("a password does not read"))?;
    let iterations = u32::try_from(iterations).map_err(|_| Failure::internal("a password's iterations do not read"))?;
    Ok(Some(Stored { account, derived, salt, iterations }))
}

async fn write_password(tx: &Tx<'_>, host: &Host, id: &str, salt: &[u8], derived: &[u8]) -> Result<(), Failure> {
    let sealed = host.keys.system(tx).await?.seal(&encode_base64url(derived), &password_field(id))?;
    let sql = "UPDATE accounts SET password_sealed = ?, password_salt = ?, password_iterations = ?, \
               password_set_at = ?, failed_sign_ins = 0, sign_in_wait_until = NULL WHERE id = ?";
    tx.run(sql, values![sealed, salt.to_vec(), i64::from(PASSWORD_ITERATIONS), tx.now, id]).await?;
    Ok(())
}

/// The authorization that setting `account`'s password goes on to answer: the one named, where it still waits and the
/// account signs in by password.
async fn answered_by_password(tx: &Tx<'_>, request: Option<&str>, account: &AccountRow) -> Result<Option<RequestRow>, Failure> {
    let Some(id) = request else { return Ok(None) };
    if signs_in_through_provider(tx, account).await? {
        return Ok(None);
    }
    let request = request_by_id(tx, id).await?;
    Ok(request.filter(|request| request.kind == AUTHORIZE && request.account_id.is_none()))
}

/// Where a set-password link leads: the form that sets the password and, where `request` still waits, signs in.
async fn invite_page(host: &Host, invite: &str, request: Option<&str>, problem: Option<&str>) -> Result<Outgoing, Failure> {
    let found = match hash_of_ours(invite, TokenKind::Invite, &host.address) {
        Some(hash) => in_read!(&host.store, tx => match invited(&tx, &hash).await? {
            Some(account) => {
                let request = answered_by_password(&tx, request, &account).await?;
                Ok(Some((account, request)))
            }
            None => Ok(None),
        })?,
        None => None,
    };
    let Some((account, request)) = found else {
        let why = "This set-password link is used or over. Ask for another: telo-control-plane users reset <email>.";
        let body = format!("{}{}{}", text(why), text("If you just set it, sign in with it."), open_studio(host));
        return Ok(page(410, "Set your password", &body));
    };
    let (who, name) = (account.name(), &host.name);
    let choose = format!("Choose the password {who} signs in with.");
    let mut body = problem.map(error).unwrap_or_default();
    let mut fields = vec![Field::Hidden("invite", invite)];
    let label = match &request {
        Some(request) => {
            body.push_str(&text(&format!(
                "{choose} You are then signed in to {name} as {who}; any other sign-in to it in this browser ends."
            )));
            body.push_str(&terms_shown(host, request).await?);
            fields.push(Field::Hidden("request", &request.id));
            "Set password and sign in"
        }
        None => {
            body.push_str(&text(&choose));
            "Set password"
        }
    };
    for (name, label) in [("password", "Password"), ("password_again", "Password again")] {
        fields.push(Field::Text { name, label, value: "", kind: "password", autocomplete: "new-password" });
    }
    body.push_str(&form(&action(host), &fields, &[("set", "1", label)]));
    Ok(page(if problem.is_some() { 400 } else { 200 }, "Set your password", &body))
}

/// Sets the password and answers `request` as a password sign-in does, or says the password is set where it no
/// longer waits.
async fn set_password(
    host: &Host,
    invite: &str,
    request: Option<&str>,
    password: &str,
    again: &str,
) -> Result<Outgoing, Failure> {
    let Some(hash) = hash_of_ours(invite, TokenKind::Invite, &host.address) else {
        return invite_page(host, invite, request, None).await;
    };
    if password != again {
        return invite_page(host, invite, request, Some("The two passwords differ.")).await;
    }
    if let Some(why) = refused_password(password) {
        return invite_page(host, invite, request, Some(&why)).await;
    }
    let Some(account) = in_read!(&host.store, tx => invited(&tx, &hash).await)? else {
        return invite_page(host, invite, request, None).await;
    };
    let salt = new_salt()?;
    let derived = derive(&host.limits.password_hashes, password, &salt, PASSWORD_ITERATIONS).await?;
    let set = in_write!(&host.store, tx => {
        if !use_invite(&tx, &hash).await? {
            return Ok(None);
        }
        write_password(&tx, host, &account.id, &salt, &derived).await?;
        audited(&tx, "account.password_set", &account, serde_json::json!({})).await?;
        answered_by_password(&tx, request, &account).await.map(Some)
    })?;
    let Some(waiting) = set else {
        return invite_page(host, invite, request, None).await;
    };
    let Some(waiting) = waiting else { return Ok(password_set_page(host)) };
    match completion(host, &waiting, &account).await? {
        Completion::Over => Ok(password_set_page(host)),
        done => completed(host, &waiting, done).await,
    }
}

/// What follows a password set without a sign-in.
fn password_set_page(host: &Host) -> Outgoing {
    let address = &host.address;
    let studio = open_studio(host);
    let next = match !studio.is_empty() {
        true => format!("Sign in with it in Studio, or with telo auth login {address}."),
        false => format!("Sign in with it from Studio desktop, adding the server {address}, or with telo auth login {address}."),
    };
    page(200, "Your password is set", &format!("{}{studio}", text(&next)))
}

/// The button that opens Studio; nothing where none is served.
fn open_studio(host: &Host) -> String {
    host.studio.origin(&host.address).map(|origin| link_button(&format!("{origin}/"), "Open Studio")).unwrap_or_default()
}

fn context(host: &Host) -> Context<'_> {
    Context { http: &host.identity_http, issuers: &host.issuers, hosts: &host.provider_hosts, now: host.store.now() }
}

/// Sends a person to the provider `provider_id` names, which alone may answer this sign-in, asking it which account to
/// use where `select_account`.
pub(super) async fn identity_begin(
    host: &Host,
    request: &RequestRow,
    provider_id: &str,
    select_account: bool,
) -> Result<Outgoing, Failure> {
    let loaded = in_read!(&host.store, tx => {
        match provider_by_id(&tx, provider_id).await? {
            Some(provider) => provider.loaded(&tx, &host.keys).await.map(Some),
            None => Ok(None),
        }
    })?;
    let Some(loaded) = loaded else {
        return sign_in_page(host, request, Some("Signing in through that provider is off.")).await;
    };
    let ((state, _), (nonce, _), (verifier, _)) = (new_secret()?, new_secret()?, new_secret()?);
    let redirect = endpoint(host, CALLBACK_PATH);
    let begun = flow::begin(&context(host), &loaded, &redirect, &state, &nonce, &s256(&verifier), select_account).await;
    let url = match begun {
        Ok(url) => url,
        Err(Trouble::Unreachable(why) | Trouble::Refused(why)) => {
            tracing::warn!(provider = %loaded.provider.name, reason = %why, "the identity provider could not be asked");
            return Ok(unreachable(host, &loaded.provider.name));
        }
    };
    let (id, provider_id) = (request.id.clone(), loaded.provider.id.clone());
    in_write!(&host.store, tx => note_identity_round(&tx, &id, &provider_id, &state, &nonce, &verifier).await)?;
    Ok(Outgoing::empty(303).header(LOCATION, url).header(header_name("referrer-policy"), "no-referrer"))
}

fn unreachable(host: &Host, name: &str) -> Outgoing {
    page(502, &titled(host), &text(&format!("{name} cannot be reached now. Try again shortly.")))
}

pub async fn callback(host: &Host, query: Vec<(String, String)>) -> Result<Outgoing, Failure> {
    let title = titled(host);
    let refused = |status: u16, why: &str| Ok(page(status, &title, &text(why)));
    let Ok(fields) = Fields::new(query) else { return refused(400, "The answer is malformed.") };
    let Some(state) = fields.get("state") else { return refused(400, "The answer names no sign-in.") };
    let found = in_read!(&host.store, tx => {
        let Some(request) = request_by_identity_state(&tx, state).await? else { return Ok(None) };
        let Some(provider_id) = request.identity_provider_id.clone() else { return Ok(None) };
        match provider_by_id(&tx, &provider_id).await? {
            Some(provider) => Ok(Some((request, provider.loaded(&tx, &host.keys).await?))),
            None => Ok(None),
        }
    })?;
    let Some((request, loaded)) = found.filter(|(request, _)| request.account_id.is_none()) else {
        return refused(410, OVER);
    };
    // Whoever answers first takes the round: a second answer, or one of an earlier round, finds the sign-in over.
    let (id, taken_state) = (request.id.clone(), state.to_owned());
    if !in_write!(&host.store, tx => take_identity_round(&tx, &id, &taken_state).await)? {
        return refused(410, OVER);
    }
    let name = &loaded.provider.name;
    if !flow::answers_for(&host.provider_hosts, &loaded.provider, fields.get("iss")) {
        tracing::warn!(provider = %name, issuer = ?fields.get("iss"), "an answer is of another provider than the one asked");
        return refused(400, &format!("That answer is not from {name}, which this sign-in was sent to."));
    }
    if let Some(error) = fields.get("error") {
        tracing::warn!(provider = %name, error, "a provider did not sign a person in");
        return refused(401, &format!("{name} did not sign you in ({error})."));
    }
    let (Some(code), Some(nonce), Some(verifier)) =
        (fields.get("code"), request.identity_nonce.as_deref(), request.identity_verifier.as_deref())
    else {
        return refused(400, "The answer carries no code.");
    };
    let redirect = endpoint(host, CALLBACK_PATH);
    let identity = match flow::identify(&context(host), &loaded, code, &redirect, verifier, nonce).await {
        Ok(identity) => identity,
        Err(Trouble::Unreachable(why)) => {
            tracing::warn!(provider = %name, reason = %why, "a sign-in through a provider could not be completed");
            return Ok(unreachable(host, name));
        }
        Err(Trouble::Refused(why)) => {
            tracing::warn!(provider = %name, reason = %why, "a sign-in through a provider failed");
            return refused(502, &format!("The sign-in through {name} did not complete."));
        }
    };
    // The provider as it is now: it may have been removed or changed while the exchange was asked.
    let provider_id = loaded.provider.id.clone();
    let signed = in_write!(&host.store, tx => {
        match provider_by_id(&tx, &provider_id).await? {
            Some(provider) => federated_account(&tx, &provider, &identity).await.map(Some),
            None => Ok(None),
        }
    })?;
    let Some(account) = signed else { return refused(410, OVER) };
    let Some(account) = account else {
        let seen = identity.email.clone().or_else(|| identity.facts.shown.clone());
        let who = seen.map(|seen| format!(" {seen}")).unwrap_or_default();
        return Ok(refusal_page(host, &request, Some(&loaded.provider), &who));
    };
    complete(host, &request, &account).await
}

/// A device's user code, once its person signed in: the code is checked (failures counted per account), then the
/// device is approved or denied.
async fn device_verification(
    host: &Host,
    id: &str,
    consent: &str,
    user_code: Option<&str>,
    decision: Option<&str>,
) -> Result<Outgoing, Failure> {
    let held = in_read!(&host.store, tx => {
        let Some(request) = request_by_id(&tx, id).await? else { return Ok(None) };
        if request.kind != DEVICE || request.consent_hash.as_deref() != Some(secret_hash(consent).as_str()) {
            return Ok(None);
        }
        let Some(account_id) = &request.account_id else { return Ok(None) };
        account_by_id(&tx, account_id).await
    })?;
    let Some(account) = held else { return Ok(page(410, "Approve a device", &text(OVER))) };
    let now = host.store.now();
    if let Some(until) = account.user_code_wait_until.filter(|until| *until > now) {
        let seconds = (until - now + SECOND - 1) / SECOND;
        let why = format!("Too many codes that are none. Try again in {seconds} seconds.");
        return Ok(device_code_page(host, id, consent, Some(&why)));
    }
    let Some(text_code) = user_code else { return Ok(device_code_page(host, id, consent, None)) };
    let device = match normalized_user_code(text_code) {
        Some(code) => in_read!(&host.store, tx => waiting_device(&tx, &code).await)?,
        None => None,
    };
    let Some(device) = device else {
        let account_id = account.id.clone();
        in_write!(&host.store, tx => {
            let failures = match tx.get("SELECT failed_user_codes FROM accounts WHERE id = ?", values![&account_id]).await? {
                Some(mut row) => row.take::<i64>("failed_user_codes")? + 1,
                None => return Ok(()),
            };
            let sql = "UPDATE accounts SET failed_user_codes = ?, user_code_wait_until = ? WHERE id = ?";
            tx.run(sql, values![failures, wait_after(failures, tx.now), &account_id]).await?;
            Ok(())
        })?;
        return Ok(device_code_page(host, id, consent, Some("That code is not one a device waits with.")));
    };
    let approved = match decision {
        Some("approve") => true,
        Some("deny") => false,
        _ => return Ok(approve_page(host, id, consent, &device.user_code, device.created_at)),
    };
    let (account_id, code, request_id) = (account.id.clone(), device.user_code.clone(), id.to_owned());
    let decided = in_write!(&host.store, tx => {
        let decided = decide_device(&tx, &code, &account_id, approved).await?;
        let reset = "UPDATE accounts SET failed_user_codes = 0, user_code_wait_until = NULL WHERE id = ?";
        tx.run(reset, values![&account_id]).await?;
        end_request(&tx, &request_id).await?;
        Ok(decided)
    })?;
    Ok(match (decided, approved) {
        (false, _) => page(410, "Approve a device", &text("That device stopped waiting.")),
        (true, true) => page(200, "Device approved", &text("Return to your device; it is signed in.")),
        (true, false) => page(200, "Device denied", &text("The device is not signed in.")),
    })
}

fn device_code_page(host: &Host, id: &str, consent: &str, problem: Option<&str>) -> Outgoing {
    let mut body = problem.map(error).unwrap_or_default();
    body.push_str(&form(
        &action(host),
        &[
            Field::Hidden("request", id),
            Field::Hidden("consent", consent),
            Field::Text {
                name: "user_code",
                label: "Code the device shows",
                value: "",
                kind: "text",
                autocomplete: "off",
            },
        ],
        &[("check", "1", "Continue")],
    ));
    page(if problem.is_some() { 400 } else { 200 }, "Approve a device", &body)
}

fn approve_page(host: &Host, id: &str, consent: &str, user_code: &str, asked_at: i64) -> Outgoing {
    let shown = shown_user_code(user_code);
    let mut body = text(&format!(
        "Telo (client {CLIENT_ID}) asked at {} to sign in to {} as you, showing the code {shown}. Approve it only if \
         you started this sign-in yourself.",
        instant(asked_at),
        host.address
    ));
    body.push_str(&form(
        &action(host),
        &[Field::Hidden("request", id), Field::Hidden("consent", consent), Field::Hidden("user_code", &shown)],
        &[("decision", "approve", "Approve"), ("decision", "deny", "Deny")],
    ));
    page(200, "Approve a device", &body)
}
