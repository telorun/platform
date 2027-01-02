//! **Namespace access**: the need `Kubernetes.NamespaceAccess`, which the driver supplies itself to the environments
//! of the projects `namespaceAccess.allowedProjectIds` lists, each in a namespace of its own: an app in its stage's
//! namespace is given none, where it would read every neighbour's Secrets. What a version asks and the
//! shape of its pods (the account `app`, a projected token, the need's variables) are pinned in the record as it
//! rolls out; whether it may is the setting's at every step, as the Role and the RoleBinding `app` are there or not.
//! What a provisioner makes there, which carries no label of the agent's, is reached as the policy `provisioned`
//! says. No Node twin.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use telo_agent_protocol::{
    with_module_locations, ApplicationContract, Deployment, NeedType, PresentEnvironment, SuppliedNeed, INPUTS_MISSING,
};
use telorun_deploy_protocol::OutcomeCode;

use super::api::Resource;
use super::checks;
use super::driver::Kubernetes;
use super::environments::{ClusterEnvironment, ClusterRun, Failure};
use super::objects::{dns, policy, APP};
use super::places::{peers, Place};
use super::settings::Settings;
use super::MACHINE_LABEL;
use crate::driver::outcome;
use crate::machine::run::Version;

const MODULE: &str = "oci://ghcr.io/telorun/kubernetes";
const NEED: &str = "NamespaceAccess";
const LABEL: &str = "namespace access";
const PROJECTS_SETTING: [&str; 2] = ["namespaceAccess", "allowedProjectIds"];

/// The API server as every pod of a cluster finds it, a name its certificate always holds.
const API_SERVER: &str = "https://kubernetes.default.svc";
/// The port of the Service `kubernetes`.
const API_SERVER_PORT: u16 = 443;
/// The EndpointSlice of that Service, which the API server keeps.
const API_SERVER_SLICE: (&str, &str) = ("default", "kubernetes");
/// The ConfigMap Kubernetes keeps in every namespace: the authority the API server's certificate chains to.
pub const ROOT_CA: &str = "kube-root-ca.crt";
const TOKEN_DIRECTORY: &str = "/var/run/secrets/deploy.telo.run/namespace-access";
const TOKEN_VOLUME: &str = "namespace-access";
/// The kubelet replaces the token well before it ends.
const TOKEN_SECONDS: u64 = 3600;

/// What a version is given of its namespace, as it was rolled out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Access {
    /// The rules it asks for, each `{ apiGroups, resources, verbs }`.
    pub rules: Vec<Value>,
    /// The variable each field of the need is read from, by the field.
    pub variables: BTreeMap<String, String>,
}

/// The need as a version declares it.
#[derive(Debug, Clone, PartialEq)]
pub struct AccessNeed {
    path: String,
    /// Whether every configuration of the version misses it where nothing supplies it.
    missed: bool,
    access: Access,
}

/// What a contract's needs report says of the need; `None` for a version that does not declare it.
pub fn access_need(contract: &ApplicationContract) -> Option<AccessNeed> {
    let report = with_module_locations(&contract.entry, Value::Object(contract.needs.clone()));
    let of_type = |need: &&Value| need["type"]["module"] == MODULE && need["type"]["name"] == NEED;
    let need = report.get("needs")?.as_array()?.iter().find(of_type)?;
    let rules = need["parameters"]["rules"].as_array().into_iter().flatten();
    let rule = |rule: &Value| json!({ "apiGroups": rule["apiGroups"], "resources": rule["resources"], "verbs": rule["verbs"] });
    let fields = need["fields"].as_object().into_iter().flatten();
    let variables = fields.filter_map(|(field, of)| Some((field.clone(), of["env"].as_str()?.to_owned())));
    Some(AccessNeed {
        path: need["path"].as_str().unwrap_or_default().to_owned(),
        missed: need["required"] != false && need["optional"] != true && need.get("requiredWhen").is_none(),
        access: Access { rules: rules.map(rule).collect(), variables: variables.collect() },
    })
}

impl Access {
    /// Whether the deployment brings values of its own for the need, which nothing is supplied beside.
    fn is_set(&self, deployment: &Deployment) -> bool {
        deployment.environment.iter().any(|variable| self.variables.values().any(|name| *name == variable.name))
    }

    /// Has `pod` run as the account `app` with a token of its own, in the container `app` alone, which reads the
    /// need's fields from its variables.
    pub fn give(&self, namespace: &str, pod: &mut Value) {
        pod["serviceAccountName"] = json!(APP);
        let token = json!({
            "name": TOKEN_VOLUME,
            "projected": { "sources": [{ "serviceAccountToken": { "path": "token", "expirationSeconds": TOKEN_SECONDS } }] },
        });
        let variables = self.variables.iter().filter_map(|(field, name)| {
            let value = match field.as_str() {
                "server" => json!({ "value": API_SERVER }),
                "namespace" => json!({ "value": namespace }),
                "tokenFile" => json!({ "value": format!("{TOKEN_DIRECTORY}/token") }),
                "caCertificate" => json!({ "valueFrom": { "configMapKeyRef": { "name": ROOT_CA, "key": "ca.crt" } } }),
                _ => return None,
            };
            let mut variable = json!({ "name": name });
            variable.as_object_mut()?.extend(value.as_object().cloned().unwrap_or_default());
            Some(variable)
        });
        pod["containers"][0]["env"] = variables.collect();
        let mount = json!({ "name": TOKEN_VOLUME, "mountPath": TOKEN_DIRECTORY, "readOnly": true });
        for (list, item) in [("/volumes", token), ("/containers/0/volumeMounts", mount)] {
            if let Some(list) = pod.pointer_mut(list).and_then(Value::as_array_mut) {
                list.push(item);
            }
        }
    }
}

/// The account a version with the access runs as, which no pod is given a token of unasked.
pub fn account(namespace: &str) -> Value {
    json!({
        "apiVersion": "v1", "kind": "ServiceAccount",
        "metadata": { "name": APP, "namespace": namespace },
        "automountServiceAccountToken": false,
    })
}

/// The Role `app` of `namespace` with `rules`, and what binds it to the account `app` there.
pub fn grant(namespace: &str, rules: &[Value]) -> [(Resource, Value); 2] {
    let rbac = "rbac.authorization.k8s.io";
    let role = json!({
        "apiVersion": format!("{rbac}/v1"), "kind": "Role",
        "metadata": { "name": APP, "namespace": namespace },
        "rules": rules,
    });
    let binding = json!({
        "apiVersion": format!("{rbac}/v1"), "kind": "RoleBinding",
        "metadata": { "name": APP, "namespace": namespace },
        "roleRef": { "apiGroup": rbac, "kind": "Role", "name": APP },
        "subjects": [{ "kind": "ServiceAccount", "name": APP, "namespace": namespace }],
    });
    [(Resource::roles(), role), (Resource::role_bindings(), binding)]
}

/// The API server, as an egress rule: by its ports alone, since networks disagree on whether an address range matches it.
fn api_server(ports: &BTreeSet<u16>) -> Value {
    let ports: Vec<Value> = ports.iter().map(|port| json!({ "protocol": "TCP", "port": port })).collect();
    json!({ "ports": ports })
}

/// What reaches the pods a version makes in its namespace, and what they reach: their own namespace and the claimants
/// in, the cluster's DNS, their own namespace and the API server out.
fn provisioned(settings: &Settings, namespace: &str, claimants: &[Place], ports: &BTreeSet<u16>) -> Value {
    let mut from = vec![json!({ "podSelector": {} })];
    from.extend(peers(settings, claimants));
    policy(
        namespace,
        "provisioned",
        json!({
            "podSelector": { "matchExpressions": [{ "key": MACHINE_LABEL, "operator": "DoesNotExist" }] },
            "policyTypes": ["Ingress", "Egress"],
            "ingress": [{ "from": from }],
            "egress": [{ "to": [{ "podSelector": {} }] }, dns(), api_server(ports)],
        }),
    )
}

/// What an environment is given of its namespace, as its objects say it.
pub struct Granted {
    pub objects: Vec<(Resource, Value)>,
    /// What its own instances reach for it.
    pub egress: Value,
}

impl ClusterRun {
    /// The rules of these versions together, each once; `None` where none of them has the access.
    fn rules_of(&self, versions: &[&Version]) -> Option<Vec<Value>> {
        let accesses: Vec<&Access> = versions.iter().filter_map(|version| self.accesses.get(&version.deployment.id)).collect();
        let mut rules: Vec<Value> = Vec::new();
        for rule in accesses.iter().flat_map(|access| &access.rules) {
            if !rules.contains(rule) {
                rules.push(rule.clone());
            }
        }
        (!accesses.is_empty()).then_some(rules)
    }
}

impl ClusterEnvironment {
    /// Pins the access a version that rolls out is given, or refuses the version where it cannot do without.
    pub(super) async fn pin_access(
        &self,
        environment: &PresentEnvironment,
        run: &mut ClusterRun,
        version: &Version,
        need: Option<&AccessNeed>,
    ) -> Result<(), Failure> {
        let deployment = &version.deployment;
        let Some(need) = need.filter(|need| !need.access.is_set(deployment)) else { return Ok(()) };
        if !run.accesses.contains_key(&deployment.id) {
            let project = environment.project_id.as_deref().unwrap_or("it is of");
            let withheld = match (run.placed()?.in_stage(), self.driver.grants_access(), self.driver.permits(environment)) {
                (Some(_), ..) => {
                    Some(format!("this app runs in its stage's namespace, where {LABEL} is not given: deploy it as a new app"))
                }
                (None, true, true) => None,
                (None, true, false) => Some(format!("this target does not allow {LABEL} for project {project}")),
                (None, false, _) => Some(format!("the agent's account lacks the rights {LABEL} takes: upgrade the agent's chart")),
            };
            if let Some(why) = withheld {
                if !need.missed {
                    return Ok(());
                }
                let detail = format!("{} (Kubernetes.{NEED}): {why}", need.path);
                return Err(Failure::Final(outcome(OutcomeCode::InputsMissing, INPUTS_MISSING, Some(detail))));
            }
        }
        // Before any pod is made that the policies could not let to it.
        self.driver.api_server_ports().await?;
        run.accesses.entry(deployment.id.clone()).or_insert_with(|| need.access.clone());
        Ok(())
    }

    /// What the environment is given of its namespace while `versions` run; `None` where none of them has the access.
    pub(super) async fn granted(
        &self,
        environment: &PresentEnvironment,
        run: &ClusterRun,
        namespace: &str,
        versions: &[&Version],
        claimants: &[Place],
    ) -> Result<Option<Granted>, Failure> {
        let Some(rules) = run.rules_of(versions) else { return Ok(None) };
        let ports = self.driver.api_server_ports().await?;
        let mut objects = vec![(Resource::network_policies(), provisioned(&self.driver.settings, namespace, claimants, &ports))];
        // Under a chart taken back to one that gives no right to them, they are left as they are.
        if self.driver.grants_access() {
            objects.push((Resource::service_accounts(), account(namespace)));
            if self.driver.permits(environment) {
                objects.extend(grant(namespace, &rules));
            }
        }
        Ok(Some(Granted { objects, egress: api_server(&ports) }))
    }

    /// Takes the rights of an environment whose project is listed no more, ahead of all else of its step.
    pub(super) async fn withdraw(&self, environment: &PresentEnvironment, run: &ClusterRun) -> Result<(), String> {
        if run.accesses.is_empty() || !self.driver.grants_access() || self.driver.permits(environment) {
            return Ok(());
        }
        let place = run.placed()?;
        let namespace = place.namespace(&self.driver.settings);
        for resource in [Resource::role_bindings(), Resource::roles()] {
            let removed = self.driver.applier.remove_first(&place.scope(), &resource, &namespace, APP).await;
            let Err(error) = removed else { continue };
            // Deleted by hand, it has nothing left to take, and the step goes on to make it again.
            let there = self.driver.cluster.read(&Resource::namespaces(), None, &namespace).await;
            if there.is_ok_and(|there| there.is_none()) {
                return Ok(());
            }
            return Err(format!("its rights in {namespace} are not taken: {}", error.why()));
        }
        Ok(())
    }
}

/// The driver's settings beside those every driver on a machine takes.
pub fn settings_schema() -> Map<String, Value> {
    let mut schema = crate::machine::settings_schema();
    let access = json!({
        "description": "Which projects' apps may act in their own namespace (Kubernetes.NamespaceAccess).",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "allowedProjectIds": {
                "description": "The ids of the projects; none where it is left out.",
                "type": "array",
                "uniqueItems": true,
                "items": { "type": "string", "minLength": 1 },
            },
        },
    });
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert(PROJECTS_SETTING[0].to_owned(), access);
    }
    schema
}

impl Kubernetes {
    /// The projects whose environments are given the access, as the target's settings read last say.
    pub(super) fn access_projects(&self) -> BTreeSet<String> {
        let Some(context) = self.context.get() else { return BTreeSet::new() };
        let settings = context.settings.borrow();
        let listed = settings.as_ref().and_then(|settings| settings.values.get(PROJECTS_SETTING[0])?.get(PROJECTS_SETTING[1])?.as_array());
        listed.into_iter().flatten().filter_map(|id| id.as_str()).map(str::to_owned).collect()
    }

    fn permits(&self, environment: &PresentEnvironment) -> bool {
        environment.project_id.as_ref().is_some_and(|id| self.access_projects().contains(id))
    }

    /// Whether the agent's account may give the access, which a chart from before it does not let it.
    pub(super) fn grants_access(&self) -> bool {
        self.grants_access.get()
    }

    /// Asks whether it may, while it is not known to.
    pub(super) async fn ask_grants(&self) -> Result<(), String> {
        if !self.grants_access.get() && checks::access_lacking(&self.cluster, &self.settings).await?.is_empty() {
            self.grants_access.set(true);
            self.changed();
        }
        Ok(())
    }

    /// The same as the driver begins and at each tend, where an answer that did not come changes nothing.
    pub(super) async fn look_at_grants(&self) {
        if let Err(why) = self.ask_grants().await {
            tracing::warn!(why, "whether the agent may give applications rights in their namespaces is not known");
        }
    }

    pub(super) fn supplied_needs(&self) -> Option<Vec<SuppliedNeed>> {
        self.grants_access().then(|| {
            vec![SuppliedNeed {
                r#type: NeedType { module: MODULE.to_owned(), name: NEED.to_owned() },
                label: LABEL.to_owned(),
                projects_setting: PROJECTS_SETTING.join("."),
            }]
        })
    }

    /// Reads at which ports the API server's endpoints are. What was read before is kept where they cannot be read
    /// now, or are not there.
    pub(super) async fn read_api_server(&self) -> Result<(), String> {
        let (namespace, name) = API_SERVER_SLICE;
        let read = self.cluster.read(&Resource::endpoint_slices(), Some(namespace), name).await;
        let slice = read.map_err(|error| format!("EndpointSlice {name} of {namespace} cannot be read: {}", error.why()))?;
        let listed = slice.iter().flat_map(|slice| slice["ports"].as_array().into_iter().flatten());
        let tcp = listed.filter(|port| port["protocol"].as_str().is_none_or(|protocol| protocol == "TCP"));
        let mut ports: BTreeSet<u16> = tcp.filter_map(|port| port["port"].as_u64()?.try_into().ok()).collect();
        if !ports.is_empty() {
            ports.insert(API_SERVER_PORT);
            *self.api_server.borrow_mut() = ports;
        }
        Ok(())
    }

    /// The ports the API server is reached at: the Service's and its endpoints'.
    async fn api_server_ports(&self) -> Result<BTreeSet<u16>, Failure> {
        if self.api_server.borrow().is_empty() {
            self.read_api_server().await?;
        }
        let ports = self.api_server.borrow().clone();
        if ports.is_empty() {
            let (namespace, name) = API_SERVER_SLICE;
            let detail = format!(
                "EndpointSlice {name} of {namespace} is not there or names no TCP port, and the network policy that lets \
                 the app reach the API server needs its port from it"
            );
            let message = "The version could not be put in place.";
            return Err(Failure::Final(outcome(OutcomeCode::ApplyFailed, message, Some(detail))));
        }
        Ok(ports)
    }
}
