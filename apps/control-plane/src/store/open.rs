//! Opening the one store a control plane works on. No Node twin.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::migrations::{migrate, schema_version, SCHEMA_VERSION};
use super::move_store::{installation_of, live, move_store, Moved};
use super::{private_directory, StateLock};
use super::{Clock, PostgresOptions, PostgresStore, SqliteStore, Store};
use crate::backups::{back_up, record_backup};
use crate::blobs::Blobs;
use crate::bounds::POSTGRES_WAIT;
use crate::error::StartRefusal;
use crate::outbound::DatabaseTls;
use crate::sealing::encryption_keys::EncryptionKeys;

pub struct StoreSettings {
    pub state_dir: PathBuf,
    pub database_url: Option<String>,
    /// Where the store is put before its schema changes.
    pub backups: Arc<Blobs>,
    pub tls: DatabaseTls,
    pub clock: Option<Clock>,
}

pub struct OpenedStore {
    pub store: Store,
    lock: Option<StateLock>,
}

impl OpenedStore {
    /// The store, and what keeps its state directory this process's.
    pub fn into_parts(self) -> (Store, Option<StateLock>) {
        (self.store, self.lock)
    }
}

pub fn sqlite_file(state_dir: &Path) -> PathBuf {
    state_dir.join("db").join("control-plane.sqlite")
}

/// Opens it at this build's schema, or refuses to. A SQLite store of this machine is moved into an empty
/// PostgreSQL that is named, when `keys` open it. One that does not answer yet is waited for.
pub async fn open_store(settings: &StoreSettings, keys: Option<&EncryptionKeys>) -> Result<OpenedStore, StartRefusal> {
    let file = sqlite_file(&settings.state_dir);
    let Some(url) = &settings.database_url else {
        let lock = StateLock::acquire(&settings.state_dir)?;
        let store = Store::sqlite(SqliteStore::open(&file)?, settings.clock.clone());
        live(installation_of(&store).await?.as_ref(), &settings.state_dir)?;
        migrated(&store, settings).await?;
        return Ok(OpenedStore { store, lock: Some(lock) });
    };
    let store = answering_postgres(settings, url, true).await?;
    if file.exists() {
        let lock = StateLock::acquire(&settings.state_dir)?;
        let sqlite = Store::sqlite(SqliteStore::open(&file)?, settings.clock.clone());
        let moved = move_store(&sqlite, &store, &settings.state_dir, keys).await;
        sqlite.close().await;
        drop(lock);
        if moved? == Moved::Now {
            tracing::info!("the SQLite store was moved to PostgreSQL");
        }
    }
    migrated(&store, settings).await?;
    Ok(OpenedStore { store, lock: None })
}

/// Brings a store to this build's schema, backed up first where that changes it.
async fn migrated(store: &Store, settings: &StoreSettings) -> Result<(), StartRefusal> {
    match schema_version(store).await? {
        Some(version) if version < SCHEMA_VERSION => {
            let backup = back_up(store, &settings.backups, &settings.state_dir, "schema").await?;
            migrate(store).await?;
            record_backup(store, &backup).await?;
        }
        _ => migrate(store).await?,
    }
    Ok(())
}

/// The store of a control plane that is running, for a command on its machine: beside the process that
/// holds the lock, and only at the schema both know.
pub async fn open_running_store(settings: &StoreSettings) -> Result<Store, StartRefusal> {
    let file = sqlite_file(&settings.state_dir);
    let store = match &settings.database_url {
        Some(url) => postgres(settings, url)?,
        None if file.exists() => {
            let store = Store::sqlite(SqliteStore::open(&file)?, settings.clock.clone());
            live(installation_of(&store).await?.as_ref(), &settings.state_dir)?;
            store
        }
        None => {
            let directory = settings.state_dir.display();
            return Err(StartRefusal::other(format!(
                "{directory} holds no control plane's store; start the control plane once"
            )));
        }
    };
    let found = schema_version(&store).await?;
    if found != Some(SCHEMA_VERSION) {
        let found = found.map_or_else(|| "none".to_owned(), |version| version.to_string());
        return Err(StartRefusal::other(format!(
            "the store is of schema {found} and this build's is {SCHEMA_VERSION}; run the command in the control \
             plane that is running"
        )));
    }
    Ok(store)
}

/// The store for another role of the program beside `serve` (the share relay), which never migrates: while the
/// store is missing or behind this build's schema it waits, up to `wait`, for `serve` to bring it there, looking
/// again every `look`; a newer schema, or the wait run out, refuses naming both. A PostgreSQL that does not answer
/// yet is waited for first, and `wait` counts from its first answer.
pub async fn open_store_at_schema(
    settings: &StoreSettings,
    wait: std::time::Duration,
    look: std::time::Duration,
) -> Result<Store, StartRefusal> {
    let mut until = None;
    loop {
        let file = sqlite_file(&settings.state_dir);
        let store = match &settings.database_url {
            Some(url) => Some(answering_postgres(settings, url, false).await?),
            None if file.exists() => {
                let store = Store::sqlite(SqliteStore::open(&file)?, settings.clock.clone());
                live(installation_of(&store).await?.as_ref(), &settings.state_dir)?;
                Some(store)
            }
            None => None,
        };
        let until = *until.get_or_insert_with(|| tokio::time::Instant::now() + wait);
        let found = match &store {
            Some(store) => schema_version(store).await?,
            None => None,
        };
        let shown = found.map_or_else(|| "none".to_owned(), |version| version.to_string());
        match (store, found) {
            (Some(store), Some(version)) if version == SCHEMA_VERSION => return Ok(store),
            (Some(store), Some(version)) if version > SCHEMA_VERSION => {
                store.close().await;
                return Err(StartRefusal::other(format!(
                    "the store is of schema {version}, newer than this build's {SCHEMA_VERSION}: run the release that \
                     serves it"
                )));
            }
            (store, _) => {
                if let Some(store) = store {
                    store.close().await;
                }
                if tokio::time::Instant::now() + look > until {
                    return Err(StartRefusal::other(format!(
                        "the store is of schema {shown} and this build's is {SCHEMA_VERSION}; `serve` of this release \
                         did not bring it there within {} seconds",
                        wait.as_secs()
                    )));
                }
                tracing::info!(schema = shown, expected = SCHEMA_VERSION, "waiting for `serve` to bring the store to this build's schema");
                tokio::time::sleep(look).await;
            }
        }
    }
}

/// A PostgreSQL, asked nothing yet.
pub fn postgres(settings: &StoreSettings, url: &str) -> Result<Store, StartRefusal> {
    Ok(Store::postgres(unasked(settings, url)?, settings.clock.clone()))
}

/// A PostgreSQL once it answers, and where `listen` says so hearing its other replicas.
async fn answering_postgres(settings: &StoreSettings, url: &str, listen: bool) -> Result<Store, StartRefusal> {
    let mut store = unasked(settings, url)?;
    store.answers_within(POSTGRES_WAIT).await?;
    if listen {
        store.listen();
    }
    Ok(Store::postgres(store, settings.clock.clone()))
}

fn unasked(settings: &StoreSettings, url: &str) -> Result<PostgresStore, StartRefusal> {
    private_directory(&settings.state_dir)
        .map_err(|error| StartRefusal::other(format!("{} cannot be made: {error}", settings.state_dir.display())))?;
    Ok(PostgresStore::new(PostgresOptions { url: url.to_owned(), tls: settings.tls.clone() })?)
}
