//! The control plane's encryption key, kept in a Secret of the chart's that Helm never writes a value of: the init
//! container `encryption-key` of every control-plane pod runs it (`telo-agent encryption-key-secret --file <path>
//! --secret <name>`), its account allowed to read and update that one Secret of its own namespace. A Secret whose
//! `key` holds anything is left as it is, for ever, and the file is not even read. Otherwise it is given what the
//! file holds (the key a store in files generated), or, where there is no file, 32 random bytes: the form the control
//! plane reads in `TELO_CONTROL_PLANE_ENCRYPTION_KEY` and its `secrets/encryption-key` alike, unpadded base64url.
//! The write is held to the version read, so of several replicas one wins and the others find its key. What cannot be
//! read or is no key ends it, never a fresh key. No log line or error holds any of it. No Node twin.

use std::path::Path;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::json;
use telorun_deploy_protocol::decode_base64url;

use super::api::{Cluster, Endpoint, Resource};
use crate::bounds::{ENCRYPTION_KEY_BYTES, ENCRYPTION_KEY_FILE_BYTES};
use crate::files::read_bounded;
use crate::random::random_bytes;

/// The Secret's member holding the key.
const KEY: &str = "key";

/// What became of the Secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// It held a key already, which is untouched.
    Held,
    /// It was given the file's.
    Carried,
    /// It was given a new one.
    Made,
}

/// What the file holds, trimmed: one key or several, newest first, by whitespace, as the control plane reads it;
/// `None` where it is not there.
fn held(file: &Path) -> Result<Option<String>, String> {
    let shown = file.display();
    let read = read_bounded(file, ENCRYPTION_KEY_FILE_BYTES).map_err(|error| format!("{shown} cannot be read: {error}"))?;
    let Some(read) = read else { return Ok(None) };
    let is_key = |word: &str| decode_base64url(word).is_some_and(|bytes| bytes.len() == ENCRYPTION_KEY_BYTES);
    let text = String::from_utf8(read).ok().map(|text| text.trim().to_owned());
    let keys = text.filter(|text| !text.is_empty() && text.split_whitespace().all(is_key));
    keys.map(Some).ok_or_else(|| {
        format!("{shown} holds no encryption key, which is 32 bytes of unpadded base64url: put the store's own back from a backup")
    })
}

/// Gives the Secret a key where it holds none.
pub async fn keep_once(cluster: &Cluster, namespace: &str, secret: &str, file: &Path) -> Result<Kept, String> {
    let mut given: Option<(Kept, String)> = None;
    loop {
        let read = cluster.read(&Resource::secrets(), Some(namespace), secret).await;
        let read = read.map_err(|error| format!("the Secret {secret} of {namespace} cannot be read: {}", error.why()))?;
        let mut object = read.ok_or_else(|| format!("the Secret {secret} of {namespace} is not there: the chart makes it"))?;
        if object["data"][KEY].as_str().is_some_and(|key| !key.is_empty()) {
            return Ok(Kept::Held);
        }
        let (kept, key) = match given.take() {
            Some(given) => given,
            None => match held(file)? {
                Some(key) => (Kept::Carried, key),
                None => {
                    let fresh = random_bytes::<ENCRYPTION_KEY_BYTES>().map_err(|refusal| refusal.to_string())?;
                    (Kept::Made, URL_SAFE_NO_PAD.encode(fresh))
                }
            },
        };
        if !object["data"].is_object() {
            object["data"] = json!({});
        }
        object["data"][KEY] = json!(STANDARD.encode(&key));
        match cluster.replace(&Resource::secrets(), Some(namespace), &object).await {
            Ok(_) => return Ok(kept),
            // Somebody wrote it meanwhile, another replica most likely: what it holds now decides.
            Err(error) if error.is_conflict() => given = Some((kept, key)),
            Err(error) => return Err(format!("the Secret {secret} of {namespace} cannot be written: {}", error.why())),
        }
    }
}

/// Gives the Secret of the pod's own namespace a key where it holds none, and says which.
pub async fn keep(file: &Path, secret: &str) -> Result<(), String> {
    crate::log::start();
    let cluster = Cluster::new(Endpoint::in_cluster()?);
    let namespace = Endpoint::own_namespace()?;
    match keep_once(&cluster, &namespace, secret, file).await? {
        Kept::Held => tracing::info!(secret, "the Secret holds the encryption key already"),
        Kept::Carried => tracing::info!(secret, file = %file.display(), "the encryption key was carried from its file into the Secret: back the Secret up"),
        Kept::Made => tracing::info!(secret, "a new encryption key was made in the Secret: back the Secret up"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fake_cluster::FakeCluster;
    use super::*;

    const NAMESPACE: &str = "telo";
    const SECRET: &str = "telo-control-plane-encryption-key";
    const GENERATED: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";
    const ANOTHER: &str = "__________________________________________8";

    /// A cluster whose chart made the Secret, which holds nothing.
    async fn rendered() -> FakeCluster {
        let fake = FakeCluster::start().await;
        fake.put(&Resource::secrets(), Some(NAMESPACE), json!({ "metadata": { "name": SECRET } }));
        fake
    }

    fn key(fake: &FakeCluster) -> Option<String> {
        let secret = fake.object(&Resource::secrets(), Some(NAMESPACE), SECRET)?;
        Some(String::from_utf8(STANDARD.decode(secret["data"][KEY].as_str()?).unwrap()).unwrap())
    }

    #[tokio::test]
    async fn the_file_s_key_is_carried_once_and_never_written_over() {
        let fake = rendered().await;
        let cluster = fake.cluster();
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("encryption-key");
        std::fs::write(&file, format!("{GENERATED}\n")).unwrap();
        assert_eq!(keep_once(&cluster, NAMESPACE, SECRET, &file).await, Ok(Kept::Carried));
        assert_eq!(key(&fake).as_deref(), Some(GENERATED));
        fake.clear_writes();
        // Whatever the file is later: another key, no key, or gone.
        for text in ["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "no key"] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(keep_once(&cluster, NAMESPACE, SECRET, &file).await, Ok(Kept::Held));
        }
        std::fs::remove_file(&file).unwrap();
        assert_eq!(keep_once(&cluster, NAMESPACE, SECRET, &file).await, Ok(Kept::Held));
        assert_eq!((key(&fake).as_deref(), fake.writes()), (Some(GENERATED), Vec::new()));
        // It reads and updates that one Secret and asks for nothing else, which is what its account may.
        let path = format!("/api/v1/namespaces/{NAMESPACE}/secrets/{SECRET}");
        assert!(fake.requests().iter().all(|request| [format!("GET {path}"), format!("PUT {path}")].contains(request)), "{:?}", fake.requests());
    }

    #[tokio::test]
    async fn without_a_file_it_is_32_random_bytes_of_unpadded_base64url() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("secrets").join("encryption-key");
        let mut made = Vec::new();
        for _ in 0..2 {
            let fake = rendered().await;
            assert_eq!(keep_once(&fake.cluster(), NAMESPACE, SECRET, &file).await, Ok(Kept::Made));
            made.push(key(&fake).unwrap());
        }
        assert!(made.iter().all(|key| decode_base64url(key).is_some_and(|bytes| bytes.len() == 32)));
        assert_ne!(made[0], made[1]);
    }

    #[tokio::test]
    async fn a_missing_secret_and_a_file_that_is_no_key_are_refused_and_no_key_is_made() {
        let directory = tempfile::tempdir().unwrap();
        let bare = FakeCluster::start().await;
        let missing = keep_once(&bare.cluster(), NAMESPACE, SECRET, &directory.path().join("absent")).await.unwrap_err();
        assert!(missing.contains("is not there") && bare.writes().is_empty(), "{missing}");
        let fake = rendered().await;
        let file = directory.path().join("encryption-key");
        let padded = format!("{GENERATED}=");
        for text in ["", "short", &padded, &format!("{GENERATED}\nshort")] {
            std::fs::write(&file, text).unwrap();
            let refused = keep_once(&fake.cluster(), NAMESPACE, SECRET, &file).await.unwrap_err();
            assert!(refused.contains("holds no encryption key") && !refused.contains(GENERATED), "{refused}");
        }
        let unreadable = keep_once(&fake.cluster(), NAMESPACE, SECRET, directory.path()).await.unwrap_err();
        assert!(unreadable.contains("cannot be read"), "{unreadable}");
        assert_eq!((key(&fake), fake.writes()), (None, Vec::new()));
    }

    #[tokio::test]
    async fn a_key_another_replica_wrote_meanwhile_is_the_one_kept() {
        let fake = rendered().await;
        let cluster = fake.cluster();
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("encryption-key");
        let held = fake.hold_reads(SECRET);
        let (kept, ()) = tokio::join!(keep_once(&cluster, NAMESPACE, SECRET, &file), async {
            held.answered().await;
            fake.edit(&Resource::secrets(), Some(NAMESPACE), SECRET, |secret| secret["data"] = json!({ KEY: STANDARD.encode(ANOTHER) }));
            held.release();
        });
        assert_eq!((kept, key(&fake).as_deref()), (Ok(Kept::Held), Some(ANOTHER)));
    }
}
