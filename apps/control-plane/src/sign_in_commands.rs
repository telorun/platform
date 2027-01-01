//! The commands of the machine for who may sign in: `users` and `origins`. Each is a function
//! over the store a test calls as the command does, and its printing. No Node twin.

use telorun_deploy_protocol::shapes::Role;

use crate::config::Config;
use crate::error::{Failure, StartRefusal};
use crate::host::StudioSettings;
use crate::bounds::MAINTENANCE_BATCH;
use crate::identity::accounts::{
    account_by_email, account_by_id, add_account, address_is_theirs, block_account, display_name, grant_of, invite, list_accounts,
    normalized_email, provider_name_of, remove_account, sign_in_state, unblock_account, AccountRow, Added, FEDERATED, OWNER,
};
use crate::identity::origins::{add_origin, desktop_origin, DESKTOP_ORIGINS, list_origins, normalized_origin, origin_of, remove_origin};
use crate::identity::tokens::{Grant, TokenHost};
use crate::instants::instant;
use crate::model::rows::{ProjectRow, StageRow};
use crate::oauth::SIGN_IN_PAGE_PATH;
use crate::sealing::data_keys::{is_sealed, DataKeys};
use crate::sealing::encryption_keys::{generated_keys, given_keys, EncryptionKeySettings};
use crate::start::{store_settings, token_host};
use crate::store::open::open_running_store;
use crate::store::records::select;
use crate::store::{Store, Tx};
use crate::studio;
use crate::{in_read, in_write, values};

/// An account as `users add` names it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UserArguments {
    pub email: String,
    pub role: Option<String>,
    /// Ids or slugs.
    pub projects: Vec<String>,
    /// Ids, or slugs of a stage of a project named.
    pub stages: Vec<String>,
}

/// An account whose set-password link was made, single use.
pub struct Invited {
    pub email: String,
    /// The link's token.
    pub token: String,
    pub expires_at: i64,
    /// What was said of the account before its link: where `users add` took over one a provider's sign-in made.
    pub said: Option<String>,
}

/// The set-password link of `token`: Studio, which signs its person in, where it is on and the build holds it
/// (`embedded`), else the page itself. In Studio's link the token is in the fragment, which no server is sent.
fn link_of(config: &Config, embedded: bool, token: &str) -> String {
    let studio = StudioSettings { enabled: config.studio_enabled, embedded, url: config.studio_url.clone() };
    match studio.origin(&config.address) {
        Some(origin) => format!("{origin}/#set-password={token}"),
        None => format!("{}{SIGN_IN_PAGE_PATH}?invite={token}", config.address),
    }
}

/// The project ids named, by id or slug; `Err` naming one that is none.
pub(crate) async fn project_ids(tx: &Tx<'_>, named: &[String]) -> Result<Result<Vec<String>, String>, Failure> {
    let mut ids = Vec::new();
    for name in named {
        let found = select::<ProjectRow>(tx, "WHERE id = ? OR slug = ?", values![name, name]).await?;
        match &found[..] {
            [project] => ids.push(project.id.clone()),
            _ => return Ok(Err(format!("there is no project {name}"))),
        }
    }
    Ok(Ok(ids))
}

pub(crate) async fn stage_ids(tx: &Tx<'_>, named: &[String], projects: &[String]) -> Result<Result<Vec<String>, String>, Failure> {
    let mut ids = Vec::new();
    for name in named {
        let found = select::<StageRow>(tx, "WHERE id = ? OR slug = ?", values![name, name]).await?;
        let found: Vec<&StageRow> =
            found.iter().filter(|stage| stage.id == *name || projects.contains(&stage.project_id)).collect();
        match &found[..] {
            [stage] => ids.push(stage.id.clone()),
            [] => {
                return Ok(Err(format!("there is no stage {name}; name it by its id, or by its slug with its project")))
            }
            _ => return Ok(Err(format!("{name} names a stage of several projects; name it by its id"))),
        }
    }
    Ok(Ok(ids))
}

/// `users add`: the account and its first link.
pub async fn add_user(
    store: &Store,
    host: &TokenHost,
    arguments: &UserArguments,
) -> Result<Result<Invited, String>, Failure> {
    let Some(email) = normalized_email(&arguments.email) else {
        return Ok(Err(format!("{} is not an email", arguments.email)));
    };
    let role = match arguments.role.as_deref().map(str::parse::<Role>) {
        Some(Ok(role)) => role,
        _ => return Ok(Err("--role must be viewer, deployer or admin".to_owned())),
    };
    in_write!(store, tx => {
        let projects = match project_ids(&tx, &arguments.projects).await? {
            Ok(ids) => ids,
            Err(why) => return Ok(Err(why)),
        };
        let stages = match stage_ids(&tx, &arguments.stages, &projects).await? {
            Ok(ids) => ids,
            Err(why) => return Ok(Err(why)),
        };
        let some = |ids: Vec<String>| (!ids.is_empty()).then_some(ids);
        let grant = Grant { role, projects: some(projects), stages: some(stages) };
        let (account, said) = match add_account(&tx, &email, &grant).await? {
            Ok(Added::Made(account, None)) => (account, None),
            Ok(Added::Made(account, Some(taken))) => {
                let said = format!(
                    "{email} was shown for {}, whose provider does not vouch for it; it no longer shows it.",
                    taken.id
                );
                (account, Some(said))
            }
            Ok(Added::Converted(account, provider)) => {
                let mut said = format!("{email} signs in through {provider} already; it now has the role {}.", role.as_str());
                if account.blocked_at.is_some() {
                    said.push_str(&format!(" It is blocked: users unblock {email} lets them sign in."));
                }
                (account, Some(said))
            }
            Err(why) => return Ok(Err(why)),
        };
        let (token, expires_at) = invite(&tx, host, &account).await?;
        Ok(Ok(Invited { email: email.clone(), token, expires_at, said }))
    })
}

/// What a command's name is of: an account, one that shows the address but whose provider never vouched for it
/// (named by its id alone), or none. The owner is named by none.
enum Named {
    Account(AccountRow),
    Unvouched(AccountRow),
    Missing,
}

async fn named_account(tx: &Tx<'_>, named: &str) -> Result<Named, Failure> {
    if let Some(account) = account_by_id(tx, named).await? {
        return Ok(if account.kind == OWNER { Named::Missing } else { Named::Account(account) });
    }
    let Some(email) = normalized_email(named) else { return Ok(Named::Missing) };
    Ok(match account_by_email(tx, &email).await? {
        Some(account) if account.kind == OWNER => Named::Missing,
        Some(account) if address_is_theirs(tx, &account).await? => Named::Account(account),
        Some(account) => Named::Unvouched(account),
        None => Named::Missing,
    })
}

/// The account a command names, or what to tell of why there is none.
async fn account_or_why(tx: &Tx<'_>, named: &str) -> Result<Result<AccountRow, String>, Failure> {
    Ok(match named_account(tx, named).await? {
        Named::Account(account) => Ok(account),
        Named::Missing => Err(no_account(named)),
        Named::Unvouched(account) => {
            let by = provider_name_of(tx, &account).await?;
            Err(format!(
                "{named} is shown for {id}, but {by} does not vouch for it: name the account by its id, {id}.",
                id = account.id
            ))
        }
    })
}

fn no_account(named: &str) -> String {
    format!("there is no account {named}")
}

/// `users reset`: another link; those before no longer work. `Err` naming why there is none.
pub async fn reset_user(store: &Store, host: &TokenHost, named: &str) -> Result<Result<Invited, String>, Failure> {
    in_write!(store, tx => {
        let account = match account_or_why(&tx, named).await? {
            Ok(account) => account,
            Err(why) => return Ok(Err(why)),
        };
        if account.kind == FEDERATED {
            let name = display_name(&tx, &account).await?;
            let through = provider_name_of(&tx, &account).await?;
            let why = format!("{name} signs in through {through} and has no password. users add gives an address an account with one.");
            return Ok(Err(why));
        }
        let (token, expires_at) = invite(&tx, host, &account).await?;
        Ok(Ok(Invited { email: account.name(), token, expires_at, said: None }))
    })
}

/// `users remove`: the account, its sign-ins and its sessions; the name it had, or why there is none.
pub async fn remove_user(store: &Store, named: &str) -> Result<Result<String, String>, Failure> {
    in_write!(store, tx => {
        let account = match account_or_why(&tx, named).await? {
            Ok(account) => account,
            Err(why) => return Ok(Err(why)),
        };
        let name = display_name(&tx, &account).await?;
        remove_account(&tx, &account, None).await?;
        Ok(Ok(name))
    })
}

/// `users block`: the account's sign-ins end and its shares are deleted, and it is refused from then on; the sessions
/// tend suspends its sessions that run, since only it has a host to render their items with. Its name, or why not.
pub async fn block_user(store: &Store, named: &str) -> Result<Result<String, String>, Failure> {
    in_write!(store, tx => {
        let account = match account_or_why(&tx, named).await? {
            Ok(account) => account,
            Err(_) if named_owner(&tx, named).await? => return Ok(Err("the owner cannot be blocked".to_owned())),
            Err(why) => return Ok(Err(why)),
        };
        let name = display_name(&tx, &account).await?;
        if account.blocked_at.is_some() {
            return Ok(Err(format!("{name} is blocked already")));
        }
        block_account(&tx, &account).await?;
        Ok(Ok(name))
    })
}

/// `users unblock`: the account may sign in again; its name, or why not.
pub async fn unblock_user(store: &Store, named: &str) -> Result<Result<String, String>, Failure> {
    in_write!(store, tx => {
        let account = match account_or_why(&tx, named).await? {
            Ok(account) => account,
            Err(why) => return Ok(Err(why)),
        };
        let name = display_name(&tx, &account).await?;
        if account.blocked_at.is_none() {
            return Ok(Err(format!("{name} is not blocked")));
        }
        unblock_account(&tx, &account).await?;
        Ok(Ok(name))
    })
}

async fn named_owner(tx: &Tx<'_>, named: &str) -> Result<bool, Failure> {
    Ok(account_by_id(tx, named).await?.is_some_and(|account| account.kind == OWNER))
}

/// `users list`: one line per account, its columns aligned, read in pages.
pub async fn listed_users(store: &Store) -> Result<Vec<String>, Failure> {
    let mut rows: Vec<[String; 5]> = Vec::new();
    let mut after: Option<(i64, String)> = None;
    loop {
        let page: (Vec<[String; 5]>, Option<(i64, String)>, usize) = in_read!(store, tx => {
            let keyed = after.as_ref().map(|(at, id)| (*at, id.as_str()));
            let accounts = list_accounts(&tx, keyed, MAINTENANCE_BATCH).await?;
            let mut rows = Vec::new();
            let mut last = None;
            for account in &accounts {
                let state = sign_in_state(&tx, account).await?;
                let (role, limits) = match grant_of(&tx, account).await? {
                    Some(grant) => (grant.role.as_str().to_owned(), limits_of(&tx, &grant).await?),
                    None => ("-".to_owned(), "nothing".to_owned()),
                };
                rows.push([account.id.clone(), display_name(&tx, account).await?, role, limits, state]);
                if account.kind != OWNER {
                    last = Some((account.created_at, account.id.clone()));
                }
            }
            let others = accounts.iter().filter(|account| account.kind != OWNER).count();
            Ok((rows, last, others))
        })?;
        rows.extend(page.0);
        match page.1 {
            Some(last) if page.2 as i64 == MAINTENANCE_BATCH => after = Some(last),
            _ => break,
        }
    }
    Ok(aligned(&rows))
}

pub(crate) async fn limits_of(tx: &Tx<'_>, grant: &Grant) -> Result<String, Failure> {
    let slugs = |of: &'static str, ids: &[String]| {
        let ids = ids.to_vec();
        async move {
            let mut slugs = Vec::new();
            for id in &ids {
                let row = tx.get(&format!("SELECT slug FROM {of} WHERE id = ?"), values![id]).await?;
                slugs.push(match row {
                    Some(mut row) => row.take::<String>("slug")?,
                    None => id.clone(),
                });
            }
            Ok::<_, Failure>(slugs.join(","))
        }
    };
    let mut limits = match &grant.projects {
        None => "all projects".to_owned(),
        Some(ids) if ids.is_empty() => "no project".to_owned(),
        Some(ids) => format!("projects: {}", slugs("projects", ids).await?),
    };
    if let Some(stages) = &grant.stages {
        limits.push_str(&format!(", stages: {}", slugs("stages", stages).await?));
    }
    Ok(limits)
}

fn aligned(rows: &[[String; 5]]) -> Vec<String> {
    let widths: Vec<usize> =
        (0..4).map(|column| rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0)).collect();
    let line = |row: &[String; 5]| {
        let mut line = String::new();
        for (column, width) in widths.iter().enumerate() {
            line.push_str(&format!("{:<width$}   ", row[column]));
        }
        line.push_str(&row[4]);
        line
    };
    rows.iter().map(line).collect()
}

/// The commands' store, its keys and its tokens' host.
pub(crate) struct Opened {
    pub(crate) store: Store,
    pub(crate) host: TokenHost,
}

pub(crate) async fn opened(config: &Config) -> Result<Opened, StartRefusal> {
    let store = open_running_store(&store_settings(config, None)?).await?;
    Ok(Opened { store, host: token_host(config)? })
}

pub(crate) async fn keys_of(config: &Config, store: &Store) -> Result<DataKeys, StartRefusal> {
    let settings = EncryptionKeySettings {
        state_dir: config.state_dir.clone(),
        key: config.encryption_key.clone(),
        key_file: config.encryption_key_file.clone(),
        postgres: config.database_url.is_some(),
    };
    let encryption = match given_keys(&settings)? {
        Some(keys) => keys,
        None => generated_keys(&config.state_dir, is_sealed(store).await?)?,
    };
    Ok(DataKeys::new(encryption))
}

fn print_invite(config: &Config, invited: &Invited) {
    if let Some(said) = &invited.said {
        println!("{said}");
    }
    println!("Set-password link for {}, single use, valid 15 minutes:", invited.email);
    println!("  {}", link_of(config, studio::embedded(), &invited.token));
    eprintln!("It works until {}.", instant(invited.expires_at));
}

pub async fn users_add(config: &Config, arguments: UserArguments) -> Result<(), StartRefusal> {
    let Opened { store, host } = opened(config).await?;
    let added = add_user(&store, &host, &arguments).await;
    store.close().await;
    print_invite(config, &added?.map_err(StartRefusal::other)?);
    Ok(())
}

pub async fn users_list(config: &Config) -> Result<(), StartRefusal> {
    let Opened { store, .. } = opened(config).await?;
    let lines = listed_users(&store).await;
    store.close().await;
    for line in lines? {
        println!("{line}");
    }
    Ok(())
}

pub async fn users_reset(config: &Config, named: &str) -> Result<(), StartRefusal> {
    let Opened { store, host } = opened(config).await?;
    let reset = reset_user(&store, &host, named).await;
    store.close().await;
    print_invite(config, &reset?.map_err(StartRefusal::other)?);
    Ok(())
}

pub async fn users_remove(config: &Config, named: &str) -> Result<(), StartRefusal> {
    let Opened { store, .. } = opened(config).await?;
    let removed = remove_user(&store, named).await;
    store.close().await;
    let name = removed?.map_err(StartRefusal::other)?;
    println!("Removed {name}; their sessions are deleted and their tokens revoked.");
    Ok(())
}

pub async fn users_block(config: &Config, named: &str) -> Result<(), StartRefusal> {
    let Opened { store, .. } = opened(config).await?;
    let blocked = block_user(&store, named).await;
    store.close().await;
    let name = blocked?.map_err(StartRefusal::other)?;
    println!(
        "Blocked {name}; their sign-ins ended and their shares are deleted. The running control plane suspends their sessions within seconds."
    );
    Ok(())
}

pub async fn users_unblock(config: &Config, named: &str) -> Result<(), StartRefusal> {
    let Opened { store, .. } = opened(config).await?;
    let unblocked = unblock_user(&store, named).await;
    store.close().await;
    let name = unblocked?.map_err(StartRefusal::other)?;
    println!("{name} may sign in again.");
    Ok(())
}

pub async fn origins_add(config: &Config, origin: &str) -> Result<(), StartRefusal> {
    if let Some(desktop) = desktop_origin(origin) {
        return Err(StartRefusal::other(format!("{desktop} is Studio desktop's origin, which always may")));
    }
    let origin = normalized_origin(origin).map_err(StartRefusal::other)?;
    if config.studio_url.as_deref() == Some(origin.as_str()) {
        return Err(StartRefusal::other(format!("{origin} is this control plane's Studio, which always may")));
    }
    let Opened { store, host } = opened(config).await?;
    if origin_of(&host.address).as_deref() == Some(origin.as_str()) {
        store.close().await;
        return Err(StartRefusal::other(format!("{origin} is this control plane's own origin, which always may")));
    }
    let added = in_write!(&store, tx => add_origin(&tx, &origin).await);
    store.close().await;
    added?.map_err(StartRefusal::other)?;
    println!("{origin} may now sign in.");
    Ok(())
}

pub async fn origins_remove(config: &Config, origin: &str) -> Result<(), StartRefusal> {
    if let Some(desktop) = desktop_origin(origin) {
        return Err(StartRefusal::other(format!("{desktop} is Studio desktop's origin, which always may and cannot be removed")));
    }
    let origin = normalized_origin(origin).map_err(StartRefusal::other)?;
    if config.studio_url.as_deref() == Some(origin.as_str()) {
        return Err(StartRefusal::other(format!(
            "{origin} is this control plane's Studio, which always may; unset TELO_CONTROL_PLANE_STUDIO_URL to serve it no more"
        )));
    }
    let Opened { store, .. } = opened(config).await?;
    let removed = in_write!(&store, tx => remove_origin(&tx, &origin).await);
    store.close().await;
    if !removed? {
        return Err(StartRefusal::other(format!("{origin} is not listed")));
    }
    println!("{origin} may no longer sign in; its tokens are revoked.");
    Ok(())
}

pub async fn origins_list(config: &Config) -> Result<(), StartRefusal> {
    let Opened { store, host } = opened(config).await?;
    let listed = in_read!(&store, tx => list_origins(&tx).await);
    store.close().await;
    let own = origin_of(&host.address).unwrap_or_default();
    let listed = listed?;
    let studio = config.studio_url.as_deref().filter(|_| config.studio_enabled);
    for line in origin_lines(&own, studio, &listed) {
        println!("{line}");
    }
    Ok(())
}

/// What `origins list` prints: the control plane's own, its Studio's where that is another, Studio desktop's, then
/// those an operator listed.
fn origin_lines(own: &str, studio: Option<&str>, listed: &[String]) -> Vec<String> {
    let width = listed
        .iter()
        .map(String::len)
        .chain(DESKTOP_ORIGINS.iter().map(|origin| origin.len()))
        .chain([own.len(), studio.map_or(0, str::len)])
        .max()
        .unwrap_or(0);
    let mut lines = vec![format!("{own:<width$}   (this control plane)")];
    lines.extend(studio.map(|studio| format!("{studio:<width$}   (this control plane's Studio)")));
    lines.extend(DESKTOP_ORIGINS.iter().map(|origin| format!("{origin:<width$}   (Studio desktop)")));
    lines.extend(listed.iter().cloned());
    lines
}

#[cfg(test)]
mod origin_tests {
    use super::origin_lines;

    #[test]
    fn the_list_shows_studio_desktops_origins_after_its_own() {
        let lines = origin_lines("https://cp.example.com", None, &["https://a.example.org".to_owned()]);
        assert_eq!(
            lines,
            [
                "https://cp.example.com    (this control plane)",
                "tauri://localhost         (Studio desktop)",
                "http://tauri.localhost    (Studio desktop)",
                "https://tauri.localhost   (Studio desktop)",
                "https://a.example.org",
            ]
        );
    }

    #[test]
    fn the_list_shows_its_own_studio_after_itself() {
        let lines = origin_lines("https://cp.example.com", Some("https://studio.example.org"), &[]);
        assert_eq!(lines[..2], ["https://cp.example.com       (this control plane)", "https://studio.example.org   (this control plane's Studio)"]);
    }
}

#[cfg(test)]
mod link_tests {
    use super::link_of;
    use crate::config::Config;

    #[test]
    fn a_set_password_link_opens_studio_where_it_is_served_and_the_page_elsewhere() {
        let state = std::env::temp_dir().display().to_string();
        let link = |more: &[(&str, &str)], embedded: bool| {
            let config = Config::from_env(|name| match name {
                "TELO_CONTROL_PLANE_STATE_DIR" => Some(state.clone()),
                "TELO_CONTROL_PLANE_PUBLIC_URL" => Some("https://example.com/telo".to_owned()),
                _ => more.iter().find(|(known, _)| *known == name).map(|(_, value)| (*value).to_owned()),
            });
            link_of(&config.map_err(|error| error.0).unwrap(), embedded, "tin_x")
        };
        let own_host = ("TELO_CONTROL_PLANE_STUDIO_URL", "https://studio.example.org");
        let page = "https://example.com/telo/sign-in?invite=tin_x";
        assert_eq!(link(&[], true), "https://example.com/#set-password=tin_x");
        assert_eq!(link(&[own_host], true), "https://studio.example.org/#set-password=tin_x");
        assert_eq!(link(&[("TELO_CONTROL_PLANE_STUDIO_ENABLED", "false")], true), page);
        assert_eq!(link(&[], false), page);
    }
}
