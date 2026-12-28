//! Need offerings and need claims, gated by the feature `needClaims` both ways: the desired item `needClaim`, what an
//! agent says of a claim and of an offering's provisioner, and the need types its driver supplies itself. No Node
//! twin.

use serde_json::{Map, Value};

use crate::bounds::{NEED_FEATURES, NEED_FEATURE_CHARACTERS, NEED_PARAMETERS_BYTES};
use crate::common::{detail, id, is_identifier, is_path, item_generation, need_path};
use crate::desired::SealedInputs;
use crate::observed::Relation;
use crate::shape::{
    count, json, list, nullable, objects, of, text, text_of, unions, word, words, Boolean, List, Reading, Shape, Text,
};

/// The word of `features` both sides gate what this module adds by: the control plane sends the environment item's
/// `projectId` and `needOfferingId`, its deployment's `needClaimIds`, `needClaims` and a `needClaim` removal only to an
/// agent whose features hold it, and answers the word only to such an agent; an agent says `needClaims`,
/// `needOfferings`, `facts.suppliedNeeds` and a held deployment's `needClaimIds` only once an answer's features hold it.
pub const NEED_CLAIMS_FEATURE: &str = "needClaims";

words! {
    /// How a claim stands under the generation it is reported at.
    pub enum NeedClaimState {
        /// It waits for a provisioner's answer, or for one that can be called.
        Pending = "pending",
        Ready = "ready",
        /// The provisioner refused the need, or what it answered cannot be used.
        Failing = "failing",
        /// Its absent item was read, and the provisioner has not answered that it is gone.
        Deleting = "deleting",
        /// The provisioner answered that it is gone.
        Absent = "absent",
    }
}

/// A need claim's id: `clm_` and the provisioner protocol's claim id.
pub(crate) fn need_claim_id() -> Text {
    text_of("clm_ and 8 to 32 of a-z and 0-9, a-z first", 36, |text| {
        text.strip_prefix("clm_").is_some_and(|claim| {
            (8..=32).contains(&claim.len())
                && claim.starts_with(|letter: char| letter.is_ascii_lowercase())
                && claim.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9'))
        })
    })
}

fn need_features() -> List<Text> {
    list(NEED_FEATURES, text(1, NEED_FEATURE_CHARACTERS))
}

objects! {
    /// A need type: `module` is its location as `telo needs report` prints it, a ref with no version and no pin.
    pub struct NeedType {
        module: String = "module", text(1, 2048);
        name: String = "name", text_of("the name of a need type", 256, is_identifier);
    }

    /// The need a claim supplies, as its claimant declares it.
    pub struct ClaimedNeed {
        path: String = "path", need_path();
        /// The version range asked for; null for none.
        version: Option<String> = "version", nullable(text(0, 256));
        features: Vec<String> = "features", need_features();
        parameters: Map<String, Value> = "parameters", json(NEED_PARAMETERS_BYTES);
    }

    /// A claim to have made by the provisioner of an offering whose environment runs on this target.
    pub struct PresentNeedClaim {
        need_claim_id: String = "needClaimId", need_claim_id();
        generation: u64 = "generation", item_generation();
        /// 0 normally; another number than the last asks for the provisioner to be called now. Compared for
        /// difference, never for order.
        attempt: u64 = "attempt", count();
        offering_environment_id: String = "offeringEnvironmentId", id();
        /// Wherever it runs.
        claimant_environment_id: String = "claimantEnvironmentId", id();
        need: ClaimedNeed = "need", of();
    }

    /// Removed through the provisioner, with what it holds.
    pub struct AbsentNeedClaim {
        need_claim_id: String = "needClaimId", need_claim_id();
        generation: u64 = "generation", item_generation();
        /// Whose provisioner is asked, also for a claim the agent never knew.
        offering_environment_id: String = "offeringEnvironmentId", id();
    }

    /// What it takes to take a claim back under its own id.
    pub struct HeldNeedClaim {
        offering_environment_id: String = "offeringEnvironmentId", id();
        claimant_environment_id: String = "claimantEnvironmentId", id();
        need: ClaimedNeed = "need", of();
    }

    /// A claim as the agent's ledger holds it.
    pub struct ObservedNeedClaim {
        need_claim_id: String = "needClaimId", need_claim_id();
        /// Of the item it holds; `state` is one reached under it.
        generation: u64 = "generation", item_generation();
        relation: Relation = "relation", word();
        state: NeedClaimState = "state", word();
        /// Why it is `failing`; what it waits for, or what the provisioner last answered, while `pending` or
        /// `deleting`; null otherwise.
        message: Option<String> = "message", nullable(detail());
        /// The values for claimants on this target, sealed to the control plane (`seal_need_claim_values`): only
        /// while `ready`, and only until the control plane answered a report carrying them. Null while `ready` says
        /// that the values it answered a report of last still stand.
        internal: Option<SealedInputs> = "internal", nullable(of());
        /// Those for claimants on other targets, only beside `internal`; null there where the provisioner makes none.
        external: Option<SealedInputs> = "external", nullable(of());
        /// Set exactly for an `ahead` or `unlisted` one whose item is present.
        held: Option<HeldNeedClaim> = "held", nullable(of());
    }

    /// What the provisioner of an environment holding an offering last answered to `GET /v1/offering`, or why it could
    /// not be read: either the four members of an answer, or `message`.
    pub struct ObservedNeedOffering {
        need_offering_id: String = "needOfferingId", id();
        r#type: Option<NeedType> = "type", nullable(of());
        version: Option<String> = "version", nullable(text(1, 256));
        features: Option<Vec<String>> = "features", nullable(need_features());
        /// Whether its claims get a value set for claimants on other targets.
        external: Option<bool> = "external", nullable(Boolean);
        message: Option<String> = "message", nullable(detail());
    }

    /// A need type the driver supplies itself to the environments of the projects a setting of the target lists.
    pub struct SuppliedNeed {
        r#type: NeedType = "type", of();
        /// What it is called in a message.
        label: String = "label", text(1, 64);
        /// The path of the setting listing the ids of the projects, its names joined by dots.
        projects_setting: String = "projectsSetting", text_of("the path of a setting", 256, is_path);
    }
}

unions! {
    /// A need claim of an offering whose environment the target runs. Strict: a guess is wrong.
    pub enum DesiredNeedClaim by "state" {
        Present(PresentNeedClaim) = "present",
        Absent(AbsentNeedClaim) = "absent",
    }
}

impl DesiredNeedClaim {
    pub fn id(&self) -> &str {
        match self {
            Self::Present(present) => &present.need_claim_id,
            Self::Absent(absent) => &absent.need_claim_id,
        }
    }

    pub fn generation(&self) -> u64 {
        match self {
            Self::Present(present) => present.generation,
            Self::Absent(absent) => absent.generation,
        }
    }
}

impl ObservedNeedClaim {
    /// The member that does not go with the others, and what it must be.
    fn fault(&self) -> Option<(&'static str, &'static str)> {
        let gone = matches!(self.state, NeedClaimState::Deleting | NeedClaimState::Absent);
        let kept = self.relation != Relation::Current && !gone;
        match self.state {
            NeedClaimState::Failing if self.message.is_none() => Some(("message", "must say why it is failing")),
            NeedClaimState::Ready | NeedClaimState::Absent if self.message.is_some() => {
                Some(("message", "must be null where it is ready or absent"))
            }
            _ if self.internal.is_some() && self.state != NeedClaimState::Ready => {
                Some(("internal", "must be null unless it is ready"))
            }
            _ if self.external.is_some() && self.internal.is_none() => {
                Some(("external", "must be null where internal is"))
            }
            _ if self.held.is_some() != kept => {
                Some(("held", "must be set exactly where a present one is ahead or unlisted"))
            }
            _ => None,
        }
    }
}

impl ObservedNeedOffering {
    fn fault(&self) -> Option<(&'static str, &'static str)> {
        const ANSWER: &str = "must be set exactly where message is null";
        let answered = self.message.is_none();
        [
            ("type", self.r#type.is_some()),
            ("version", self.version.is_some()),
            ("features", self.features.is_some()),
            ("external", self.external.is_some()),
        ]
        .into_iter()
        .find(|(_, set)| *set != answered)
        .map(|(member, _)| (member, ANSWER))
    }
}

/// An item of a report whose members are held to one another.
pub(crate) struct Consistent<T>(fn(&T) -> Option<(&'static str, &'static str)>);

pub(crate) fn observed_need_claim() -> Consistent<ObservedNeedClaim> {
    Consistent(ObservedNeedClaim::fault)
}

pub(crate) fn observed_need_offering() -> Consistent<ObservedNeedOffering> {
    Consistent(ObservedNeedOffering::fault)
}

impl<T: crate::shape::Wire> Shape for Consistent<T> {
    type Value = T;

    fn read<'de, D: serde::Deserializer<'de>>(&self, source: D, reading: &Reading) -> Result<T, D::Error> {
        let read = of::<T>().read(source, reading)?;
        match (self.0)(&read) {
            Some((member, message)) => reading.member(member, || reading.refuse(message)),
            None => Ok(read),
        }
    }
}

/// What a call of a claim's provisioner is made for: what an agent keeps of the last one it had answered, and compares
/// with what it would ask now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedClaimBasis {
    /// The digest of the request, its `need` and `addresses`.
    pub request: String,
    pub attempt: u64,
    /// The `x` of the `controlPlaneSealingKey` its values are sealed to.
    pub sealing_key: String,
    /// The deployment of the offering's environment it is made to.
    pub offering_deployment_id: String,
}

/// How a present claim stands before the next answer, and whether its provisioner is called for one at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedClaimStanding {
    pub state: NeedClaimState,
    /// Now, whatever wait was left; `false` leaves a claim that is not `ready` to its wait.
    pub call: bool,
}

/// The rule of the README's §4.8 for a present claim. `last` is its state with what the last call was made for, or
/// `None` where nothing stands of one; `asked_again`, that its item was read at a higher generation since.
pub fn need_claim_standing(
    last: Option<(&NeedClaimState, &NeedClaimBasis)>,
    asked_again: bool,
    now: &NeedClaimBasis,
) -> NeedClaimStanding {
    const PENDING: NeedClaimStanding = NeedClaimStanding { state: NeedClaimState::Pending, call: true };
    let Some((state, basis)) = last else { return PENDING };
    let ready = *state == NeedClaimState::Ready;
    let another = basis.request != now.request || basis.attempt != now.attempt;
    // A claim that is not ready has no values sealed to the key before.
    if another || (ready && basis.sealing_key != now.sealing_key) || (!ready && asked_again) {
        return PENDING;
    }
    NeedClaimStanding { state: state.clone(), call: basis.offering_deployment_id != now.offering_deployment_id }
}
