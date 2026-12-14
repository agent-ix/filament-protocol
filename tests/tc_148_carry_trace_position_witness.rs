// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-148: a decisive `realizability` result carries the trace-position witness
//! its `native-run-result/2` protocol-analysis record holds, byte for byte;
//! any other basis carries none; a backend that writes no record settles
//! `unsupported` (FR-302).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_checked::model::capability::Capability;
use filament_exact::{Integer, Value};
use filament_protocol::dispatch::{
    BackendResult, DispositionRefusal, ProtocolClaimKind, ProtocolOutcome, WITNESS_RESULT_CONTRACT,
    dispatch, result_contract,
};
use filament_protocol::disposition::{ClaimSettlement, Disposition, Warning};
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::{
    Cancel, CertificationPolicy, DecidingElement, SeparatingWitnessRecord, SettlementBasis, Truth,
    runtime_value_path_json,
};
use ix_trace_rs::trace;
use support::dynamic::Dynamic;
use support::projection::{CANCELLED, PICK};
use support::realizability::{Realizability, refuted_record, settle};
use support::standin::{Boundary, Sentinel, always, request, serve};

const KIND: ProtocolClaimKind = ProtocolClaimKind::Realizability;

fn assert_same_witness(actual: &SeparatingWitnessRecord, expected: &SeparatingWitnessRecord) {
    assert_eq!(actual.quantifier, expected.quantifier);
    assert_eq!(actual.deciding_comparison, expected.deciding_comparison);
    assert_eq!(actual.decision_path, expected.decision_path);
    assert_eq!(actual.deciding_element, expected.deciding_element);
    assert_eq!(actual.index, expected.index);
    assert_eq!(actual.trace_position, expected.trace_position);
    assert!(actual.operands.is_none());
    assert!(expected.operands.is_none());
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        work_units: 100_000,
        output_bytes: 1_000_000,
    });
    assert_eq!(
        runtime_value_path_json(&actual.value_path, Some(&mut admission))
            .expect("the actual witness path has a wire projection"),
        runtime_value_path_json(&expected.value_path, Some(&mut admission))
            .expect("the expected witness path has a wire projection")
    );
}

fn dispatched(
    result: Sentinel,
    output_admission: &mut OutputAdmission,
    certification: CertificationPolicy,
    cancel: &Cancel,
) -> ProtocolOutcome<Sentinel, support::standin::Bind> {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "backend",
        &[Capability::Realizability],
        always(result),
    );
    dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &request(&dynamic, KIND, &["Head"]),
        output_admission,
        certification,
        cancel,
    )
}

/// A decisive stand-in result with FSL's record and `witness` in its place.
fn decisive(
    basis: SettlementBasis,
    witness: Option<fsl_replay::SeparatingWitnessRecord>,
) -> Sentinel {
    let (record, _) = refuted_record();
    let mut result = Sentinel::new("decisive", Truth::Violated, basis);
    result.record = Some(record);
    result.witness = witness;
    result
}

#[test]
#[trace("TC-148", "FR-302-AC-1")]
fn a_decisive_result_carries_exactly_the_witness_its_record_holds() {
    let fixture = Realizability::worked(PICK, "");
    let result = settle(
        &fixture,
        &mut OutputAdmission::new(OutputAdmissionLimits {
            work_units: 100_000,
            output_bytes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    let record = result
        .run_record()
        .expect("a realizability result has its record");
    let witness = result
        .witness()
        .expect("a decisive result carries a witness");
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        work_units: 100_000,
        output_bytes: 1_000_000,
    });
    assert!(
        record
            .witness_is(witness, &mut output_admission)
            .expect("witness comparison")
    );
    assert_eq!(
        record.trace_position().map(|position| position.to_string()),
        witness
            .trace_position
            .as_ref()
            .map(|held| held.as_str().to_owned())
    );
    // The protocol family has no quantifier and assigns no index.
    assert!(witness.quantifier.is_none() && witness.index.is_none());
    assert!(record.deciding_node().is_some());
    // A stand-in agreeing with the record carries the same witness.
    let (_, held) = refuted_record();
    let outcome = dispatched(
        decisive(SettlementBasis::DecisiveCounterexample, Some(held.clone())),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            work_units: 100_000,
            output_bytes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    let ProtocolOutcome::Settled(ClaimSettlement::Result { result, .. }) = outcome else {
        panic!("{outcome:?}");
    };
    assert_same_witness(
        result.witness.as_ref().expect("the dispatched witness"),
        &held,
    );
}

#[test]
#[trace("TC-148", "FR-302-AC-2")]
fn a_basis_that_is_not_decisive_carries_no_witness() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let result = settle(
        &fixture,
        &mut OutputAdmission::new(OutputAdmissionLimits {
            work_units: 100_000,
            output_bytes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(result.basis(), SettlementBasis::ClosedScope);
    assert!(result.witness().is_none());
    assert!(
        !result
            .run_record()
            .expect("a realizability result has its record")
            .has_witness()
    );
    for basis in [
        SettlementBasis::ClosedScope,
        SettlementBasis::Unsettled,
        SettlementBasis::Unavailable,
    ] {
        let (_, held) = refuted_record();
        let mut stray = decisive(basis, Some(held));
        stray.truth = Truth::Satisfied;
        let outcome = dispatched(
            stray,
            &mut OutputAdmission::new(OutputAdmissionLimits {
                work_units: 100_000,
                output_bytes: 1_000_000,
            }),
            CertificationPolicy::AdmitAny,
            &Cancel::new(),
        );
        assert!(
            matches!(
                outcome,
                ProtocolOutcome::Refused(DispositionRefusal::WitnessWithoutDecisiveBasis)
            ),
            "{basis:?}: {outcome:?}"
        );
    }
    // A decisive basis without its witness refuses the result.
    let outcome = dispatched(
        decisive(SettlementBasis::DecisiveCounterexample, None),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            work_units: 100_000,
            output_bytes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert!(matches!(
        outcome,
        ProtocolOutcome::Refused(DispositionRefusal::DecisiveWithoutWitness)
    ));
}

#[test]
#[trace("TC-148", "FR-302-AC-3")]
fn a_witness_that_is_not_the_records_is_refused_not_repaired() {
    let (_, held) = refuted_record();
    let mut changed = Vec::new();
    let mut position = held.clone();
    position.trace_position = Some(fsl_replay::TracePosition::new("99".to_owned()));
    changed.push(position);
    let mut element = held.clone();
    element.deciding_element = DecidingElement::Value(Value::Integer(Integer::from(1_i64)));
    changed.push(element);
    let mut display = held.clone();
    display.index = Some(0);
    changed.push(display);
    let mut quantified = held.clone();
    quantified.quantifier = Some(
        filament_semantic_value::provenance::OccurrenceKey::generated(
            Dynamic::with("workflow", 3).key(Dynamic::with("workflow", 3).clause()),
        ),
    );
    changed.push(quantified);
    for witness in changed {
        let outcome = dispatched(
            decisive(SettlementBasis::DecisiveCounterexample, Some(witness)),
            &mut OutputAdmission::new(OutputAdmissionLimits {
                work_units: 100_000,
                output_bytes: 1_000_000,
            }),
            CertificationPolicy::AdmitAny,
            &Cancel::new(),
        );
        assert!(matches!(
            outcome,
            ProtocolOutcome::Refused(DispositionRefusal::WitnessNotTheRecords)
        ));
    }
}

#[test]
#[trace("TC-148", "FR-302-AC-4")]
fn a_backend_that_writes_no_record_settles_unsupported_with_a_warning() {
    let (_, held) = refuted_record();
    let mut bare = decisive(SettlementBasis::DecisiveCounterexample, Some(held));
    bare.record = None;
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(found))) =
        dispatched(
            bare,
            &mut OutputAdmission::new(OutputAdmissionLimits {
                work_units: 100_000,
                output_bytes: 1_000_000,
            }),
            CertificationPolicy::AdmitAny,
            &Cancel::new(),
        )
    else {
        panic!("settles unsupported");
    };
    assert!(
        matches!(
            found.warnings.as_slice(),
            [Warning::NoRunRecord {
                kind: Capability::Realizability,
                ..
            }]
        ),
        "{:?}",
        found.warnings
    );
    // FSL's own engine writes the record, so its refutation is carried
    // (FR-150-AC-17).
    let fixture = Realizability::worked(PICK, "");
    assert!(
        settle(
            &fixture,
            &mut OutputAdmission::new(OutputAdmissionLimits {
                work_units: 100_000,
                output_bytes: 1_000_000
            }),
            CertificationPolicy::AdmitAny,
            &Cancel::new()
        )
        .witness()
        .is_some()
    );
}

#[test]
#[trace("TC-148", "FR-302-AC-5")]
fn a_witness_bearing_result_is_produced_under_the_draft_two_contract() {
    assert_eq!(
        WITNESS_RESULT_CONTRACT,
        "filament.protocol.result/v1-draft.2"
    );
    let fixture = Realizability::worked(PICK, "");
    let result = settle(
        &fixture,
        &mut OutputAdmission::new(OutputAdmissionLimits {
            work_units: 100_000,
            output_bytes: 1_000_000,
        }),
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(result_contract(&result), Some(WITNESS_RESULT_CONTRACT));
    let mut recordless = Sentinel::new("none", Truth::Satisfied, SettlementBasis::ClosedScope);
    recordless.record = None;
    assert_eq!(result_contract(&recordless), None);
}
