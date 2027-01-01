//! A PostgreSQL behind a private authority, and one that is not there yet.
#![cfg(unix)]

mod support;

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::pki_types::PrivateKeyDer;
use support::{free_port, postgres, started_program, state_dir, Logged, Options, Running, ENCRYPTION_KEY};
use telo_control_plane::error::Failure;
use telo_control_plane::in_write;
use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;

/// An authority of the test's own.
struct Authority {
    certificate: rcgen::CertificateParams,
    key: rcgen::KeyPair,
    pem: String,
}

impl Authority {
    fn named(name: &str) -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut certificate = rcgen::CertificateParams::new(Vec::new()).unwrap();
        certificate.distinguished_name.push(rcgen::DnType::CommonName, name);
        certificate.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let pem = certificate.self_signed(&key).unwrap().pem();
        Self { certificate, key, pem }
    }

    /// What a server named `name` presents.
    fn server(&self, name: &str) -> TlsAcceptor {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let issuer = rcgen::Issuer::from_params(&self.certificate, &self.key);
        let certificate =
            rcgen::CertificateParams::new(vec![name.to_owned()]).unwrap().signed_by(&key, &issuer).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(telo_control_plane::outbound::provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate.der().clone()], PrivateKeyDer::try_from(key.serialize_der()).unwrap())
            .unwrap();
        TlsAcceptor::from(Arc::new(config))
    }
}

/// The address a PostgreSQL is reached at: in front of the real one, speaking TLS as PostgreSQL does where it
/// presents a certificate.
struct Door {
    url: String,
    presented: Arc<Mutex<Option<TlsAcceptor>>>,
    through: Arc<Mutex<JoinSet<()>>>,
    accepting: tokio::task::JoinHandle<()>,
}

impl Door {
    async fn open(database: &str, port: u16, presented: Option<TlsAcceptor>) -> Self {
        let mut url = url::Url::parse(database).unwrap();
        let server = (url.host_str().unwrap().to_owned(), url.port().unwrap_or(5432));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        url.set_host(Some("localhost")).unwrap();
        url.set_port(Some(listener.local_addr().unwrap().port())).unwrap();
        let presented = Arc::new(Mutex::new(presented));
        let through = Arc::new(Mutex::new(JoinSet::new()));
        let (presenting, connections) = (Arc::clone(&presented), Arc::clone(&through));
        let accepting = tokio::spawn(async move {
            loop {
                let (client, _) = listener.accept().await.unwrap();
                let (server, acceptor) = (server.clone(), presenting.lock().unwrap().clone());
                connections.lock().unwrap().spawn(passed(client, server, acceptor));
            }
        });
        Self { url: url.into(), presented, through, accepting }
    }

    /// Presents another certificate from now on, and ends every connection made before.
    async fn renew(&self, acceptor: TlsAcceptor) {
        *self.presented.lock().unwrap() = Some(acceptor);
        let mut before = std::mem::take(&mut *self.through.lock().unwrap());
        before.shutdown().await;
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

async fn passed(mut client: TcpStream, server: (String, u16), acceptor: Option<TlsAcceptor>) {
    let mut server = TcpStream::connect(server).await.unwrap();
    // A side that hangs up is the end of a connection, not a failure of the door.
    let Some(acceptor) = acceptor else {
        let _ = copy_bidirectional(&mut client, &mut server).await;
        return;
    };
    let mut request = [0; 8];
    if client.read_exact(&mut request).await.is_err() || client.write_all(b"S").await.is_err() {
        return;
    }
    if let Ok(mut client) = acceptor.accept(client).await {
        let _ = copy_bidirectional(&mut client, &mut server).await;
    }
}

fn behind(url: &str, authorities: &Path) -> Options {
    let mut options = Options::on(Some(url.to_owned()));
    options.variables.push(("TELO_CONTROL_PLANE_DATABASE_CA_FILE", authorities.display().to_string()));
    options
}

#[tokio::test]
async fn an_authority_replaced_while_it_runs_is_the_one_every_next_connection_is_held_to() {
    let Some(database) = postgres().await else { return };
    let (first, second) = (Authority::named("first"), Authority::named("second"));
    let directory = state_dir();
    let file = directory.path().join("ca.crt");
    std::fs::write(&file, &first.pem).unwrap();
    let door = Door::open(&database, 0, Some(first.server("localhost"))).await;
    let running = Running::start(behind(&door.url, &file)).await.unwrap_or_else(|refusal| panic!("{refusal}"));

    std::fs::write(&file, &second.pem).unwrap();
    door.renew(second.server("localhost")).await;
    // Told over the connection that hears other replicas alone, which was ended too.
    let store = &running.host.store;
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let mut waiter = store.wake().listen();
        let written: Result<(), Failure> = in_write!(store, tx => {
            tx.wake("renewed");
            Ok(())
        });
        let asked = Instant::now();
        waiter.wait("renewed", Duration::from_secs(1)).await;
        if written.is_ok() && asked.elapsed() < Duration::from_secs(1) {
            break;
        }
        assert!(Instant::now() < until, "no hint was heard; the last write: {written:?}");
    }
}

#[tokio::test]
async fn a_database_is_held_to_its_own_authorities_to_its_name_and_to_tls() {
    let Some(database) = postgres().await else { return };
    let (own, another) = (Authority::named("own"), Authority::named("another"));
    let directory = state_dir();
    let (file, others) = (directory.path().join("ca.crt"), directory.path().join("others.crt"));
    std::fs::write(&file, &own.pem).unwrap();
    std::fs::write(&others, &another.pem).unwrap();
    let refused = |options: Options| async {
        Running::start(options).await.err().unwrap_or_else(|| panic!("it was trusted")).message
    };

    // Trusted for every other connection, and not for this one.
    let door = Door::open(&database, 0, Some(another.server("localhost"))).await;
    let mut options = behind(&door.url, &file);
    options.variables.push(("SSL_CERT_FILE", others.display().to_string()));
    let message = refused(options).await;
    assert!(message.contains("UnknownIssuer"), "{message}");

    door.renew(own.server("another.example.com")).await;
    let message = refused(behind(&door.url, &file)).await;
    assert!(message.contains("not valid for name"), "{message}");

    let plain = refused(behind(&database, &file)).await;
    assert!(plain.contains("server does not support TLS"), "{plain}");
}

fn variables(url: &str) -> Vec<(&'static str, String)> {
    vec![
        ("TELO_CONTROL_PLANE_DATABASE_URL", url.to_owned()),
        ("TELO_CONTROL_PLANE_ENCRYPTION_KEY", ENCRYPTION_KEY.to_owned()),
        ("TELO_CONTROL_PLANE_LOCAL_TARGET", "local".to_owned()),
    ]
}

/// A PostgreSQL's address nothing listens at yet, and the port of it.
fn absent(database: &str) -> (String, u16) {
    let (mut url, port) = (url::Url::parse(database).unwrap(), free_port());
    url.set_host(Some("localhost")).unwrap();
    url.set_port(Some(port)).unwrap();
    (url.into(), port)
}

const WAITING: &str = "waiting for PostgreSQL to answer";

#[tokio::test]
async fn serve_and_the_share_relay_wait_for_a_database_that_comes_later() {
    let Some(database) = postgres().await else { return };
    let (url, port) = absent(&database);
    let served = free_port().to_string();
    let mut serve = started_program(&["serve", "--port", &served], variables(&url));
    let waiting = serve.until(WAITING).await;
    assert_eq!(waiting["database"], format!("localhost:{port}"));
    let _door = Door::open(&database, port, None).await;
    serve.until("serving").await;

    let (url, port) = absent(&database);
    let mut relay = started_program(&["relay", "--port", "0"], variables(&url));
    relay.until(WAITING).await;
    let _door = Door::open(&database, port, None).await;
    relay.until("relaying").await;
}

#[tokio::test]
async fn a_stop_ends_the_wait_for_a_database() {
    for command in [&["serve", "--port", "0"][..], &["relay", "--port", "0"]] {
        let (url, _) = absent("postgres://postgres@localhost/postgres");
        let mut program: Logged = started_program(command, variables(&url));
        program.until(WAITING).await;
        let (ended, errors) = program.stop();
        assert!(ended.success(), "{command:?}: {ended} {errors}");
    }
}

#[tokio::test]
async fn a_database_the_server_does_not_have_is_not_waited_for() {
    let Some(database) = postgres().await else { return };
    let mut url = url::Url::parse(&database).unwrap();
    url.set_path("absent");
    let program = started_program(&["serve", "--port", "0"], variables(url.as_str()));
    let (ended, errors) = program.ended();
    assert!(!ended.success());
    assert_eq!(errors.trim(), "the store failed: database \"absent\" does not exist (3D000)");
}
