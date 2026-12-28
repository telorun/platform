//! Where a module a needs report names is published. A telo from 0.145.0 on writes a registry module's location as its
//! path in the closure's manifest cache (`telo/kernel/specs/runtime-seam.md` §9), relative to the application's
//! directory, or for a published application to the directory of its own artifact. No Node twin.

use serde_json::Value;

/// Where the cache of a closure keeps the manifests of OCI artifacts, below the closure's root.
const ARTIFACTS: [&str; 3] = ["cache", "manifests", "oci"];

/// A segment of a path, and whether it is the location's, percent-encoded, rather than the entry's; `None` for the
/// directory of a published application's own version, whose name its entry does not give.
type Segment<'a> = Option<(&'a str, bool)>;

/// The registry location, `oci://<host>/<repository>`, of `location` as the report of a closure with `entry` writes
/// it; any other location as it is. The telo version is never consulted.
pub fn module_location(entry: &str, location: &str) -> String {
    registry_location(entry, location).unwrap_or_else(|| location.to_owned())
}

/// `report` with each of its own needs' `type.module` and `declaredBy` read through [`module_location`]; those of the
/// applications it runs stay as they are.
pub fn with_module_locations(entry: &str, mut report: Value) -> Value {
    let needs = report.get_mut("needs").and_then(Value::as_array_mut).into_iter().flatten();
    for need in needs {
        for member in ["/type/module", "/declaredBy"] {
            if let Some(Value::String(location)) = need.pointer_mut(member) {
                *location = module_location(entry, location);
            }
        }
    }
    report
}

fn registry_location(entry: &str, location: &str) -> Option<String> {
    let path = location.strip_prefix("./")?;
    let mut at = base(entry)?;
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            // Above the closure's root there is nothing.
            ".." => drop(at.pop()?),
            _ => at.push(Some((segment, true))),
        }
    }
    let at: Vec<(&str, bool)> = at.into_iter().collect::<Option<_>>()?;
    let [cache, manifests, oci, host, repository @ .., version] = at.as_slice() else { return None };
    if [cache.0, manifests.0, oci.0] != ARTIFACTS || repository.is_empty() || !is_digest_directory(version.0) {
        return None;
    }
    let mut found = format!("oci://{}", plain(*host)?);
    for segment in repository {
        found.push('/');
        found.push_str(&plain(*segment)?);
    }
    Some(found)
}

/// The directory a report's paths are relative to, below the closure's root.
fn base(entry: &str) -> Option<Vec<Segment<'_>>> {
    let of_entry = |segment| Some((segment, false));
    if let Some(reference) = entry.strip_prefix("oci://") {
        let (artifact, _) = reference.split_once('@')?;
        return Some(ARTIFACTS.into_iter().chain(artifact.split('/')).map(of_entry).chain([None]).collect());
    }
    let directory = entry.rsplit_once('/').map(|(directory, _)| directory);
    Some(directory.into_iter().flat_map(|directory| directory.split('/')).map(of_entry).collect())
}

fn is_digest_directory(name: &str) -> bool {
    let hex = name.strip_prefix("sha256-");
    hex.is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// A segment as its reference writes it. `None` for one of the location's that is no encoding of the cache's, is a
/// shortened one, or names something no host or repository component holds.
fn plain((segment, encoded): (&str, bool)) -> Option<String> {
    if !encoded {
        return Some(segment.to_owned());
    }
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut bytes = segment.bytes();
    let mut decoded = Vec::with_capacity(segment.len());
    while let Some(byte) = bytes.next() {
        decoded.push(match byte {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' => byte,
            b'%' => digit(bytes.next()?)? * 16 + digit(bytes.next()?)?,
            _ => return None,
        });
    }
    let decoded = String::from_utf8(decoded).ok()?;
    let refused = |one: char| matches!(one, '/' | '@' | '#') || one.is_whitespace() || one.is_control();
    (!decoded.contains(refused)).then_some(decoded)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const DIGEST: &str = "sha256-f84a581552deb49708eebecfe4250c26de6ef83bb7452395c3ac9c48905ba754";
    const PUBLISHED: &str = "oci://ghcr.io/acme/shop@sha256:00#sha256-00";

    /// `target`, a path below the closure's root, as a report of a closure with `entry` writes it.
    fn written(entry: &str, target: &str) -> String {
        let directory = match entry.strip_prefix("oci://") {
            Some(reference) => {
                format!("cache/manifests/oci/{}/sha256-00", reference.split_once('@').unwrap().0)
            }
            None => entry.rsplit_once('/').unwrap().0.to_owned(),
        };
        let from: Vec<&str> = directory.split('/').collect();
        let to: Vec<&str> = target.split('/').collect();
        let shared = from.iter().zip(&to).take_while(|(one, other)| one == other).count();
        let up = std::iter::repeat_n("..", from.len() - shared);
        format!("./{}", up.chain(to[shared..].iter().copied()).collect::<Vec<_>>().join("/"))
    }

    #[test]
    fn every_artifact_of_telo_s_layout_reads_back_to_its_reference_from_every_entry() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../telo/kernel/cache-layout-conformance/vectors.json");
        let vectors: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut read = 0;
        for row in vectors["manifestCopies"].as_array().unwrap() {
            let (reference, Some(path)) = (row["ref"].as_str().unwrap(), row["path"].as_str()) else { continue };
            if !reference.starts_with("oci://") {
                continue;
            }
            let target = format!("cache/manifests/{}", path.strip_suffix("/telo.yaml").unwrap_or(path));
            for entry in ["app/telo.yaml", "app/a/b/telo.yaml", PUBLISHED] {
                let location = written(entry, &target);
                // A module nested in an artifact is no registry location of its own.
                let expected = match path.ends_with("/telo.yaml") {
                    true => reference.split('@').next().unwrap().to_owned(),
                    false => location.clone(),
                };
                assert_eq!(module_location(entry, &location), expected, "{} from {entry}", row["id"]);
                read += 1;
            }
        }
        assert!(read >= 12, "{read}");
        // The entry's own segments are as its reference writes them.
        let beside = format!("./../../agent/{DIGEST}");
        assert_eq!(
            module_location("oci://localhost:5000/acme/shop@sha256:00", &beside),
            "oci://localhost:5000/acme/agent"
        );
    }

    #[test]
    fn what_is_no_artifact_s_directory_of_the_cache_stays_as_it_is() {
        let artifacts = "./../cache/manifests/oci";
        let local = [
            // Too shallow, and too deep.
            format!("{artifacts}/ghcr.io/{DIGEST}"),
            format!("{artifacts}/ghcr.io/acme/agent/{DIGEST}/chat"),
            // In the application's own tree.
            format!("./cache/manifests/oci/ghcr.io/acme/agent/{DIGEST}"),
            format!("./../cache/manifests/url/modules.example/acme/lib/{DIGEST}"),
            format!("{artifacts}/ghcr.io/acme/agent/1.0.0"),
            format!("{artifacts}/ghcr.io/acme/aaaa~a5ba0000/{DIGEST}"),
            format!("{artifacts}/localhost%3a5000/acme/agent/{DIGEST}"),
            format!("{artifacts}/ghcr.io/a%2Fb/{DIGEST}"),
            format!("./../../cache/manifests/oci/ghcr.io/acme/agent/{DIGEST}"),
            format!("../cache/manifests/oci/ghcr.io/acme/agent/{DIGEST}"),
            "oci://ghcr.io/acme/agent".to_owned(),
            "./".to_owned(),
            "Telo".to_owned(),
        ];
        for location in local {
            assert_eq!(module_location("app/telo.yaml", &location), location);
        }
        // Inside a published application's own artifact.
        let within = format!("./x/{DIGEST}");
        assert_eq!(module_location(PUBLISHED, &within), within);
        let read = module_location("app/telo.yaml", &format!("{artifacts}/ghcr.io/acme/agent/{DIGEST}"));
        assert_eq!(read, "oci://ghcr.io/acme/agent");
        assert_eq!(module_location("app/telo.yaml", &read), read);
    }

    #[test]
    fn a_report_s_own_needs_are_read_and_those_of_the_applications_it_runs_are_not() {
        let location = format!("./../cache/manifests/oci/ghcr.io/acme/queue/{DIGEST}");
        let need = |module: &str| json!({ "declaredBy": module, "type": { "module": module, "name": "QueueAccess" } });
        let report = json!({ "needs": [need(&location)], "applications": [{ "path": "jobs", "needs": [need(&location)] }] });
        assert_eq!(
            with_module_locations("app/telo.yaml", report),
            json!({
                "needs": [need("oci://ghcr.io/acme/queue")],
                "applications": [{ "path": "jobs", "needs": [need(&location)] }],
            })
        );
    }
}
