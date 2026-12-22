// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-166: `realizability` claims dispatched to FSL's real `protocol-analysis`
//! engine, with no stand-in (FR-150, TL-387 AC1).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_protocol::dispatch::BackendResult;
use fsl_analyze::protocol_analysis::ProtocolAnalysisArtifact;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::protocol_analysis::{AnalysisOutcome, RealizabilityCounterexample};
use fsl_replay::Cancel;
use fsl_replay::{CertificationPolicy, SeparatingWitnessRecord, SettlementBasis, Truth};
use ix_trace_rs::trace;
use support::projection::{CANCELLED, PICK};
use support::realizability::{channel, settle, Realizability};

fn assert_witness_preserved(actual: &SeparatingWitnessRecord, expected: &SeparatingWitnessRecord) {
    assert!(actual.quantifier.is_none() && expected.quantifier.is_none());
    assert!(actual.deciding_comparison.is_none() && expected.deciding_comparison.is_none());
    assert!(actual.operands.is_none() && expected.operands.is_none());
    assert!(actual.decision_path.is_none() && expected.decision_path.is_none());
    let owner = support::limits::Owner::new(Cancel::new());
    assert!(actual
        .deciding_element
        .same_as(
            &expected.deciding_element,
            &fsl_foundation::identity_text::WireLimits::new(owner.bounds(), owner.storage()),
        )
        .expect("deciding elements compare under the owner"));
    assert!(actual.index.is_none() && expected.index.is_none());
    assert_eq!(
        actual.value_path.observation,
        expected.value_path.observation
    );
    assert_eq!(actual.value_path.subject, expected.value_path.subject);
    assert!(actual.value_path.steps.is_empty() && expected.value_path.steps.is_empty());
    assert_eq!(actual.trace_position, expected.trace_position);
}

#[test]
#[trace("TC-166", "FR-150-AC-16")]
fn a_realizable_protocol_is_proved_by_the_real_engine_and_carried_satisfied() {
    let result = settle(
        &Realizability::worked(PICK, CANCELLED),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(result.truth(), Truth::Satisfied);
    assert_eq!(result.basis(), SettlementBasis::ClosedScope);
    assert!(result.witness().is_none());
    let found = result
        .artifact()
        .and_then(ProtocolAnalysisArtifact::realizability_outcome)
        .expect("a realizability result");
    assert!(matches!(found, AnalysisOutcome::Proved(_)));
}

#[test]
#[trace("TC-166", "FR-150-AC-17")]
fn an_unrealizable_protocol_carries_the_engines_record_and_witness_unchanged() {
    let result = settle(
        &Realizability::worked(PICK, ""),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(result.truth(), Truth::Violated);
    assert_eq!(result.basis(), SettlementBasis::DecisiveCounterexample);
    let found = result
        .artifact()
        .and_then(ProtocolAnalysisArtifact::realizability_outcome)
        .expect("a realizability result");
    let AnalysisOutcome::Refuted(RealizabilityCounterexample::IndistinguishableHistories {
        separating_witness,
        ..
    }) = found
    else {
        panic!("indistinguishable histories");
    };
    assert_witness_preserved(
        result.witness().expect("the result carries a witness"),
        separating_witness,
    );
}

#[test]
#[trace("TC-166", "FR-150-AC-17")]
fn an_incompatible_merge_is_refuted_by_the_real_engine_and_its_witness_carried_unchanged() {
    // The uninformed `Warehouse` must send a different message in each
    // branch of `Seller`'s choice: the branches cannot merge for it.
    let extra = channel("Ready", "Warehouse", "Seller", "PickMsg");
    let ship = "send R1 via Ready as (r1: PickMsg) { true };\n\
        receive R1r via Ready of R1 as (s1: PickMsg) { true };";
    let cancel = "send R2 via Ready as (r2: PickMsg) { true };\n\
        receive R2r via Ready of R2 as (s2: PickMsg) { true };";
    let result = settle(
        &Realizability::worked_with(&extra, ship, cancel),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(result.truth(), Truth::Violated);
    assert_eq!(result.basis(), SettlementBasis::DecisiveCounterexample);
    let found = result
        .artifact()
        .and_then(ProtocolAnalysisArtifact::realizability_outcome)
        .expect("a realizability result");
    let AnalysisOutcome::Refuted(RealizabilityCounterexample::IndistinguishableHistories {
        action_a,
        action_b,
        separating_witness,
        ..
    }) = found
    else {
        panic!("indistinguishable histories");
    };
    assert_ne!(action_a, action_b, "the branches need different actions");
    assert_witness_preserved(
        result.witness().expect("the result carries a witness"),
        separating_witness,
    );
}

#[test]
#[trace("TC-164", "FR-150-AC-19")]
fn a_request_of_another_kind_than_the_claim_is_refused_with_fsls_inapplicable_kind() {
    use filament_protocol::dispatch::{
        dispatch, Binding, ProtocolClaimKind, ProtocolOutcome, ProviderBoundary,
    };
    use filament_protocol::disposition::{ClaimSettlement, Disposition};
    use filament_protocol::engine::{engine_descriptor, EngineRequest, EngineResult, FslEngine};
    use fsl_route::ProviderOrigin;
    use support::projection::{claim_of, Asked};

    let fixture = Realizability::worked(PICK, CANCELLED);
    let mut boundary: ProviderBoundary<'_, Asked, EngineResult> = ProviderBoundary::new();
    // The claim projects; the supplied request is a realizability request.
    let engine = FslEngine::new(fixture.package(), |_: &Binding<()>| {
        EngineRequest::Realizability(Box::new(fixture.request()))
    })
    .expect("FSL's linked engines register");
    boundary
        .register(
            engine_descriptor(ProviderOrigin::Linked).expect("FSL's own descriptor"),
            engine,
        )
        .expect("the registration is accepted");
    let asked = claim_of(
        ProtocolClaimKind::LocalProjection,
        fixture.linked(),
        fixture.clause(),
        |form, name| fixture.named(form, name),
    );
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 });
    let owner = support::limits::Owner::new(Cancel::new());
    let mut context = owner.context();
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Refused(refused))) =
        dispatch(
            &mut boundary,
            fixture.linked().declarations(),
            &asked,
            &mut output_admission,
            CertificationPolicy::AdmitAny,
            &mut context,
        )
    else {
        panic!("a refusal");
    };
    assert_eq!(
        refused.code,
        filament_semantic_value::catalog::CatalogCode::new(
            "invalid_capability",
            "inapplicable-kind"
        )
    );
}
