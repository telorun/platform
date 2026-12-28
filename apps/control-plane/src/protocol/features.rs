//! What this control plane advertises. No Node twin.

use telorun_deploy_protocol::Feature;

/// A feature is listed once every request and member of it is served.
pub const ADVERTISED: &[Feature] = &[
    Feature::Sessions,
    Feature::ProjectsCreate,
    Feature::StagesCreate,
    Feature::StagesOrder,
    Feature::StagesProtected,
    Feature::AppsCreate,
    Feature::Archives,
    Feature::TeloVersions,
    Feature::Variables,
    Feature::VariablesErase,
    Feature::Needs,
    Feature::NeedOfferings,
    Feature::NeedClaims,
    Feature::Events,
    Feature::Logs,
    Feature::Cancel,
    Feature::Promote,
    Feature::Rollback,
    Feature::Redeploy,
    Feature::Restart,
    Feature::Suspend,
    Feature::Scale,
    Feature::ScaleToZero,
    Feature::Resources,
    Feature::Restore,
    Feature::Purge,
    Feature::Volumes,
    Feature::VolumesMove,
    Feature::Addresses,
    Feature::Domains,
    Feature::BaseDomains,
    Feature::Targets,
    Feature::TargetsDrain,
    Feature::Tokens,
    Feature::Trusts,
    Feature::DefaultPlacement,
    Feature::DeploymentState,
    Feature::Audit,
];

/// What a control plane that takes no deployments leaves out: whatever puts a version into an environment.
/// `createDeployment` is of no feature, and refuses every type of version itself.
const OF_DEPLOYMENTS: &[Feature] = &[Feature::Archives, Feature::Promote, Feature::Rollback, Feature::Redeploy];

pub fn advertised(deployments: bool) -> Vec<&'static str> {
    let served = |feature: &&Feature| deployments || !OF_DEPLOYMENTS.contains(feature);
    ADVERTISED.iter().filter(served).map(|feature| feature.as_str()).collect()
}
