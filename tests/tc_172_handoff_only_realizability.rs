// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-172: `realizability` claims over a subject built from a checked-handoff
//! directory alone (FR-150, FSL FR-571).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_protocol::dispatch::BackendResult;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::protocol_analysis::{AnalysisOutcome, RealizabilityCounterexample};
use fsl_replay::{runtime_value_path_json, Cancel, CertificationPolicy, SettlementBasis, Truth};
use ix_trace_rs::trace;
use support::projection::{CANCELLED, PICK};
use support::realizability::{channel, settle, Realizability};

#[test]
#[trace("TC-172", "FR-150-AC-18")]
fn a_handoff_only_subject_proves_a_protocol_every_role_can_tell_apart() {
    // The fixture holds the compiled handoff and the snapshot built from its
    // domain documents; the subject is FSL's `protocol_subject` over them.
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
}

#[test]
#[trace("TC-172", "FR-150-AC-18")]
fn a_handoff_only_subject_refutes_an_incompatible_merge_with_the_witness_unchanged() {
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
        .expect("a realizability artifact")
        .realizability_outcome()
        .expect("a realizability outcome");
    let AnalysisOutcome::Refuted(RealizabilityCounterexample::IndistinguishableHistories {
        separating_witness,
        ..
    }) = found
    else {
        panic!("indistinguishable histories");
    };
    let carried = result.witness().expect("the carried separating witness");
    assert_eq!(carried.quantifier, separating_witness.quantifier);
    assert_eq!(
        carried.deciding_comparison,
        separating_witness.deciding_comparison
    );
    assert_eq!(carried.decision_path, separating_witness.decision_path);
    assert_eq!(
        format!("{:?}", carried.deciding_element),
        format!("{:?}", separating_witness.deciding_element)
    );
    assert_eq!(carried.index, separating_witness.index);
    assert_eq!(carried.trace_position, separating_witness.trace_position);
    // Protocol-family witnesses carry no comparison operands; assert this
    // explicitly because FSL's kernel values intentionally have no Eq API.
    assert!(carried.operands.is_none());
    assert!(separating_witness.operands.is_none());
    let mut path_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let bounds = support::limits::bounds_with_cancel(Cancel::new());
    let storage = support::limits::storage();
    let wire_limits = fsl_foundation::identity_text::WireLimits::new(&bounds, &storage);
    assert_eq!(
        runtime_value_path_json(&carried.value_path, Some(&mut path_admission), &wire_limits,)
            .expect("the carried path has a wire projection"),
        runtime_value_path_json(
            &separating_witness.value_path,
            Some(&mut path_admission),
            &wire_limits,
        )
        .expect("the artifact path has a wire projection")
    );
}
