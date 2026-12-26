//! Scale to zero, gated by the feature `scaleToZero` both ways: the item's and `held`'s `scaleToZero`, the observed
//! `scaledToZero` and `facts.limits.scaleToZero`. No Node twin.

use serde_json::{Map, Value};

use crate::shape::words;

/// The word of `features` both sides gate what this module adds by: the control plane sends `scaleToZero` only to an
/// agent whose features hold it, and answers the word only to such an agent; an agent says `scaledToZero`,
/// `held.scaleToZero` and `facts.limits.scaleToZero` only once an answer's features hold it.
pub const SCALE_TO_ZERO_FEATURE: &str = "scaleToZero";

words! {
    /// What a machine's own configuration makes of scale to zero: every environment there does.
    pub enum ScaleToZeroLimit {
        Required = "required",
    }
}

/// Whether a version can be started by a connection: its declared `inputs` (`{ variables, secrets, ports }`, as its
/// `closure.json` has them) hold at least one port of `transport` `tcp` and `exposure` `network`. Declarations that
/// cannot be read make a version not wakeable.
pub fn is_wakeable(inputs: &Map<String, Value>) -> bool {
    wakeable(inputs).next().is_some()
}

/// The names of the ports whose connections start a version, of the same declared `inputs`: those [`is_wakeable`]
/// asks for one of.
pub fn wakeable_ports(inputs: &Map<String, Value>) -> Vec<String> {
    wakeable(inputs).filter_map(|port| port.get("name")?.as_str()).map(str::to_owned).collect()
}

fn wakeable(inputs: &Map<String, Value>) -> impl Iterator<Item = &Value> {
    let ports = inputs.get("ports").and_then(Value::as_array).into_iter().flatten();
    ports.filter(|port| {
        port.get("transport").and_then(Value::as_str) == Some("tcp")
            && port.get("exposure").and_then(Value::as_str) == Some("network")
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn inputs(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn a_version_is_wakeable_by_one_tcp_port_open_to_the_network() {
        let port = |transport: &str, exposure: &str| {
            json!({ "name": format!("{transport}-{exposure}"), "transport": transport, "exposure": exposure })
        };
        let one = inputs(json!({ "ports": [port("udp", "network"), port("tcp", "local"), port("tcp", "network")] }));
        assert!(is_wakeable(&one));
        assert_eq!(wakeable_ports(&one), ["tcp-network"]);
        assert!(!is_wakeable(&inputs(json!({ "ports": [port("udp", "network"), port("tcp", "local")] }))));
        assert!(!is_wakeable(&inputs(json!({ "ports": [] }))));
        assert!(!is_wakeable(&inputs(json!({ "ports": "tcp" }))));
        assert!(!is_wakeable(&inputs(json!({}))));
    }
}
