// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-046: temporal evidence from the checked package's own nodes.
//!
//! The call is FSL's: [`EvidencePackage`] built from a [`BarePackage`]
//! (FSL FR-532) evaluates an [`EvidenceRequest`] and answers an
//! [`EvidenceResult`]. This module reads that result into an
//! [`EvidenceRecord`] and carries every refusal as FSL returned it: a
//! construction refusal ([`PackageMismatch`]) before any call, and a call
//! refusal ([`CallFailure`]) with its cause name unchanged. Nothing is
//! reinterpreted, renamed or merged, and the request and result are
//! in-memory values with no document and no contract identifier.

use filament_contract_model::{CheckedNodeId, NativeJoinBudget};
use filament_eval::CallFailure;
use fsl_eval::context::EvalContext;
use fsl_eval::temporal::evidence::{
    ActivationState, EvidencePackage, EvidenceRequest, EvidenceResult, Indeterminate, NonValue,
    PackageMismatch, SupportRef, TemporalEvidenceSettlement, Truth,
};
use fsl_package::BarePackage;

/// What an evidence result says of one temporal obligation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EvidenceRecord {
    /// Whether the obligation was activated.
    pub activation: ActivationState,
    /// The truth, absent when the obligation has none.
    pub truth: Option<Truth>,
    /// The settlement, absent when the obligation has none.
    pub settlement: Option<TemporalEvidenceSettlement>,
    /// Why there is no value: inactive, unknown, missing, refused.
    pub non_value: Option<NonValue>,
    /// What the evidence leaves indeterminate.
    pub indeterminate: Option<Indeterminate>,
    /// The observations and atoms that support the decision.
    pub support: Vec<SupportRef>,
}

impl From<&EvidenceResult> for EvidenceRecord {
    fn from(result: &EvidenceResult) -> Self {
        Self {
            activation: result.activation,
            truth: result.truth,
            settlement: result.settlement,
            non_value: result.non_value.clone(),
            indeterminate: result.indeterminate.clone(),
            support: result.support.clone(),
        }
    }
}

/// Why no record was produced.
#[derive(Debug)]
pub enum EvidenceRefusal {
    /// The package did not construct; no call was made and nothing was
    /// charged.
    Construction(PackageMismatch),
    /// FSL's call refusal, unchanged.
    Call(CallFailure),
}

/// The evidence package of `bare`, built from its nodes alone. `budget` is
/// the caller's one finite native-join allowance for the pass; capture
/// projections the bare package did not retain through FSL's storage owner.
///
/// # Errors
///
/// [`EvidenceRefusal::Construction`] with FSL's [`PackageMismatch`].
pub fn package<'p>(
    bare: &'p BarePackage<'p>,
    budget: &mut NativeJoinBudget,
) -> Result<EvidencePackage<'p>, EvidenceRefusal> {
    EvidencePackage::from_package(bare, budget).map_err(EvidenceRefusal::Construction)
}

/// Assess the temporal clause `clause` of `package` over `request`.
///
/// # Errors
///
/// [`EvidenceRefusal::Call`] with FSL's [`CallFailure`], charging nothing
/// for an admission refusal.
pub fn assess(
    package: &EvidencePackage<'_>,
    producer: &filament_observation::AdmittedStaticBundle,
    clause: &CheckedNodeId,
    request: &EvidenceRequest,
    context: &mut EvalContext<'_>,
) -> Result<EvidenceRecord, EvidenceRefusal> {
    package
        .evaluate_temporal_evidence(producer, clause, request, context)
        .map(|result| EvidenceRecord::from(result.result()))
        .map_err(EvidenceRefusal::Call)
}
