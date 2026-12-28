//! The need offerings a store was asked to seed, a record per name: what each is made from, what was made for it and
//! whether it is over. No Node twin.

use std::collections::BTreeMap;

use aws_lc_rs::digest::SHA256_OUTPUT_LEN;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use telorun_deploy_protocol::violations;

use crate::error::Failure;
use crate::mirror::registry::{is_registry, is_repository, is_tag};
use crate::random::hex;
use crate::store::records::insert;
use crate::store::Tx;
use crate::record;

record! {
    pub struct SeededOfferingRow of "seeded_offerings" {
        name: String,
        source: String,
        variables_json: String,
        environment_id: Option<String>,
        deployment_id: Option<String>,
        done: bool,
        asked_at: Option<i64>,
        failure_told: bool,
        refusal_told: bool,
        created_at: i64,
    }
}

/// A published provisioner at one version: `oci://<repository>@<version>#sha256-<digest>`, the digest its `telo.yaml`'s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedSource {
    text: String,
    /// `<registry>/<path>`, as an app's source names it.
    pub repository: String,
    pub version: String,
    /// `sha256-<hex>`, as the deploy protocol names a version's integrity.
    pub integrity: String,
}

impl SeedSource {
    pub fn parse(text: &str) -> Option<Self> {
        let (named, digest) = text.strip_prefix("oci://")?.split_once("#sha256-")?;
        let (repository, version) = named.split_once('@')?;
        let (registry, path) = repository.split_once('/')?;
        let digest = URL_SAFE_NO_PAD.decode(digest).ok().filter(|digest| digest.len() == SHA256_OUTPUT_LEN)?;
        (is_registry(registry) && is_repository(path) && is_tag(version)).then(|| Self {
            text: text.to_owned(),
            repository: repository.to_owned(),
            version: version.to_owned(),
            integrity: format!("sha256-{}", hex(&digest)),
        })
    }

    pub fn registry_and_path(&self) -> (&str, &str) {
        self.repository.split_once('/').unwrap_or_default()
    }
}

/// An offering to seed: its name and what it is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedOffering {
    pub name: String,
    pub source: SeedSource,
}

impl SeedOffering {
    /// One `<name>=<source>`.
    pub fn parse(pair: &str) -> Option<Self> {
        let (name, source) = pair.split_once('=')?;
        violations("NeedOfferingName", &name.into()).is_some_and(|found| found.is_empty()).then_some(())?;
        Some(Self { name: name.to_owned(), source: SeedSource::parse(source)? })
    }
}

/// Asks the store to seed the offering `name`, its environment given `variables`. A name is seeded once per store: one
/// it has a record of is left as it was first asked for, but for the source of one nothing was made for yet, which is
/// corrected and asked again.
pub async fn record_seed(
    tx: &Tx<'_>,
    name: &str,
    source: &SeedSource,
    variables: &BTreeMap<String, String>,
) -> Result<(), Failure> {
    let row = SeededOfferingRow {
        name: name.to_owned(),
        source: source.text.clone(),
        variables_json: serde_json::to_string(variables)?,
        environment_id: None,
        deployment_id: None,
        done: false,
        asked_at: None,
        failure_told: false,
        refusal_told: false,
        created_at: tx.now,
    };
    let corrected = "ON CONFLICT (name) DO UPDATE SET source = excluded.source, asked_at = NULL, refusal_told = 0 \
                     WHERE seeded_offerings.done = 0 AND seeded_offerings.environment_id IS NULL \
                     AND seeded_offerings.source <> excluded.source";
    insert(tx, &row, corrected).await?;
    Ok(())
}
