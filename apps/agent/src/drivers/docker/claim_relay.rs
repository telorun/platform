//! Claim relays as containers, `telo-<machine>-<environment>-claim-relay`: the agent's own image running its hidden
//! command, `unless-stopped`, confined as every helper of the agent's is, in the offering's environment's network and
//! in each claimant's. Between those it passes nothing on but what its program forwards. No Node twin.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use serde_json::{json, Map, Value};
use telorun_http_transport::http::StatusCode;

use super::engine::{encoded, filters, unless_gone, Called, Engine};
use super::networks::{environment_of, network_name};
use super::{bind, confined, replacement, ENVIRONMENT_LABEL, MACHINE_LABEL, ROLE_LABEL};
use crate::bounds::{
    CLAIM_RELAY_CPU_MILLICORES, CLAIM_RELAY_FILES, CLAIM_RELAY_MEMORY_MIB, CLAIM_RELAY_PROCESSES,
};
use crate::machine::caddy::proxy_files::PROXY_USER;
use crate::machine::claim_relay::wire::{COMMAND, DIRECTORY_FLAG};
use crate::machine::claim_relay::{Membership, RelayHost, RelaySpec, SeenRelay};
use crate::machine::instances::{Done, EngineError};

/// What a relay's container is told by, beside its machine and its environment.
pub const RELAY_ROLE: &str = "claim-relay";
/// Where it has the directory it shares with the agent.
const SHARED_AT: &str = "/claim-relay";

pub struct RelayContainers {
    pub engine: Engine,
    pub machine: String,
    /// The image of the agent's program, where that is in no container.
    pub image: Option<String>,
}

/// A relay's container, of an environment's network.
pub fn relay_name(machine: &str, environment_id: &str) -> String {
    format!("{}-{RELAY_ROLE}", network_name(machine, environment_id))
}

impl RelayContainers {
    fn path(&self, environment_id: &str) -> String {
        format!("/containers/{}", encoded(&relay_name(&self.machine, environment_id)))
    }

    fn network(&self, environment_id: &str) -> String {
        format!("/networks/{}", encoded(&network_name(&self.machine, environment_id)))
    }

    fn container(&self, spec: &RelaySpec) -> Value {
        let mut host = confined(CLAIM_RELAY_MEMORY_MIB, CLAIM_RELAY_CPU_MILLICORES, CLAIM_RELAY_PROCESSES);
        let network = network_name(&self.machine, &spec.environment_id);
        host["NetworkMode"] = network.as_str().into();
        host["Mounts"] = json!([bind(&spec.directory, SHARED_AT, false)]);
        host["RestartPolicy"] = json!({ "Name": "unless-stopped" });
        // It is in several networks, and is no way from one to another.
        host["Sysctls"] = json!({ "net.ipv4.ip_forward": "0" });
        host["Ulimits"] = json!([{ "Name": "nofile", "Soft": CLAIM_RELAY_FILES, "Hard": CLAIM_RELAY_FILES }]);
        host["LogConfig"] = json!({ "Type": "local", "Config": { "max-size": "1m", "max-file": "2" } });
        let mut endpoints = Map::new();
        endpoints.insert(network, json!({ "IPAMConfig": { "IPv4Address": spec.address.to_string() } }));
        json!({
            "Image": spec.image,
            "Cmd": [COMMAND, DIRECTORY_FLAG, SHARED_AT],
            "User": format!("{PROXY_USER}:{PROXY_USER}"),
            "WorkingDir": "/",
            "Healthcheck": { "Test": ["NONE"] },
            "Labels": {
                MACHINE_LABEL: self.machine, ROLE_LABEL: RELAY_ROLE, ENVIRONMENT_LABEL: spec.environment_id,
            },
            "HostConfig": host,
            "NetworkingConfig": { "EndpointsConfig": endpoints },
        })
    }

    async fn names(&self) -> Called<Vec<String>> {
        let labels = [format!("{MACHINE_LABEL}={}", self.machine), format!("{ROLE_LABEL}={RELAY_ROLE}")];
        let of_ours = filters(&json!({ "label": labels }));
        let containers: Vec<Value> = self.engine.get(&format!("/containers/json?all=1&filters={of_ours}")).await?;
        let of = |container: &Value| container["Labels"][ENVIRONMENT_LABEL].as_str().map(str::to_owned);
        Ok(containers.iter().filter_map(of).collect())
    }

    async fn relay(&self, environment_id: &str) -> Called<Option<SeenRelay>> {
        let inspected: Value = match self.engine.get(&format!("{}/json", self.path(environment_id))).await {
            Ok(inspected) => inspected,
            Err(error) if error.is(StatusCode::NOT_FOUND) => return Ok(None),
            Err(error) => return Err(error),
        };
        let state = &inspected["State"];
        let networks = inspected["NetworkSettings"]["Networks"].as_object().into_iter().flatten();
        let networks = networks.filter_map(|(name, endpoint)| {
            let address = endpoint["IPAMConfig"]["IPv4Address"].as_str().or(endpoint["IPAddress"].as_str())?;
            let name_of = crate::machine::claim_relay::host_name(environment_id);
            let aliases = endpoint["Aliases"].as_array().into_iter().flatten();
            let named = aliases.into_iter().any(|alias| *alias == name_of);
            let membership = Membership { address: address.parse().ok()?, named };
            Some((environment_of(&self.machine, name)?.to_owned(), membership))
        });
        Ok(Some(SeenRelay {
            environment_id: environment_id.to_owned(),
            running: state["Running"] == true || state["Restarting"] == true,
            networks: networks.collect::<BTreeMap<_, _>>(),
        }))
    }

    async fn relays(&self, environment_id: Option<&str>) -> Called<Vec<SeenRelay>> {
        let of = match environment_id {
            Some(id) => vec![id.to_owned()],
            None => self.names().await?,
        };
        let mut seen = Vec::new();
        for id in of {
            seen.extend(self.relay(&id).await?);
        }
        Ok(seen)
    }
}

impl RelayHost for RelayContainers {
    fn image(&self) -> Done<'_, String> {
        Box::pin(async {
            match &self.image {
                Some(image) => Ok(image.clone()),
                None => replacement::own_image(&self.engine).await,
            }
        })
    }

    fn seen<'a>(&'a self, environment_id: Option<&'a str>) -> Done<'a, Vec<SeenRelay>> {
        Box::pin(async move { Ok(self.relays(environment_id).await?) })
    }

    fn make<'a>(&'a self, spec: &'a RelaySpec) -> Done<'a, ()> {
        Box::pin(async move {
            let name = relay_name(&self.machine, &spec.environment_id);
            let path = format!("/containers/create?name={}", encoded(&name));
            Ok(self.engine.post(&path, Some(&self.container(spec))).await.map(drop)?)
        })
    }

    fn start<'a>(&'a self, environment_id: &'a str) -> Done<'a, ()> {
        Box::pin(async move {
            Ok(self.engine.post(&format!("{}/start", self.path(environment_id)), None).await.map(drop)?)
        })
    }

    fn join<'a>(
        &'a self,
        environment_id: &'a str,
        of: &'a str,
        address: Ipv4Addr,
        name: Option<&'a str>,
    ) -> Done<'a, ()> {
        Box::pin(async move {
            let body = json!({
                "Container": relay_name(&self.machine, environment_id),
                "EndpointConfig": {
                    "IPAMConfig": { "IPv4Address": address.to_string() },
                    "Aliases": name.into_iter().collect::<Vec<_>>(),
                },
            });
            Ok(self.engine.post(&format!("{}/connect", self.network(of)), Some(&body)).await.map(drop)?)
        })
    }

    fn leave<'a>(&'a self, environment_id: &'a str, of: &'a str) -> Done<'a, ()> {
        Box::pin(async move {
            let body = json!({ "Container": relay_name(&self.machine, environment_id), "Force": true });
            let left = self.engine.post(&format!("{}/disconnect", self.network(of)), Some(&body)).await.map(drop);
            Ok(unless_gone(left)?)
        })
    }

    fn remove<'a>(&'a self, environment_id: &'a str) -> Done<'a, ()> {
        Box::pin(async move {
            let name = relay_name(&self.machine, environment_id);
            Ok(self.engine.remove_container(&encoded(&name)).await.map_err(EngineError::from)?)
        })
    }
}
