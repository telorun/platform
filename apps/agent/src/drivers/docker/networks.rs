//! A network per environment, with the range the machine gave it. No Node twin.

use serde_json::{json, Value};
use telorun_http_transport::http::StatusCode;

use super::engine::{unless_gone, CallError, Called};
use super::claim_relay::{relay_name, RELAY_ROLE};
use super::{Docker, CONTROL_PLANE_ROLE, ENVIRONMENT_LABEL, MACHINE_LABEL, ROLE_LABEL};
use crate::machine::instances::Names;
use crate::machine::subnets::Subnet;

/// Of an environment's network.
pub const NETWORK_ROLE: &str = "network";

pub enum Whose {
    /// Not this agent's environments' or sessions': a preparation's is there until it was removed.
    Others,
    ControlPlane,
}

/// The ranges of a network.
fn ranges(network: &Value) -> Vec<Subnet> {
    let configured = network["IPAM"]["Config"].as_array().into_iter().flatten();
    configured.filter_map(|config| config["Subnet"].as_str()?.parse().ok()).collect()
}

/// The network of an environment.
pub fn network_name(machine: &str, environment_id: &str) -> String {
    format!("telo-{machine}-{environment_id}")
}

/// The environment a network is of, by its name.
pub fn environment_of<'a>(machine: &str, network: &'a str) -> Option<&'a str> {
    network.strip_prefix("telo-")?.strip_prefix(machine)?.strip_prefix('-')
}

impl Docker {
    pub fn network_name(&self, environment_id: &str) -> String {
        network_name(&self.machine, environment_id)
    }

    /// Has no claim relay in the network of an environment any more: its own goes, another offering's leaves. Both
    /// come again once the range they are to have an address in is there.
    async fn vacate(&self, name: &str, environment_id: &str, network: &Value) -> Called<()> {
        let own = relay_name(&self.machine, environment_id);
        for relay in network["Containers"].as_object().into_iter().flatten().filter_map(|(_, of)| of["Name"].as_str()) {
            if relay == own {
                self.engine.remove_container(&own).await?;
            } else if relay.strip_suffix(RELAY_ROLE).is_some_and(|of| environment_of(&self.machine, of).is_some()) {
                let body = json!({ "Container": relay, "Force": true });
                unless_gone(self.engine.post(&format!("/networks/{name}/disconnect"), Some(&body)).await.map(drop))?;
            }
        }
        Ok(())
    }

    pub async fn network_of(&self, names: &Names, subnet: Subnet) -> Called<()> {
        let name = self.network_name(&names.environment_id);
        let found: Called<Value> = self.engine.get(&format!("/networks/{name}")).await;
        match found {
            Ok(network) if ranges(&network) == [subnet] => return Ok(()),
            Ok(network) => {
                self.vacate(&name, &names.environment_id, &network).await?;
                unless_gone(self.engine.delete(&format!("/networks/{name}")).await)?
            }
            Err(error) if error.is(StatusCode::NOT_FOUND) => {}
            Err(error) => return Err(error),
        }
        self.make_network(&name, subnet, false, (ENVIRONMENT_LABEL, &names.environment_id), NETWORK_ROLE).await
    }

    /// One whose `internal` is set leads nowhere, the machine included. `of` is the label naming whose it is.
    pub async fn make_network(&self, name: &str, subnet: Subnet, internal: bool, of: (&str, &str), role: &str) -> Called<()> {
        let mut options = json!({});
        let mut range = json!({ "Subnet": subnet.to_string(), "Gateway": subnet.gateway().to_string() });
        if internal {
            // The machine has no address on it either, so nothing that listens there is reached by it.
            options["com.docker.network.bridge.inhibit_ipv4"] = "true".into();
        } else {
            // Nobody who is connected to it is given where the environment is asked.
            range["AuxiliaryAddresses"] = json!({ "service": subnet.service().to_string() });
        }
        let (of_label, of) = of;
        let body = json!({
            "Name": name,
            "Driver": "bridge",
            "Internal": internal,
            "EnableIPv6": false,
            "IPAM": { "Config": [range] },
            "Options": options,
            "Labels": { MACHINE_LABEL: self.machine, ROLE_LABEL: role, of_label: of },
        });
        match self.engine.post("/networks/create", Some(&body)).await {
            Ok(_) => Ok(()),
            Err(error) if error.is(StatusCode::CONFLICT) => Ok(()),
            // Somebody took the range meanwhile: another is found the next time.
            Err(CallError::Answered(_, why)) if why.contains("overlaps") => Err(CallError::Unavailable(why)),
            Err(error) => Err(error),
        }
    }

    pub async fn subnets(&self, whose: Whose) -> Called<Vec<Subnet>> {
        let networks: Vec<Value> = self.engine.get("/networks").await?;
        let wanted = |network: &&Value| {
            let labels = &network["Labels"];
            match whose {
                Whose::Others => {
                    let role = labels[ROLE_LABEL].as_str();
                    labels[MACHINE_LABEL].as_str() != Some(&self.machine)
                        || !matches!(role, Some(NETWORK_ROLE | super::sessions::SESSION_NETWORK_ROLE))
                }
                Whose::ControlPlane => labels[ROLE_LABEL].as_str() == Some(CONTROL_PLANE_ROLE),
            }
        };
        Ok(networks.iter().filter(wanted).flat_map(ranges).collect())
    }
}
