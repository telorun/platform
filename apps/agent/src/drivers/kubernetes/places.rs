//! **Where an app's objects are and what they are called.** An app is in its stage's namespace, beside the stage's
//! other apps, or in a namespace of its own: which was decided once, before anything of it was made, and is read off
//! its record for its life (`stage_namespaces.rs`). In its stage's namespace everything of it carries its label, in
//! its name and on its pods, and is selected by it; in a namespace of its own nothing does, as nothing did before
//! stages had namespaces: a workload's selector cannot be changed, and another pod label would restart it. No Node
//! twin.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::objects::{scope_of_label, sha256_hex, APP, WORKLOAD, WORKLOAD_LABEL};
use super::settings::Settings;
use super::{APP_LABEL, INSTALL_LABEL, MACHINE_LABEL};

/// The two slugs in a stage's namespace's name, together, and what each keeps of it beside a long other.
const SLUGS: usize = 28;
const STAGE_LEAST: usize = 12;
const PROJECT_LEAST: usize = SLUGS - STAGE_LEAST;
const CHARACTERS: usize = 6;
/// The longest value of a label.
const LABEL_VALUE: usize = 63;

/// Where an app is, as its record says it in the member `label`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Place {
    /// In `<prefix>-app-<label>`, by its label alone, as every release reads and wrote it.
    Own(String),
    /// A form no release from before stages had namespaces reads, so that such an agent ends at its start naming the
    /// record: taking the app for one in a namespace of its own, it would start it a second time, empty.
    Stage(InStage),
}

/// An app in its stage's namespace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InStage {
    /// The app's label.
    pub app: String,
    pub namespace: String,
    pub stage_id: String,
}

impl InStage {
    /// What the namespace's own objects are pruned by, apart from every app's.
    pub fn scope(&self) -> String {
        format!("stage-{}", &sha256_hex(self.stage_id.as_bytes())[..16])
    }
}

impl Place {
    pub fn label(&self) -> &str {
        match self {
            Self::Own(label) => label,
            Self::Stage(stage) => &stage.app,
        }
    }

    pub fn in_stage(&self) -> Option<&InStage> {
        match self {
            Self::Own(_) => None,
            Self::Stage(stage) => Some(stage),
        }
    }

    pub fn namespace(&self, settings: &Settings) -> String {
        match self {
            Self::Own(label) => settings.app_namespace(label),
            Self::Stage(stage) => stage.namespace.clone(),
        }
    }

    /// What its objects are pruned by.
    pub fn scope(&self) -> String {
        scope_of_label(self.label())
    }

    /// The name of its workload and its Service.
    pub fn app(&self) -> String {
        match self {
            Self::Own(_) => APP.to_owned(),
            Self::Stage(stage) => format!("{APP}-{}", stage.app),
        }
    }

    /// What the name of every other object of its begins with.
    pub fn prefix(&self) -> String {
        match self {
            Self::Own(_) => String::new(),
            Self::Stage(_) => format!("{}-", self.app()),
        }
    }

    /// The name of another object of its.
    pub fn named(&self, name: &str) -> String {
        format!("{}{name}", self.prefix())
    }

    /// The slice beside its Service that leads its connections to the agent.
    pub fn activator_slice(&self) -> String {
        format!("{}-activator", self.app())
    }

    /// What its pod `name` is called as an instance: as in a namespace of its own, without the app's label, since the
    /// protocol's label of an instance holds 32 characters.
    pub fn instance(&self, name: &str) -> String {
        match name.strip_prefix(&self.app()) {
            Some(rest) => format!("{APP}{rest}"),
            None => name.to_owned(),
        }
    }

    /// The labels its pods are selected by.
    pub fn pods(&self) -> Value {
        match self {
            Self::Own(_) => json!({ WORKLOAD_LABEL: WORKLOAD }),
            Self::Stage(stage) => json!({ WORKLOAD_LABEL: WORKLOAD, APP_LABEL: stage.app }),
        }
    }

    /// The same, as a list or a watch of an agent's asks for them.
    pub fn pods_of(&self, machine: &str) -> String {
        let pods = format!("{MACHINE_LABEL}={machine},{WORKLOAD_LABEL}={WORKLOAD}");
        match self {
            Self::Own(_) => pods,
            Self::Stage(stage) => format!("{pods},{APP_LABEL}={}", stage.app),
        }
    }

    /// The app as a network policy's peer: in its stage's namespace its pods alone. `install` holds the namespace to
    /// that install's too.
    pub fn peer(&self, settings: &Settings, install: Option<&str>) -> Value {
        let mut peer = json!({ "namespaceSelector": { "matchLabels": { "kubernetes.io/metadata.name": self.namespace(settings) } } });
        if let Some(install) = install {
            peer["namespaceSelector"]["matchLabels"][INSTALL_LABEL] = json!(install);
        }
        if self.in_stage().is_some() {
            peer["podSelector"] = json!({ "matchLabels": self.pods() });
        }
        peer
    }
}

/// These apps, as the peers of a policy.
pub fn peers(settings: &Settings, places: &[Place]) -> Vec<Value> {
    places.iter().map(|place| place.peer(settings, None)).collect()
}

/// A slug as a label's value and a name hold it, whatever a control plane sent: one of its own is that already.
pub fn slug(text: &str) -> String {
    let kept = |letter: char| if matches!(letter, 'a'..='z' | '0'..='9') { letter } else { '-' };
    let slug: String = text.to_lowercase().chars().map(kept).take(LABEL_VALUE).collect();
    match slug.trim_matches('-') {
        "" => "x".to_owned(),
        slug => slug.to_owned(),
    }
}

/// Whether a stage is found again by its id: an id no label can hold is taken for none.
pub fn is_labelled(stage_id: &str) -> bool {
    let ends = |end: Option<char>| end.is_some_and(|end| end.is_ascii_alphanumeric());
    stage_id.len() <= LABEL_VALUE && ends(stage_id.chars().next()) && ends(stage_id.chars().next_back())
}

/// The name of a stage's namespace where there is none yet: `<prefix>-stage-<project>-<stage>-<6 characters>`, at most
/// 63 with the longest prefix. Each slug takes what the other leaves of their 28.
pub fn stage_namespace(settings: &Settings, project: &str, stage: &str, stage_id: &str) -> String {
    const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let (project, stage) = (slug(project), slug(stage));
    let cut = |slug: &str, length: usize| slug[..length.min(slug.len())].trim_end_matches('-').to_owned();
    let project = cut(&project, PROJECT_LEAST.max(SLUGS.saturating_sub(stage.len())));
    let stage = cut(&stage, SLUGS - project.len());
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, stage_id.as_bytes());
    let characters = digest.as_ref()[..CHARACTERS].iter().map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]));
    settings.stage_namespace(&format!("{project}-{stage}-{}", characters.collect::<String>()))
}

#[cfg(test)]
mod tests {
    use super::super::environments::ClusterRun;
    use super::*;
    use crate::ledger::{read_document, write_document, Kind, MemoryLedger};

    const STAGE: &str = "stg_2WsX6cRf8VbG4nHy1JmK9p";

    /// An app's record as the last release (telo-agent 0.11.0) reads it: what it does not know it passes over.
    #[derive(Debug, Default, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct RunBefore {
        label: Option<String>,
    }

    fn in_stage() -> Place {
        Place::Stage(InStage { app: "todo-production-m4p7r1".into(), namespace: "telo-stage-acme-production-x7k2p9".into(), stage_id: STAGE.into() })
    }

    #[tokio::test]
    async fn an_agent_from_before_reads_where_an_app_of_its_own_namespace_is_and_ends_naming_the_record_of_one_in_a_stage_s() {
        let ledger = MemoryLedger::default();
        for (id, place) in [("env_own", Place::Own("todo-production-m4p7r1".into())), ("env_stage", in_stage())] {
            let run = ClusterRun { place: Some(place), ..ClusterRun::default() };
            write_document(&ledger, Kind::Run, id, &run).await.unwrap();
            assert_eq!(read_document::<ClusterRun>(&ledger, Kind::Run, id).await.unwrap(), Some(run));
        }
        let own: RunBefore = read_document(&ledger, Kind::Run, "env_own").await.unwrap().unwrap();
        assert_eq!(own.label.as_deref(), Some("todo-production-m4p7r1"));
        let refused = read_document::<RunBefore>(&ledger, Kind::Run, "env_stage").await.unwrap_err();
        assert_eq!(refused.to_string(), "the ledger: runs/env_stage does not read");
    }

    #[test]
    fn a_stage_s_namespace_is_at_most_63_characters_and_each_slug_takes_what_the_other_leaves() {
        let prefixed = |prefix: &str| Settings { namespace_prefix: prefix.into(), ..Settings::default() };
        let name = |project: &str, stage: &str| {
            let name = stage_namespace(&prefixed("telo"), project, stage, STAGE);
            let (slugs, characters) = name.strip_prefix("telo-stage-").unwrap().rsplit_once('-').unwrap();
            assert_eq!(characters.len(), 6);
            slugs.to_owned()
        };
        let (project, stage) = ("p".repeat(63), "s".repeat(63));
        assert_eq!(name("acme", "production"), "acme-production");
        assert_eq!(name(&project, &stage), format!("{}-{}", &project[..16], &stage[..12]));
        assert_eq!(name("acme", &stage), format!("acme-{}", &stage[..24]));
        assert_eq!(name(&project, "dev"), format!("{}-dev", &project[..25]));
        // Cut at a hyphen, none is left at the end.
        assert_eq!(name("customer-portal-web", "production-eu"), "customer-portal-production-eu");
        for prefix in ["a", "telo", &"x".repeat(20)] {
            for (project, stage) in (1..=63).flat_map(|project| (1..=63).map(move |stage| (project, stage))) {
                let name = stage_namespace(&prefixed(prefix), &"p".repeat(project), &"s".repeat(stage), STAGE);
                assert!(name.len() <= 63, "{name}");
            }
        }
        let another = stage_namespace(&prefixed("telo"), "acme", "production", "stg_another");
        assert_ne!(another, stage_namespace(&prefixed("telo"), "acme", "production", STAGE));
    }
}
