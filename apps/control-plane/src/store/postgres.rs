//! PostgreSQL, shared by every replica. No Node twin.

use std::collections::BTreeSet;
use std::future::{poll_fn, Future};
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::BytesMut;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::timeout;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::{FromSql, IsNull, ToSql, Type};
use tokio_postgres::config::{Host, SslMode};
use tokio_postgres::{AsyncMessage, Client, Config, Connection, Socket};

use super::postgres_tls::{PostgresTls, TlsStream};
use super::values::{Row, Value};
use super::wake::Wake;
use super::{Mode, StoreError, StoreErrorKind};
use crate::bounds::{
    LISTEN_RETRY, POSTGRES_CONNECT, POSTGRES_CONNECTIONS, POSTGRES_IDLE, POSTGRES_RETRY_FIRST, POSTGRES_RETRY_MOST,
    STORE_WAIT, STORE_WAITERS,
};
use crate::error::{ConfigError, StartRefusal};
use crate::outbound::DatabaseTls;
use crate::random::random;

const CHANNEL: &str = "telo_control_plane";

pub struct PostgresOptions {
    pub url: String,
    pub tls: DatabaseTls,
}

pub struct PostgresStore {
    pool: Arc<Pool>,
    wake: Wake,
    listener: Option<AbortHandle>,
    reaper: AbortHandle,
}

struct Pool {
    config: Config,
    tls: DatabaseTls,
    /// One permit for each connection but the one that listens.
    room: Arc<Semaphore>,
    waiters: Arc<Semaphore>,
    idle: Mutex<Vec<(Client, Instant)>>,
}

/// A connection string, with libpq's names of the verified modes: a server's certificate is always
/// verified here. One held to authorities of its own always has one.
fn config(url: &str, tls: &DatabaseTls) -> Result<Config, ConfigError> {
    let mut verified = false;
    let mut parsed = url::Url::parse(url)
        .map_err(|_| ConfigError("TELO_CONTROL_PLANE_DATABASE_URL must be a postgres:// URL".to_owned()))?;
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(name, value)| {
            let strict = name == "sslmode" && matches!(&*value, "verify-ca" | "verify-full");
            verified |= strict;
            (name.into_owned(), if strict { "require".to_owned() } else { value.into_owned() })
        })
        .collect();
    if verified {
        parsed.query_pairs_mut().clear().extend_pairs(pairs);
    }
    let mut config: Config = parsed.as_str().parse().map_err(|error: tokio_postgres::Error| {
        // What does not read is a parameter's name; the error quotes no credential.
        ConfigError(format!("TELO_CONTROL_PLANE_DATABASE_URL does not read: {error}"))
    })?;
    if matches!(tls, DatabaseTls::Own(_)) {
        if config.get_ssl_mode() == SslMode::Disable {
            return Err(ConfigError(
                "TELO_CONTROL_PLANE_DATABASE_URL says sslmode=disable, and TELO_CONTROL_PLANE_DATABASE_CA_FILE names \
                 what the database's certificate is verified by: unset one of them"
                    .to_owned(),
            ));
        }
        config.ssl_mode(SslMode::Require);
    }
    config.application_name("telo-control-plane").connect_timeout(POSTGRES_CONNECT);
    Ok(config)
}

impl PostgresStore {
    pub fn new(options: PostgresOptions) -> Result<Self, ConfigError> {
        let pool = Arc::new(Pool {
            config: config(&options.url, &options.tls)?,
            tls: options.tls,
            room: Arc::new(Semaphore::new(POSTGRES_CONNECTIONS - 1)),
            waiters: Arc::new(Semaphore::new(STORE_WAITERS)),
            idle: Mutex::default(),
        });
        let reaped = Arc::clone(&pool);
        let reaper = tokio::spawn(async move {
            loop {
                tokio::time::sleep(POSTGRES_IDLE / 2).await;
                reaped.idle().retain(|(client, since)| !client.is_closed() && since.elapsed() < POSTGRES_IDLE);
            }
        });
        Ok(Self { pool, wake: Wake::new(), listener: None, reaper: reaper.abort_handle() })
    }

    pub(super) fn wake(&self) -> Wake {
        self.wake.clone()
    }

    /// Waits for a server that does not answer yet, `wait` at most; what waiting does not mend is told at once.
    pub(super) async fn answers_within(&self, wait: Duration) -> Result<(), StartRefusal> {
        let until = Instant::now() + wait;
        let database = self.pool.named();
        for attempt in 0.. {
            let left = until.saturating_duration_since(Instant::now());
            let failed = match self.pool.connected(left.min(POSTGRES_CONNECT)).await {
                Ok(client) => {
                    self.pool.keep(client);
                    if attempt > 0 {
                        tracing::info!(database, "PostgreSQL answers");
                    }
                    break;
                }
                Err(failed) => failed,
            };
            if !failed.may_pass(&self.pool.config).await {
                return Err(failed.into_store_error().into());
            }
            let error = failed.into_store_error().message;
            let pause = pause(attempt);
            if Instant::now() + pause >= until {
                return Err(StartRefusal::other(format!(
                    "PostgreSQL at {database} did not answer within {} seconds: {error}",
                    wait.as_secs()
                )));
            }
            tracing::warn!(database, error, "waiting for PostgreSQL to answer");
            tokio::time::sleep(pause).await;
        }
        Ok(())
    }

    /// Hears the hints of every replica, over a connection of its own that is made again when it is lost.
    pub fn listen(&mut self) {
        let (pool, wake) = (Arc::clone(&self.pool), self.wake.clone());
        let task = tokio::spawn(async move {
            loop {
                let error = pool.hear(&wake).await;
                tracing::warn!(error = %error, "the connection that hears other replicas was lost");
                tokio::time::sleep(LISTEN_RETRY).await;
            }
        });
        self.listener = Some(task.abort_handle());
    }

    pub(super) async fn begin(&self, mode: Mode) -> Result<(PostgresTx, i64), StoreError> {
        let busy = || StoreError::new(StoreErrorKind::Busy, "too many transactions wait for the store");
        let waiting = Arc::clone(&self.pool.waiters).try_acquire_owned().map_err(|_| busy())?;
        let turn = match timeout(STORE_WAIT, Arc::clone(&self.pool.room).acquire_owned()).await {
            Ok(Ok(permit)) => permit,
            _ => return Err(busy()),
        };
        drop(waiting);
        let begin = match mode {
            Mode::Read => "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
            Mode::Write => "BEGIN ISOLATION LEVEL SERIALIZABLE",
        };
        let client = loop {
            let Some(kept) = self.pool.kept() else {
                let fresh = self.pool.connected(POSTGRES_CONNECT).await.map_err(Unconnected::into_store_error)?;
                fresh.batch_execute(begin).await.map_err(|error| store_error(&error))?;
                break fresh;
            };
            // One kept idle may have been closed meanwhile.
            if kept.batch_execute(begin).await.is_ok() {
                break kept;
            }
        };
        let tx = PostgresTx { client: Some(client), pool: Arc::clone(&self.pool), _turn: turn };
        let mut rows = tx
            .query("SELECT CAST(floor(extract(epoch FROM clock_timestamp()) * 1000) AS bigint) AS now", Vec::new())
            .await?;
        let now = rows.pop().and_then(|mut row| row.take("now").ok());
        let now = now.ok_or_else(|| StoreError::new(StoreErrorKind::Other, "the database told no time"))?;
        Ok((tx, now))
    }

    pub(super) async fn close(self) {
        if let Some(listener) = &self.listener {
            listener.abort();
        }
        self.reaper.abort();
        self.pool.idle().clear();
    }
}

impl Pool {
    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<(Client, Instant)>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kept(&self) -> Option<Client> {
        let mut idle = self.idle();
        while let Some((client, _)) = idle.pop() {
            if !client.is_closed() {
                return Some(client);
            }
        }
        None
    }

    fn keep(&self, client: Client) {
        self.idle().push((client, Instant::now()));
    }

    /// The servers of the connection string, with no credential.
    fn named(&self) -> String {
        let (hosts, ports) = (self.config.get_hosts(), self.config.get_ports());
        let port = |at: usize| ports.get(at).or(ports.first()).copied().unwrap_or(5432);
        let named = hosts.iter().enumerate().map(|(at, host)| match host {
            Host::Tcp(name) => format!("{name}:{}", port(at)),
            #[cfg(unix)]
            Host::Unix(directory) => directory.display().to_string(),
        });
        named.collect::<Vec<_>>().join(",")
    }

    /// The one way a connection is made.
    async fn connect(
        &self,
        within: Duration,
    ) -> Result<(Client, Connection<Socket, TlsStream<Socket>>), Unconnected> {
        let tls = PostgresTls(self.tls.for_connection().map_err(Unconnected::Authorities)?);
        match timeout(within, self.config.connect(tls)).await {
            Ok(connected) => connected.map_err(Unconnected::Failed),
            Err(_) => Err(Unconnected::TookTooLong),
        }
    }

    async fn connected(&self, within: Duration) -> Result<Client, Unconnected> {
        let (client, connection) = self.connect(within).await?;
        // It ends with its client; how is told to whoever asks over it.
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                tracing::warn!(error = %error, "a connection to the database failed");
            }
        });
        Ok(client)
    }

    async fn hear(&self, wake: &Wake) -> StoreError {
        let (client, mut connection) = match self.connect(POSTGRES_CONNECT).await {
            Ok(connected) => connected,
            Err(failed) => return failed.into_store_error(),
        };
        let listen = format!("LISTEN {CHANNEL}");
        let mut listening = std::pin::pin!(client.batch_execute(&listen));
        let mut listened = false;
        loop {
            let message = poll_fn(|cx| {
                if !listened {
                    if let std::task::Poll::Ready(answered) = listening.as_mut().poll(cx) {
                        listened = true;
                        if let Err(error) = answered {
                            return std::task::Poll::Ready(Err(store_error(&error)));
                        }
                        // What was written before is not told again.
                        wake.emit_all();
                    }
                }
                connection.poll_message(cx).map(|message| match message {
                    Some(Ok(message)) => Ok(message),
                    Some(Err(error)) => Err(store_error(&error)),
                    None => Err(StoreError::new(StoreErrorKind::Unavailable, "the connection ended")),
                })
            })
            .await;
            match message {
                Ok(AsyncMessage::Notification(notification)) => wake.emit(notification.payload()),
                Ok(_) => {}
                Err(error) => return error,
            }
        }
    }
}

/// Why there is no connection.
enum Unconnected {
    /// The file of the database's own authorities does not read.
    Authorities(ConfigError),
    TookTooLong,
    Failed(tokio_postgres::Error),
}

impl Unconnected {
    fn into_store_error(self) -> StoreError {
        match self {
            Self::Authorities(ConfigError(why)) => StoreError::new(StoreErrorKind::Unavailable, why),
            Self::TookTooLong => {
                StoreError::new(StoreErrorKind::Unavailable, "connecting to the database took too long")
            }
            Self::Failed(error) => store_error(&error),
        }
    }

    /// Whether waiting may mend it: nothing answers at the address, its name does not resolve, or the server says
    /// it is starting. What was answered otherwise, a certificate included, stays as it is.
    async fn may_pass(&self, config: &Config) -> bool {
        let error = match self {
            Self::Authorities(_) => return false,
            Self::TookTooLong => return true,
            Self::Failed(error) => error,
        };
        if let Some(refused) = error.as_db_error() {
            return refused.code() == &SqlState::CANNOT_CONNECT_NOW;
        }
        let Some(source) = std::error::Error::source(error).and_then(|source| source.downcast_ref::<io::Error>()) else {
            return error.is_closed();
        };
        match source.kind() {
            io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::TimedOut
            | io::ErrorKind::UnexpectedEof => true,
            // The Unix socket of a server not started yet.
            io::ErrorKind::NotFound => true,
            // A certificate that is not trusted, and a name that is none.
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied => false,
            // A failed resolution has no kind of its own.
            _ => is_unresolved(config).await,
        }
    }
}

/// Whether a server's name does not resolve now.
async fn is_unresolved(config: &Config) -> bool {
    for host in config.get_hosts() {
        if let Host::Tcp(name) = host {
            if tokio::net::lookup_host((name.as_str(), 0)).await.is_err() {
                return true;
            }
        }
    }
    false
}

/// The pause after a try: doubled each time up to the longest, and somewhere in its upper half, so replicas
/// started together do not ask together.
fn pause(attempt: u32) -> Duration {
    let most = POSTGRES_RETRY_FIRST.saturating_mul(1 << attempt.min(16)).min(POSTGRES_RETRY_MOST);
    let half = most / 2;
    let part = random::<4>().map_or(0, u32::from_be_bytes);
    half + half.mul_f64(f64::from(part) / f64::from(u32::MAX))
}

pub(super) struct PostgresTx {
    /// Gone once the transaction ended, which gives its connection back.
    client: Option<Client>,
    pool: Arc<Pool>,
    _turn: OwnedSemaphorePermit,
}

/// `?` as PostgreSQL numbers it. No statement holds one in a literal.
fn numbered(sql: &str) -> String {
    let mut text = String::with_capacity(sql.len() + 16);
    let mut at = 0;
    for letter in sql.chars() {
        if letter == '?' {
            at += 1;
            text.push('$');
            text.push_str(&at.to_string());
        } else {
            text.push(letter);
        }
    }
    text
}

impl PostgresTx {
    fn client(&self) -> Result<&Client, StoreError> {
        self.client.as_ref().ok_or_else(|| StoreError::new(StoreErrorKind::Other, "the transaction is over"))
    }

    async fn batch(&self, sql: &str) -> Result<(), StoreError> {
        self.client()?.batch_execute(sql).await.map_err(|error| store_error(&error))
    }

    pub(super) async fn query(&self, sql: &str, values: Vec<Value>) -> Result<Vec<Row>, StoreError> {
        let parameters: Vec<(&(dyn ToSql + Sync), Type)> =
            values.iter().map(|value| (value as &(dyn ToSql + Sync), value.sql_type())).collect();
        let rows =
            self.client()?.query_typed(&numbered(sql), &parameters).await.map_err(|error| store_error(&error))?;
        let Some(first) = rows.first() else { return Ok(Vec::new()) };
        let columns: Arc<[String]> = first.columns().iter().map(|column| column.name().to_owned()).collect();
        rows.iter()
            .map(|row| {
                let values = (0..columns.len()).map(|at| row.try_get::<_, Value>(at)).collect::<Result<_, _>>();
                let values = values.map_err(|error| store_error(&error))?;
                Ok(Row { columns: Arc::clone(&columns), values })
            })
            .collect()
    }

    pub(super) async fn run(&self, sql: &str, values: Vec<Value>) -> Result<u64, StoreError> {
        let parameters: Vec<(&(dyn ToSql + Sync), Type)> =
            values.iter().map(|value| (value as &(dyn ToSql + Sync), value.sql_type())).collect();
        let client = self.client()?;
        client.execute_typed(&numbered(sql), &parameters).await.map_err(|error| store_error(&error))
    }

    pub(super) async fn commit(mut self, topics: &BTreeSet<String>) -> Result<(), StoreError> {
        let hinted = async {
            for topic in topics {
                self.query("SELECT pg_notify(?, ?)", vec![CHANNEL.into(), topic.as_str().into()]).await?;
            }
            self.batch("COMMIT").await
        }
        .await;
        match hinted {
            Ok(()) => {
                self.give_back();
                Ok(())
            }
            Err(error) => {
                self.rollback().await;
                Err(error)
            }
        }
    }

    pub(super) async fn rollback(mut self) {
        if self.batch("ROLLBACK").await.is_ok() {
            self.give_back();
        }
        // Otherwise the connection's state is unknown, and it is closed with the transaction.
    }

    fn give_back(&mut self) {
        if let Some(client) = self.client.take().filter(|client| !client.is_closed()) {
            self.pool.keep(client);
        }
    }
}

fn store_error(error: &tokio_postgres::Error) -> StoreError {
    let Some(refused) = error.as_db_error() else {
        // The connection's own failure: nothing was said of the statement.
        let reads = error.is_closed() || std::error::Error::source(error).is_some();
        let kind = if reads { StoreErrorKind::Unavailable } else { StoreErrorKind::Other };
        return StoreError::new(kind, described(error));
    };
    let code = refused.code();
    let kind = match code {
        // A uniqueness, or a table, a concurrent writer took first: the next run sees what it wrote.
        &SqlState::T_R_SERIALIZATION_FAILURE
        | &SqlState::T_R_DEADLOCK_DETECTED
        | &SqlState::UNIQUE_VIOLATION
        | &SqlState::DUPLICATE_TABLE => StoreErrorKind::Conflict,
        &SqlState::DISK_FULL => StoreErrorKind::Full,
        code if ["08", "53", "57P"].iter().any(|class| code.code().starts_with(class)) => StoreErrorKind::Unavailable,
        _ => StoreErrorKind::Other,
    };
    // Its detail may quote a row, and is left out.
    StoreError::new(kind, format!("{} ({})", refused.message(), code.code()))
}

fn described(error: &tokio_postgres::Error) -> String {
    match std::error::Error::source(error) {
        Some(source) => format!("{error}: {source}"),
        None => error.to_string(),
    }
}

impl Value {
    fn sql_type(&self) -> Type {
        match self {
            // Inferred from where it stands.
            Self::Null => Type::UNKNOWN,
            Self::Integer(_) => Type::INT8,
            Self::Text(_) => Type::TEXT,
            Self::Bytes(_) => Type::BYTEA,
        }
    }
}

type Fault = Box<dyn std::error::Error + Sync + Send>;

impl ToSql for Value {
    fn to_sql(&self, of: &Type, out: &mut BytesMut) -> Result<IsNull, Fault> {
        match self {
            Self::Null => Ok(IsNull::Yes),
            Self::Integer(value) => value.to_sql(of, out),
            Self::Text(value) => value.to_sql(of, out),
            Self::Bytes(value) => value.to_sql(of, out),
        }
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    tokio_postgres::types::to_sql_checked!();
}

impl<'a> FromSql<'a> for Value {
    fn from_sql(of: &Type, raw: &'a [u8]) -> Result<Self, Fault> {
        Ok(match *of {
            Type::INT8 => Self::Integer(i64::from_sql(of, raw)?),
            Type::INT4 => Self::Integer(i32::from_sql(of, raw)?.into()),
            Type::INT2 => Self::Integer(i16::from_sql(of, raw)?.into()),
            Type::BOOL => Self::Integer(bool::from_sql(of, raw)?.into()),
            Type::BYTEA => Self::Bytes(raw.to_vec()),
            // `pg_notify` and its like answer nothing.
            Type::VOID => Self::Null,
            _ => Self::Text(std::str::from_utf8(raw)?.to_owned()),
        })
    }

    fn from_sql_null(_: &Type) -> Result<Self, Fault> {
        Ok(Self::Null)
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Read here since only a connection made with it, on a server of each sort, would tell the mode.
    #[test]
    fn a_database_s_own_authorities_require_tls_and_refuse_turning_it_off() {
        let own = DatabaseTls::Own("/etc/postgres/ca.crt".into());
        for query in ["", "?sslmode=prefer", "?sslmode=require", "?sslmode=verify-ca", "?sslmode=verify-full"] {
            let config = config(&format!("postgres://app@db.example.com/app{query}"), &own).unwrap();
            assert_eq!(config.get_ssl_mode(), SslMode::Require, "{query}");
        }
        let refused = config("postgres://app@db.example.com/app?sslmode=disable", &own).err().unwrap().0;
        assert!(refused.contains("sslmode=disable"), "{refused}");
        assert!(refused.contains("TELO_CONTROL_PLANE_DATABASE_CA_FILE"), "{refused}");
    }

    #[test]
    fn a_pause_doubles_up_to_the_longest_and_is_drawn_from_its_upper_half() {
        for (attempt, most) in [(0, 1000), (1, 2000), (3, 8000), (4, 10_000), (u32::MAX, 10_000)] {
            let pause = pause(attempt).as_millis();
            assert!((most / 2..=most).contains(&pause), "{attempt}: {pause}");
        }
    }
}
