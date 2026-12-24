//! The terms (`TELO_CONTROL_PLANE_TERMS_FILE`): a closed file of a title and a body, accepted by signing in and
//! asked again where a session opens once they change. Their version is a hash of both. No Node twin.

use std::path::Path;

use aws_lc_rs::digest::{digest, SHA256};
use yaml_rust2::{Yaml, YamlLoader};

use crate::bounds::{TERMS_FILE_BYTES, TERMS_VERSION_BYTES};
use crate::error::ConfigError;
use crate::random::hex;

pub const FILE_VARIABLE: &str = "TELO_CONTROL_PLANE_TERMS_FILE";
/// The header that accepts the terms at a session's creation or resumption.
pub const ACCEPTED_HEADER: &str = "x-telo-accepted-terms";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terms {
    pub title: String,
    pub body: String,
    /// A hash of the title and the body: what an account keeps of having accepted them.
    pub version: String,
}

impl Terms {
    pub fn new(title: String, body: String) -> Self {
        // Each part's length first, so no title and body pair hashes as another.
        let mut bytes = Vec::with_capacity(title.len() + body.len() + 16);
        for part in [&title, &body] {
            bytes.extend_from_slice(&(part.len() as u64).to_be_bytes());
            bytes.extend_from_slice(part.as_bytes());
        }
        let version = hex(&digest(&SHA256, &bytes).as_ref()[..TERMS_VERSION_BYTES]);
        Self { title, body, version }
    }
}

/// Reads the file `TELO_CONTROL_PLANE_TERMS_FILE` names.
pub fn read_file(path: &Path) -> Result<Terms, ConfigError> {
    let refused = |why: String| ConfigError(format!("{FILE_VARIABLE} ({}): {why}", path.display()));
    let bytes = std::fs::read(path).map_err(|error| refused(format!("cannot be read: {error}")))?;
    if bytes.len() > TERMS_FILE_BYTES {
        return Err(refused(format!("is larger than {TERMS_FILE_BYTES} bytes")));
    }
    let text = String::from_utf8(bytes).map_err(|_| refused("is not UTF-8".to_owned()))?;
    read(&text).map_err(refused)
}

const KEYS: [&str; 2] = ["title", "body"];

fn read(text: &str) -> Result<Terms, String> {
    let documents = YamlLoader::load_from_str(text).map_err(|error| format!("is not YAML: {error}"))?;
    let [document] = documents.as_slice() else {
        return Err("holds no document, or several".to_owned());
    };
    let Yaml::Hash(members) = document else {
        return Err("is not a mapping".to_owned());
    };
    let mut title = None;
    let mut body = None;
    for (name, value) in members {
        let name = name.as_str().ok_or("has a key that is not a string")?;
        if !KEYS.contains(&name) {
            return Err(format!("has the key `{name}`, which is none of {}", KEYS.join(", ")));
        }
        let Yaml::String(value) = value else {
            return Err(format!("`{name}` must be a non-empty string"));
        };
        if value.trim().is_empty() {
            return Err(format!("`{name}` must be a non-empty string"));
        }
        match name {
            "title" => title = Some(value.clone()),
            _ => body = Some(value.clone()),
        }
    }
    let title = title.ok_or("`title` is required")?;
    let body = body.ok_or("`body` is required")?;
    Ok(Terms::new(title, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_closed_and_its_version_follows_both_parts() {
        let terms = read("title: T\nbody: B\n").unwrap();
        assert_eq!((terms.title.as_str(), terms.body.as_str(), terms.version.len()), ("T", "B", 32));
        assert_ne!(terms.version, read("title: T\nbody: C\n").unwrap().version);
        assert_ne!(Terms::new("ab".into(), "c".into()).version, Terms::new("a".into(), "bc".into()).version);
        for (text, why) in [
            ("title: T\n", "`body` is required"),
            ("body: B\n", "`title` is required"),
            ("title: T\nbody: B\nversion: 1\n", "has the key `version`, which is none of title, body"),
            ("title: T\nbody: ' '\n", "`body` must be a non-empty string"),
            ("- title\n", "is not a mapping"),
        ] {
            assert_eq!(read(text).unwrap_err(), why);
        }
    }
}
