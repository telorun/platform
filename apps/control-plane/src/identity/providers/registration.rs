//! What registration asks of a person and of an address: whether the facts a provider gave meet a provider's
//! restrictions, and whether its verified address is one the provider may vouch for. No Node twin.

use serde_json::{Map, Value};

use super::flow::{Facts, Identity};
use crate::identity::accounts::normalized_email;
use super::{Entry, Kind, Provider, RestrictionKind, Restrictions, Registration};

/// Gmail's own domain: Google is authoritative for every address there.
const GMAIL: &str = "gmail.com";

fn is_any(entries: &[Entry], matches: impl Fn(&Entry) -> bool) -> bool {
    entries.iter().any(matches)
}

/// Whether `facts` meet every restriction given, any value of one being enough; a fact never asked for is not met.
/// `Err` is the reason, for the log.
pub fn met(restrictions: &Restrictions, facts: &Facts) -> Result<(), String> {
    for kind in [
        RestrictionKind::HostedDomain,
        RestrictionKind::EmailDomain,
        RestrictionKind::Tenant,
        RestrictionKind::Organization,
    ] {
        let entries = restrictions.of(kind);
        if entries.is_empty() {
            continue;
        }
        let same = |left: &str, right: &str| left.eq_ignore_ascii_case(right);
        let held = match kind {
            RestrictionKind::HostedDomain => match &facts.hosted_domain {
                Some(domain) => is_any(entries, |entry| same(&entry.value, domain)),
                None => return Err("the person belongs to no Google Workspace, or it was not asked".to_owned()),
            },
            RestrictionKind::EmailDomain => match &facts.verified_emails {
                Some(emails) => is_any(entries, |entry| {
                    emails.iter().any(|email| email.rsplit_once('@').is_some_and(|(_, domain)| same(domain, &entry.value)))
                }),
                None => return Err("the person's verified addresses were not asked".to_owned()),
            },
            RestrictionKind::Tenant => match &facts.tenant {
                Some(tenant) => is_any(entries, |entry| same(entry.id.as_deref().unwrap_or(&entry.value), tenant)),
                None => return Err("the sign-in names no tenant".to_owned()),
            },
            RestrictionKind::Organization => match &facts.organizations {
                Some(ids) => is_any(entries, |entry| {
                    entry.id.as_deref().is_some_and(|id| ids.iter().any(|held| held == id))
                }),
                None => return Err("the person's organizations were not asked".to_owned()),
            },
        };
        if !held {
            return Err(format!("the person meets no {} given", kind.words()));
        }
    }
    Ok(())
}

/// Whether `provider` is authoritative for a verified `email`, `hosted` where the provider named a Google Workspace.
fn authoritative(provider: &Provider, email: &str, hosted: bool) -> bool {
    match provider.kind {
        Kind::Google => hosted || email.rsplit_once('@').is_some_and(|(_, domain)| domain == GMAIL),
        Kind::Oidc => !(provider.registration == Registration::Open && provider.restrictions.is_empty()),
        Kind::Github | Kind::Microsoft => false,
    }
}

/// The address that may link a sign-in to the account `users add` made for it, and be kept as the account's own:
/// only one the provider is authoritative for. Google's verified address of a Workspace or at gmail.com; an `oidc`
/// provider's unless its registration is open with no restriction; GitHub's and Microsoft's never.
pub fn linkable_email(provider: &Provider, identity: &Identity) -> Option<String> {
    let email = identity.email.as_ref()?;
    authoritative(provider, email, identity.facts.hosted_domain.is_some()).then(|| email.clone())
}

/// The same judged over the claims of an ID token kept from a sign-in, for an account that kept no facts.
pub fn linkable_email_of_claims(provider: &Provider, claims: &Map<String, Value>) -> Option<String> {
    let text = |name: &str| claims.get(name).and_then(Value::as_str).filter(|value| !value.is_empty());
    let verified = claims.get("email_verified").and_then(Value::as_bool) == Some(true);
    let email = text("email").filter(|_| verified).and_then(normalized_email)?;
    let hosted = provider.kind == Kind::Google && text("hd").is_some();
    authoritative(provider, &email, hosted).then_some(email)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(value: &str, id: Option<&str>) -> Entry {
        Entry { value: value.to_owned(), id: id.map(str::to_owned) }
    }

    #[test]
    fn any_value_of_a_restriction_and_every_restriction_given_must_be_met() {
        let mut restrictions = Restrictions::default();
        restrictions.email_domains = vec![entry("acme.com", None), entry("acme.org", None)];
        restrictions.organizations = vec![entry("acme", Some("1234"))];
        let facts = |email: &str, organizations: Option<Vec<String>>| Facts {
            verified_emails: Some(vec![email.to_owned()]),
            organizations,
            ..Facts::default()
        };
        assert!(met(&restrictions, &facts("ana@acme.org", Some(vec!["1234".to_owned()]))).is_ok());
        assert!(met(&restrictions, &facts("ana@mail.acme.com", Some(vec!["1234".to_owned()]))).is_err());
        assert!(met(&restrictions, &facts("ana@acme.com", Some(vec!["99".to_owned()]))).is_err());
        assert!(met(&restrictions, &facts("ana@acme.com", None)).is_err());
    }
}
