// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-163: projection and realizability claims settled `unsupported` while no
//! FSL backend serves the kind (FR-153).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod standin;
}

use filament_checked::model::capability::Capability;
use filament_contract_model::CheckedNodeId;
use filament_protocol::closure::AssessmentExecution;
use filament_protocol::dispatch::{
    dispatch, dispatch_claims, ClaimDisposition, ClaimRequest, ProtocolClaimKind, ProtocolOutcome,
};
use filament_protocol::disposition::{ClaimSettlement, Disposition, UnsupportedCause, Warning};
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::{Cancel, CertificationPolicy, SettlementBasis, Truth};
use ix_trace_rs::trace;
use support::dynamic::Dynamic;
use support::standin::{always, id, request, serve, Boundary, Sentinel};

const PROJECTION: ProtocolClaimKind = ProtocolClaimKind::LocalProjection;
const REALIZABILITY: ProtocolClaimKind = ProtocolClaimKind::Realizability;

fn unsupported<B>(
    outcome: &ProtocolOutcome<Sentinel, B>,
) -> &filament_protocol::disposition::UnsupportedDisposition<B>
where
    B: std::fmt::Debug,
{
    match outcome {
        ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(
            disposition,
        ))) => disposition,
        other => panic!("not unsupported: {other:?}"),
    }
}

#[test]
#[trace("TC-163", "FR-153-AC-1")]
fn an_empty_registry_settles_both_claims_unsupported_and_leaves_global_conformance() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    let declarations = dynamic.linked().declarations();
    let global = || ClaimRequest::GlobalConformance("conformant");
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let cancel = Cancel::new();
    let owner = support::limits::Owner::new(cancel.clone());
    let mut context = owner.context();
    let settled = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        declarations,
        &[],
        &[
            ClaimRequest::Protocol(request(&dynamic, PROJECTION, &["Head"])),
            ClaimRequest::Protocol(request(&dynamic, REALIZABILITY, &["Head"])),
            global(),
        ],
        &mut admission,
        CertificationPolicy::AdmitAny,
        &mut context,
    );
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let owner = support::limits::Owner::new(cancel.clone());
    let mut context = owner.context();
    let alone = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        declarations,
        &[],
        &[global()],
        &mut admission,
        CertificationPolicy::AdmitAny,
        &mut context,
    );
    for claim in settled.iter().take(2) {
        let ClaimDisposition::Protocol(outcome) = claim else {
            panic!("expected protocol outcome: {claim:?}");
        };
        let disposition = unsupported(outcome);
        assert_eq!(disposition.execution(), AssessmentExecution::Unsupported);
        assert_eq!(disposition.cause, UnsupportedCause::requested_capability());
    }
    assert!(matches!(
        (&settled[2], &alone[0]),
        (
            ClaimDisposition::GlobalConformance("conformant"),
            ClaimDisposition::GlobalConformance("conformant"),
        )
    ));
}

#[test]
#[trace("TC-163", "FR-153-AC-2")]
fn an_unsupported_disposition_holds_truth_and_basis_unavailable() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    for kind in [PROJECTION, REALIZABILITY] {
        let owner = support::limits::Owner::new(Cancel::new());
        let mut context = owner.context();
        let outcome = dispatch(
            &mut boundary,
            dynamic.linked().declarations(),
            &request(&dynamic, kind, &["Head"]),
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut context,
        );
        assert_eq!(outcome.truth(), Truth::Unavailable);
        let disposition = unsupported(&outcome);
        assert_eq!(disposition.truth(), Truth::Unavailable);
        assert_eq!(disposition.basis(), SettlementBasis::Unavailable);
    }
}

#[test]
#[trace("TC-163", "FR-153-AC-3")]
fn a_conformant_global_result_yields_no_projection_or_realizability_result() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let cancel = Cancel::new();
    let owner = support::limits::Owner::new(cancel.clone());
    let mut context = owner.context();
    let settled = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        dynamic.linked().declarations(),
        &[],
        &[
            ClaimRequest::GlobalConformance("conformant"),
            ClaimRequest::Protocol(request(&dynamic, PROJECTION, &["Head"])),
            ClaimRequest::Protocol(request(&dynamic, REALIZABILITY, &["Head"])),
        ],
        &mut admission,
        CertificationPolicy::AdmitAny,
        &mut context,
    );
    for disposition in &settled[1..] {
        let ClaimDisposition::Protocol(outcome) = disposition else {
            panic!("expected protocol outcome: {disposition:?}");
        };
        assert!(!matches!(
            outcome,
            ProtocolOutcome::Settled(ClaimSettlement::Result { .. })
        ));
        assert!(!matches!(
            outcome.truth(),
            Truth::Satisfied | Truth::Violated
        ));
    }
}

#[test]
#[trace("TC-163", "FR-153-AC-4")]
fn the_dispositions_are_results_whose_warnings_name_the_kind_and_the_named_backend() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "refiner",
        &[Capability::Refinement],
        always(Sentinel::new(
            "x",
            Truth::Satisfied,
            SettlementBasis::ClosedScope,
        )),
    );
    let declarations = dynamic.linked().declarations();
    for (kind, capability) in [
        (PROJECTION, Capability::LocalProjection),
        (REALIZABILITY, Capability::Realizability),
    ] {
        let owner = support::limits::Owner::new(Cancel::new());
        let mut context = owner.context();
        let outcome = dispatch(
            &mut boundary,
            declarations,
            &request(&dynamic, kind, &["Head"]),
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut context,
        );
        let plain = unsupported(&outcome);
        assert_eq!(
            plain.warnings,
            [Warning::UnservedCapability {
                kind: capability,
                backend: None
            }]
        );
        let mut named = request(&dynamic, kind, &["Head"]);
        named.backend = Some(id("refiner"));
        let owner = support::limits::Owner::new(Cancel::new());
        let mut context = owner.context();
        let outcome = dispatch(
            &mut boundary,
            declarations,
            &named,
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut context,
        );
        let named = unsupported(&outcome);
        assert_eq!(
            named.warnings,
            [Warning::UnservedCapability {
                kind: capability,
                backend: Some(id("refiner"))
            }]
        );
    }
}

#[test]
#[trace("TC-163", "FR-153-AC-5")]
fn a_backend_serving_only_refinement_is_sent_neither_claim() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    let calls = serve(
        &mut boundary,
        "refiner",
        &[Capability::Refinement],
        always(Sentinel::new(
            "x",
            Truth::Satisfied,
            SettlementBasis::ClosedScope,
        )),
    );
    for kind in [PROJECTION, REALIZABILITY] {
        let owner = support::limits::Owner::new(Cancel::new());
        let mut context = owner.context();
        let outcome = dispatch(
            &mut boundary,
            dynamic.linked().declarations(),
            &request(&dynamic, kind, &["Head"]),
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut context,
        );
        unsupported(&outcome);
    }
    assert_eq!(calls.len(), 0);
}

#[test]
#[trace("TC-163", "FR-153-AC-6")]
fn a_later_registered_backend_takes_over_the_identical_request() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    let declarations = dynamic.linked().declarations();
    let requests = [
        request(&dynamic, PROJECTION, &["Head"]),
        request(&dynamic, REALIZABILITY, &["Head"]),
    ];
    let before = requests.clone().map(|r| {
        let owner = support::limits::Owner::new(Cancel::new());
        let mut context = owner.context();
        dispatch(
            &mut boundary,
            declarations,
            &r,
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut context,
        )
    });
    serve(
        &mut boundary,
        "projector",
        &[Capability::LocalProjection],
        always(Sentinel::new(
            "projected",
            Truth::Satisfied,
            SettlementBasis::ClosedScope,
        )),
    );
    let after = requests.clone().map(|r| {
        let owner = support::limits::Owner::new(Cancel::new());
        let mut context = owner.context();
        dispatch(
            &mut boundary,
            declarations,
            &r,
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut context,
        )
    });
    assert!(matches!(
        before[0],
        ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(_)))
    ));
    let ProtocolOutcome::Settled(ClaimSettlement::Result {
        result: carried, ..
    }) = &after[0]
    else {
        panic!("{:?}", after[0]);
    };
    assert_eq!(carried.label, "projected");
    assert_eq!(carried.truth, Truth::Satisfied);
    assert_eq!(carried.basis, SettlementBasis::ClosedScope);
    assert!(carried.witness.is_none());
    assert!(carried.record.is_none());
    assert!(carried.terminal.is_none());
    assert!(carried.inconclusive.is_none());
    assert!(carried.artifact.is_none());
    let (
        ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(after))),
        ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(before))),
    ) = (&after[1], &before[1])
    else {
        panic!("the unserved realizability disposition is unchanged");
    };
    assert_eq!(after.cause, before.cause);
    assert_eq!(after.construct, before.construct);
    assert_eq!(after.premises, before.premises);
    assert_eq!(after.warnings, before.warnings);
}

#[test]
#[trace("TC-163", "FR-153-AC-7")]
fn an_unsupported_disposition_retains_the_requests_exact_components() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "refiner",
        &[Capability::Refinement],
        always(Sentinel::new(
            "x",
            Truth::Satisfied,
            SettlementBasis::ClosedScope,
        )),
    );
    let mut asked = request(&dynamic, REALIZABILITY, &["Head", "Reject"]);
    asked.backend = Some(id("refiner"));
    let owner = support::limits::Owner::new(Cancel::new());
    let mut context = owner.context();
    let outcome = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &asked,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut context,
    );
    let disposition = unsupported(&outcome);
    let retained = &disposition.premises.request;
    assert_eq!(retained.fragment, asked.fragment);
    assert_eq!(retained.backend, asked.backend);
    assert_eq!(retained.assumptions, asked.assumptions);
    assert_eq!(retained.premises, asked.premises);
    assert_eq!(retained.sources, asked.sources);
    assert_eq!(disposition.construct, None);
}
