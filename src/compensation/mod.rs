// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure compensation assessment over exact linked and owner-issued facts.
//!
//! The subsystem is deliberately split by authority rather than by workflow
//! step: [`crate::compensation::activate`] owns obligation activation,
//! [`crate::compensation::algebra`] owns established
//! effects/registration/authored order/retry, and [`crate::compensation::purity`]
//! constructs the capability-free witness required by every operation. The
//! retained [`crate::compensation::recovery`] kernel exposes output vocabulary and crate-private
//! test seams; production recovery returns with the checked-package evaluation
//! (FR-045). This facade neither runs a business operation nor infers one fact
//! from another.

#![deny(clippy::wildcard_enum_match_arm)]

/// Trigger, capture, and anchor activation.
pub mod activate;
/// Replay-idempotent registration, causal commit ordering, and finite retry.
pub mod algebra;
/// Constructor-checked capability boundary for assessment purity.
pub mod purity;
/// Recovery output vocabulary and crate-private legacy assessment seam.
pub mod recovery;

use activate::{Activation, Record as ActivationRecord};
use algebra::{
    AttemptAdmission, AttemptFact, CompensationEffectFact, OrderingAssessment, OrderingViolation,
    Registration,
};
use purity::PureAssessment;
use recovery::Decision as RecoveryDecision;

/// Immutable composition maxima.
pub const OWNER_MAX: Limits = Limits {
    max_attempts: 10_000,
    max_effects: 10_000,
    max_retry_outcomes: 10_000,
    max_recovery_decisions: 10_000,
};

/// Caller-lowerable ceilings for one composed compensation snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Retained admitted attempts.
    pub max_attempts: usize,
    /// Retained established compensation effects.
    pub max_effects: usize,
    /// Retained retry outcomes, including refusals.
    pub max_retry_outcomes: usize,
    /// Independently retained recovery-relation decisions.
    pub max_recovery_decisions: usize,
}

impl Limits {
    /// Immutable owner maxima.
    #[must_use]
    pub const fn owner_max() -> Self {
        OWNER_MAX
    }

    /// Clamp caller ceilings to owner maxima.
    #[must_use]
    pub const fn effective(self) -> Self {
        Self {
            max_attempts: min(self.max_attempts, OWNER_MAX.max_attempts),
            max_effects: min(self.max_effects, OWNER_MAX.max_effects),
            max_retry_outcomes: min(self.max_retry_outcomes, OWNER_MAX.max_retry_outcomes),
            max_recovery_decisions: min(
                self.max_recovery_decisions,
                OWNER_MAX.max_recovery_decisions,
            ),
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        OWNER_MAX
    }
}

const fn min(left: usize, right: usize) -> usize {
    if left < right {
        left
    } else {
        right
    }
}

/// One already-assessed atomic fact set offered to the aggregate boundary.
#[derive(Clone, Copy, Debug)]
pub struct Parts<'a> {
    /// Reported activation, or explicit absence before any activation report.
    pub activation: Option<&'a ActivationRecord>,
    /// Registration created from the paired established effect.
    pub registration: Option<&'a Registration>,
    /// Authored causal-order assessment, required for an active registration.
    pub ordering: Option<&'a OrderingAssessment>,
    /// Exact attempts retained independently from effects.
    pub attempts: &'a [AttemptFact],
    /// Exact established effects and their effect-only dispositions.
    pub effects: &'a [CompensationEffectFact],
    /// Every retry admission/refusal retained independently.
    pub retry_outcomes: &'a [AttemptAdmission],
    /// Independent full, partial, or other owner relation decisions.
    pub recoveries: &'a [RecoveryDecision],
}

/// Why an aggregate compensation assessment cannot report availability.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum UnavailableCause {
    /// No activation fact was reported at all.
    ActivationAbsent,
    /// The reported activation state could not be determined.
    ActivationUnknown,
    /// The activation state requires a registration, but none was established.
    RegistrationAbsent,
    /// The activation state requires an ordering assessment, but none was authored.
    OrderingAbsent,
    /// The authored ordering assessment did not cover every required fact.
    OrderingIncomplete,
    /// The authored causal order violates the required ordering.
    OrderingViolation(OrderingViolation),
    /// The activation state requires a retry bound, but none was declared.
    RetryBoundAbsent,
    /// A retained retry outcome does not name this registration.
    RetryRegistrationMismatch,
    /// The declared retry bound was exceeded.
    RetryBoundExceeded,
    /// The caller-owned retry resource budget was exhausted.
    RetryResourceExceeded,
    /// The activation state requires a recovery decision, but none was reported.
    RecoveryAbsent,
    /// A recovery decision was requested but has not yet been reported.
    RecoveryPending,
    /// The reported recovery decision did not cover every required fact.
    RecoveryIncomplete,
    /// Atomic facts are present that this activation state does not admit.
    InactiveFactsPresent,
}

/// Availability of the complete composed assessment, not recovery truth.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Availability {
    /// Every atomic requirement needed for this activation state returned a fact.
    Available,
    /// At least one atomic requirement was absent, incomplete, or refused.
    Unavailable(Vec<UnavailableCause>),
}

/// Immutable aggregate retaining every atomic fact side by side.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    /// Exact activation fact, if one was reported.
    pub activation: Option<ActivationRecord>,
    /// Exact registration, if one was established.
    pub registration: Option<Registration>,
    /// Independent authored-order assessment.
    pub ordering: Option<OrderingAssessment>,
    /// Exact attempts, never collapsed into their effects.
    pub attempts: Vec<AttemptFact>,
    /// Exact established effects, never collapsed into their attempts.
    pub effects: Vec<CompensationEffectFact>,
    /// Exact retry results, including typed refusals.
    pub retry_outcomes: Vec<AttemptAdmission>,
    /// Independent recovery-relation decisions.
    pub recoveries: Vec<RecoveryDecision>,
    /// Aggregate availability derived only from the retained atomic outcomes.
    pub availability: Availability,
}

/// Composition population refused before any clone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResourceRefusal {
    resource: Resource,
    observed: usize,
    limit: usize,
}

impl ResourceRefusal {
    /// Refused population.
    #[must_use]
    pub const fn resource(self) -> Resource {
        self.resource
    }

    /// Candidate population size.
    #[must_use]
    pub const fn observed(self) -> usize {
        self.observed
    }

    /// Effective inclusive ceiling.
    #[must_use]
    pub const fn limit(self) -> usize {
        self.limit
    }
}

impl core::fmt::Display for ResourceRefusal {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            formatter,
            "compensation {:?} population {} exceeds effective limit {}",
            self.resource, self.observed, self.limit
        )
    }
}

impl std::error::Error for ResourceRefusal {}

/// Bounded aggregate population.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Resource {
    /// The retained attempt facts.
    Attempts,
    /// The retained established effect facts.
    Effects,
    /// The retained retry admission/refusal outcomes.
    RetryOutcomes,
    /// The retained recovery-relation decisions.
    RecoveryDecisions,
}

/// Compose a complete snapshot without reinterpreting any atomic fact.
pub fn compose(
    _pure: PureAssessment,
    parts: Parts<'_>,
    limits: Limits,
) -> Result<Snapshot, ResourceRefusal> {
    let limits = limits.effective();
    precheck(
        Resource::Attempts,
        parts.attempts.len(),
        limits.max_attempts,
    )?;
    precheck(Resource::Effects, parts.effects.len(), limits.max_effects)?;
    precheck(
        Resource::RetryOutcomes,
        parts.retry_outcomes.len(),
        limits.max_retry_outcomes,
    )?;
    precheck(
        Resource::RecoveryDecisions,
        parts.recoveries.len(),
        limits.max_recovery_decisions,
    )?;
    let availability = Availability::from_parts(parts);
    Ok(Snapshot {
        activation: parts.activation.cloned(),
        registration: parts.registration.cloned(),
        ordering: parts.ordering.cloned(),
        attempts: parts.attempts.to_vec(),
        effects: parts.effects.to_vec(),
        retry_outcomes: parts.retry_outcomes.to_vec(),
        recoveries: parts.recoveries.to_vec(),
        availability,
    })
}

impl Availability {
    fn from_parts(parts: Parts<'_>) -> Self {
        let Some(activation) = parts.activation else {
            return Self::Unavailable(vec![UnavailableCause::ActivationAbsent]);
        };
        match activation.activation {
            Activation::Inactive => {
                if parts.registration.is_none()
                    && parts.ordering.is_none()
                    && parts.attempts.is_empty()
                    && parts.retry_outcomes.is_empty()
                    && parts.recoveries.is_empty()
                {
                    Self::Available
                } else {
                    Self::Unavailable(vec![UnavailableCause::InactiveFactsPresent])
                }
            }
            Activation::ActivationUnknown => {
                Self::Unavailable(vec![UnavailableCause::ActivationUnknown])
            }
            Activation::Triggered => {
                let mut causes = Vec::new();
                if parts.registration.is_none() {
                    causes.push(UnavailableCause::RegistrationAbsent);
                }
                match parts.ordering {
                    None => causes.push(UnavailableCause::OrderingAbsent),
                    Some(ordering) => {
                        if !ordering.complete() {
                            causes.push(UnavailableCause::OrderingIncomplete);
                        }
                        causes.extend(
                            ordering
                                .violations()
                                .iter()
                                .copied()
                                .map(UnavailableCause::OrderingViolation),
                        );
                    }
                }
                causes.extend(
                    parts
                        .retry_outcomes
                        .iter()
                        .filter_map(|outcome| match outcome {
                            AttemptAdmission::Admitted { .. } => None,
                            AttemptAdmission::RetryBoundAbsent { .. } => {
                                Some(UnavailableCause::RetryBoundAbsent)
                            }
                            AttemptAdmission::RegistrationMismatch { .. } => {
                                Some(UnavailableCause::RetryRegistrationMismatch)
                            }
                            AttemptAdmission::RetryBoundExceeded { .. } => {
                                Some(UnavailableCause::RetryBoundExceeded)
                            }
                            AttemptAdmission::ResourceLimitExceeded { .. } => {
                                Some(UnavailableCause::RetryResourceExceeded)
                            }
                        }),
                );
                if parts.recoveries.is_empty() {
                    causes.push(UnavailableCause::RecoveryAbsent);
                }
                causes.extend(
                    parts
                        .recoveries
                        .iter()
                        .filter_map(|decision| match decision {
                            RecoveryDecision::Satisfied(_) | RecoveryDecision::NotSatisfied(_) => {
                                None
                            }
                            RecoveryDecision::Pending(_) => Some(UnavailableCause::RecoveryPending),
                            RecoveryDecision::Incomplete(_) => {
                                Some(UnavailableCause::RecoveryIncomplete)
                            }
                        }),
                );
                if causes.is_empty() {
                    Self::Available
                } else {
                    Self::Unavailable(causes)
                }
            }
        }
    }
}

fn precheck(resource: Resource, observed: usize, limit: usize) -> Result<(), ResourceRefusal> {
    if observed > limit {
        Err(ResourceRefusal {
            resource,
            observed,
            limit,
        })
    } else {
        Ok(())
    }
}
