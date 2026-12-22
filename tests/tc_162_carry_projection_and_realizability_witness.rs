// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-162: a backend's witness, counterexample or projected artifact carried
//! unchanged beside the source identities the disposition retains (FR-152).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_checked::model::capability::Capability;
use filament_contract_model::CheckedNodeId;
use filament_protocol::dispatch::{
    dispatch, dispatch_claims, ClaimDisposition, ClaimRequest, DispositionRefusal,
    ProtocolClaimKind, ProtocolOutcome,
};
use filament_protocol::disposition::{ClaimSettlement, FslReport};
use filament_semantic_value::value_path::ValuePathStep;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::{Cancel, CertificationPolicy, SettlementBasis, Truth};
use ix_trace_rs::trace;
use support::dynamic::Dynamic;
use support::realizability::refuted_record;
use support::standin::{always, request, serve, witness, witness_identity, Boundary, Sentinel};

const KIND: ProtocolClaimKind = ProtocolClaimKind::Realizability;

/// A decisive result carrying the record FSL's engine writes for a refuted
/// realizability result, and the witness that record holds.
fn decisive(_: &Dynamic, truth: Truth, basis: SettlementBasis) -> Sentinel {
    decisive_result(truth, basis)
}

fn decisive_result(truth: Truth, basis: SettlementBasis) -> Sentinel {
    let (record, witness) = refuted_record();
    let mut result = Sentinel::new("decisive", truth, basis);
    result.witness = Some(witness);
    result.record = Some(record);
    result
}

fn carried(
    dynamic: &Dynamic,
    kind: ProtocolClaimKind,
    result: Sentinel,
    output_admission: &mut OutputAdmission,
    cancel: &Cancel,
) {
    let expected_label = result.label;
    let expected_truth = result.truth;
    let expected_basis = result.basis;
    let expected_witness = result.witness.as_ref().map(witness_identity);
    let expected_record = result
        .record
        .as_ref()
        .map(|record| record.to_bytes().expect("the record has a wire projection"));
    let expected_artifact = result.artifact;
    let bounds = support::limits::bounds_with_cancel(cancel.clone());
    let mut context = support::limits::context_for(&bounds);
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "backend",
        &[kind.capability()],
        always(result),
    );
    let asked = request(dynamic, kind, &["Head"]);
    let outcome = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &asked,
        output_admission,
        CertificationPolicy::AdmitAny,
        &mut context,
    );
    let ProtocolOutcome::Settled(ClaimSettlement::Result {
        result: carried,
        premises,
    }) = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(carried.label, expected_label);
    assert_eq!(carried.truth, expected_truth);
    assert_eq!(carried.basis, expected_basis);
    assert_eq!(
        carried.witness.as_ref().map(witness_identity),
        expected_witness
    );
    assert_eq!(
        carried
            .record
            .as_ref()
            .map(|record| record.to_bytes().expect("the record has a wire projection")),
        expected_record
    );
    assert_eq!(carried.artifact, expected_artifact);
    assert!(carried.terminal.is_none());
    assert!(carried.inconclusive.is_none());
    assert!(!premises.request.sources.is_empty());
    assert_eq!(premises.request.sources, asked.sources);
}

#[test]
#[trace("TC-162", "FR-152-AC-1")]
fn a_decisive_witness_is_carried_with_the_retained_source_identities() {
    let dynamic = Dynamic::with("workflow", 3);
    // A realizability record is the refutation FSL's engine writes, so a
    // `decisive-witness` result is carried here as a projection result.
    let mut result = Sentinel::new(
        "decisive",
        Truth::Satisfied,
        SettlementBasis::DecisiveWitness,
    );
    result.witness = Some(refuted_record().1);
    carried(
        &dynamic,
        ProtocolClaimKind::LocalProjection,
        result,
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
}

#[test]
#[trace("TC-162", "FR-152-AC-2")]
fn a_decisive_counterexample_is_carried_with_the_retained_source_identities() {
    let dynamic = Dynamic::with("workflow", 3);
    carried(
        &dynamic,
        KIND,
        decisive(
            &dynamic,
            Truth::Violated,
            SettlementBasis::DecisiveCounterexample,
        ),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
}

#[test]
#[trace("TC-162", "FR-152-AC-3")]
fn a_non_minimal_witness_is_carried_with_every_step_in_order() {
    let dynamic = Dynamic::with("workflow", 3);
    let steps = || {
        vec![
            ValuePathStep::Field("a".to_owned()),
            ValuePathStep::Index(2),
            ValuePathStep::Index(0),
            ValuePathStep::Field("a".to_owned()),
            ValuePathStep::Index(2),
        ]
    };
    let expected_steps = steps();
    let mut result = Sentinel::new(
        "long",
        Truth::Violated,
        SettlementBasis::DecisiveCounterexample,
    );
    result.witness = Some(witness(&dynamic, steps()));
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "backend",
        &[Capability::LocalProjection],
        always(result),
    );
    let outcome = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &request(&dynamic, ProtocolClaimKind::LocalProjection, &["Head"]),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let ProtocolOutcome::Settled(ClaimSettlement::Result { result, .. }) = outcome else {
        panic!("{outcome:?}");
    };
    let record = result.witness.expect("the witness");
    assert_eq!(record.value_path.steps.len(), expected_steps.len());
    for (actual, expected) in record.value_path.steps.iter().zip(&expected_steps) {
        match (actual, expected) {
            (ValuePathStep::Field(actual), ValuePathStep::Field(expected)) => {
                assert_eq!(actual, expected);
            }
            (ValuePathStep::Index(actual), ValuePathStep::Index(expected)) => {
                assert_eq!(actual, expected);
            }
            (actual, expected) => panic!("path step changed: {actual:?} != {expected:?}"),
        }
    }
}

#[test]
#[trace("TC-162", "FR-152-AC-4")]
fn a_decisive_result_with_no_source_identity_is_refused_alone() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "backend",
        &[Capability::Realizability],
        Box::new(|_| {
            FslReport::Result(decisive_result(
                Truth::Violated,
                SettlementBasis::DecisiveCounterexample,
            ))
        }),
    );
    let declarations = dynamic.linked().declarations();
    let mut unbound = request(&dynamic, KIND, &["Head"]);
    unbound.sources.clear();
    let bound = request(&dynamic, KIND, &["Head"]);
    let together = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        declarations,
        &[],
        &[
            ClaimRequest::<&'static str, _, _>::Protocol(unbound),
            ClaimRequest::<&'static str, _, _>::Protocol(bound.clone()),
        ],
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let alone: Vec<ClaimDisposition<&str, _, _, _>> = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        declarations,
        &[],
        &[ClaimRequest::Protocol(bound)],
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert!(matches!(
        &together[0],
        ClaimDisposition::Protocol(ProtocolOutcome::Refused(
            DispositionRefusal::NoSourceIdentity
        ))
    ));
    assert_eq!(format!("{:?}", together[1]), format!("{:?}", alone[0]));
}

#[test]
#[trace("TC-162", "FR-152-AC-5")]
fn a_projected_local_artifact_is_carried_unchanged() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut result = Sentinel::new("projected", Truth::Satisfied, SettlementBasis::ClosedScope);
    result.artifact = Some("local-artifact-bytes");
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "backend",
        &[Capability::LocalProjection],
        always(result),
    );
    let outcome = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &request(&dynamic, ProtocolClaimKind::LocalProjection, &["Head"]),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let ProtocolOutcome::Settled(ClaimSettlement::Result {
        result: carried, ..
    }) = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(carried.label, "projected");
    assert_eq!(carried.truth, Truth::Satisfied);
    assert_eq!(carried.basis, SettlementBasis::ClosedScope);
    assert_eq!(carried.artifact, Some("local-artifact-bytes"));
    assert!(carried.witness.is_none());
    assert!(carried.record.is_none());
    assert!(carried.terminal.is_none());
    assert!(carried.inconclusive.is_none());
}

#[test]
#[trace("TC-162", "FR-152-AC-7")]
fn a_decisive_realizability_result_needs_a_positioned_witness_and_a_projection_does_not() {
    let dynamic = Dynamic::with("workflow", 3);
    let declarations = dynamic.linked().declarations();
    // Each carries the record FSL wrote, but no positioned witness.
    let mut recorded = Sentinel::new("bare", Truth::Satisfied, SettlementBasis::DecisiveWitness);
    recorded.record = Some(refuted_record().0);
    let mut unpositioned =
        Sentinel::new("bare", Truth::Satisfied, SettlementBasis::DecisiveWitness);
    unpositioned.record = Some(refuted_record().0);
    let mut record = witness(&dynamic, Vec::new());
    record.trace_position = None;
    unpositioned.witness = Some(record);
    for result in [recorded, unpositioned] {
        let mut boundary = Boundary::new();
        serve(
            &mut boundary,
            "backend",
            &[Capability::Realizability],
            always(result),
        );
        let outcome = dispatch(
            &mut boundary,
            declarations,
            &request(&dynamic, KIND, &["Head"]),
            &mut OutputAdmission::new(OutputAdmissionLimits {
                projected_nodes: 100_000,
            }),
            CertificationPolicy::AdmitAny,
            &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
        );
        assert!(matches!(
            outcome,
            ProtocolOutcome::Refused(DispositionRefusal::DecisiveWithoutWitness)
        ));
    }
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "backend",
        &[Capability::LocalProjection],
        always(Sentinel::new(
            "bare",
            Truth::Satisfied,
            SettlementBasis::DecisiveWitness,
        )),
    );
    let outcome = dispatch(
        &mut boundary,
        declarations,
        &request(&dynamic, ProtocolClaimKind::LocalProjection, &["Head"]),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let ProtocolOutcome::Settled(ClaimSettlement::Result { result, .. }) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(result.label, "bare");
    assert_eq!(result.truth, Truth::Satisfied);
    assert_eq!(result.basis, SettlementBasis::DecisiveWitness);
    assert!(result.witness.is_none());
    assert!(result.record.is_none());
    assert!(result.terminal.is_none());
    assert!(result.inconclusive.is_none());
    assert!(result.artifact.is_none());
}
