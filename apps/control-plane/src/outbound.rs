//! What the program connects out with: one TLS set-up, and which addresses an issuer may have. No Node
//! twin.

use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustls::crypto::{aws_lc_rs, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore};
use telorun_http_transport::{ClientTls, EgressPolicy, Roots};

use crate::error::{ConfigError, StartRefusal};

pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(aws_lc_rs::default_provider())
}

/// The public authorities, and those of `SSL_CERT_FILE`.
pub fn tls(certificates: Option<&Path>) -> Result<ClientTls, StartRefusal> {
    let failed = |error: telorun_http_transport::TransportError| StartRefusal::other(error.message);
    let roots = Roots::public();
    let roots = match certificates {
        Some(file) => roots.with_file(file).map_err(failed)?,
        None => roots,
    };
    ClientTls::new(provider(), roots).map_err(failed)
}

/// Whom PostgreSQL's certificate is held to.
#[derive(Clone)]
pub enum DatabaseTls {
    /// The public authorities and those of `SSL_CERT_FILE`, where the server speaks TLS.
    Shared(Arc<ClientConfig>),
    /// The authorities of `TELO_CONTROL_PLANE_DATABASE_CA_FILE` and no others, the server always speaking TLS.
    Own(PathBuf),
}

impl DatabaseTls {
    /// What a new connection is made with. A file of its own is read each time: whoever issues the server's
    /// certificate renews it while this program runs.
    pub fn for_connection(&self) -> Result<Arc<ClientConfig>, ConfigError> {
        match self {
            Self::Shared(config) => Ok(Arc::clone(config)),
            Self::Own(file) => {
                let refused = |why: String| {
                    ConfigError(format!("TELO_CONTROL_PLANE_DATABASE_CA_FILE ({}): {why}", file.display()))
                };
                let mut roots = RootCertStore::empty();
                add_authorities(&mut roots, file).map_err(refused)?;
                if roots.is_empty() {
                    return Err(refused("holds no PEM certificate".to_owned()));
                }
                verifying(roots)
            }
        }
    }
}

/// How PostgreSQL's certificate is verified: as every connection's, `certificates` being those of `SSL_CERT_FILE`,
/// or by the database's own authorities alone. A file that does not read is refused here already.
pub fn database_tls(certificates: Option<&Path>, own: Option<&Path>) -> Result<DatabaseTls, StartRefusal> {
    if let Some(file) = own {
        let tls = DatabaseTls::Own(file.to_owned());
        tls.for_connection()?;
        return Ok(tls);
    }
    let mut roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Some(file) = certificates {
        add_authorities(&mut roots, file)
            .map_err(|why| StartRefusal::other(format!("{}: {why}", file.display())))?;
    }
    Ok(DatabaseTls::Shared(verifying(roots)?))
}

fn add_authorities(roots: &mut RootCertStore, file: &Path) -> Result<(), String> {
    let pem = std::fs::read(file).map_err(|error| error.to_string())?;
    for certificate in CertificateDer::pem_slice_iter(&pem) {
        let certificate = certificate.map_err(|error| error.to_string())?;
        roots.add(certificate).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn verifying(roots: RootCertStore) -> Result<Arc<ClientConfig>, ConfigError> {
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|error| ConfigError(format!("the TLS provider is not usable: {error}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// An issuer, or the object store, may be in a private network; it is never this machine, nor what a
/// machine tells itself over a link-local address.
pub fn network_egress() -> EgressPolicy {
    EgressPolicy::admitting(is_network_address)
}

fn is_network_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            !(address.is_unspecified()
                || address.octets()[0] == 0
                || address.is_loopback()
                || address.is_link_local()
                || address.is_broadcast()
                || address.is_multicast())
        }
        IpAddr::V6(address) => {
            if let Some(mapped) = address.to_ipv4_mapped() {
                return is_network_address(mapped.into());
            }
            !(address == Ipv6Addr::UNSPECIFIED
                || address.is_loopback()
                || address.is_multicast()
                || (address.segments()[0] & 0xffc0) == 0xfe80)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_authority_that_does_not_read_is_refused_by_its_variable_s_name() {
        let empty = tempfile::NamedTempFile::new().unwrap();
        for file in [Path::new("/nonexistent/ca.crt"), empty.path()] {
            let refusal = database_tls(None, Some(file)).err().unwrap();
            let named = format!("TELO_CONTROL_PLANE_DATABASE_CA_FILE ({}): ", file.display());
            assert!(refusal.message.starts_with(&named), "{refusal}");
        }
    }

    #[test]
    fn an_issuer_is_never_this_machine_nor_link_local() {
        for address in ["1.1.1.1", "10.1.2.3", "192.168.1.1", "2606:4700::1111", "fd00::1"] {
            assert!(is_network_address(address.parse().unwrap()), "{address}");
        }
        for address in [
            "0.0.0.0",
            "127.0.0.1",
            "169.254.169.254",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "::ffff:169.254.169.254",
        ] {
            assert!(!is_network_address(address.parse().unwrap()), "{address}");
        }
    }
}
