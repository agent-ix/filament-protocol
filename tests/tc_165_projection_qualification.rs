// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-165: qualification corpus for `local-projection` over a checked
//! protocol, run through the linked engine with no stand-in (IT-004; FR-150,
//! FR-152, FR-029).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
}

use filament_contract_model::CheckedNodeId;

use filament_protocol::dispatch::{
    dispatch_claims, BackendResult, ClaimDisposition, ClaimRequest, ProtocolOutcome,
};
use filament_protocol::disposition::ClaimSettlement;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::{Cancel, CertificationPolicy, Truth};
use ix_trace_rs::trace;
use support::projection::{boundary, claim, settle, worked, CANCELLED, PICK, PICK2};

/// The truth the engine settles for projecting `ship`/`cancel` onto each role.
fn truths(
    ship: &str,
    cancel: &str,
    output_admissions: &mut [OutputAdmission; 3],
    certification: CertificationPolicy,
    cancels: &[Cancel; 3],
) -> Vec<(&'static str, Truth)> {
    let dynamic = worked(ship, cancel);
    ["Buyer", "Seller", "Warehouse"]
        .into_iter()
        .zip(output_admissions.iter_mut())
        .zip(cancels)
        .map(|((role, output_admission), cancel)| {
            let ProtocolOutcome::Settled(ClaimSettlement::Result { result, .. }) = settle(
                &dynamic,
                role,
                "bounded-static",
                output_admission,
                certification,
                cancel,
            ) else {
                panic!("{role}: the engine decides the claim");
            };
            (role, result.truth())
        })
        .collect()
}

fn admissions() -> [OutputAdmission; 3] {
    std::array::from_fn(|_| {
        OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        })
    })
}

#[test]
#[trace("TC-165", "FR-150-AC-14")]
fn the_corpus_settles_each_role_of_each_workflow_by_the_engines_own_decision() {
    // Branches the warehouse can tell apart: every role projects.
    let mut output_admissions = admissions();
    let cancels = std::array::from_fn(|_| Cancel::new());
    assert_eq!(
        truths(
            PICK,
            CANCELLED,
            &mut output_admissions,
            CertificationPolicy::AdmitAny,
            &cancels,
        ),
        [
            ("Buyer", Truth::Satisfied),
            ("Seller", Truth::Satisfied),
            ("Warehouse", Truth::Satisfied)
        ]
    );
    // Branches it cannot tell apart: only the uninformed role is refuted.
    let mut output_admissions = admissions();
    let cancels = std::array::from_fn(|_| Cancel::new());
    assert_eq!(
        truths(
            PICK,
            "",
            &mut output_admissions,
            CertificationPolicy::AdmitAny,
            &cancels,
        ),
        [
            ("Buyer", Truth::Satisfied),
            ("Seller", Truth::Satisfied),
            ("Warehouse", Truth::Violated)
        ]
    );
    // Equal first actions merge.
    let mut output_admissions = admissions();
    let cancels = std::array::from_fn(|_| Cancel::new());
    assert_eq!(
        truths(
            PICK,
            PICK2,
            &mut output_admissions,
            CertificationPolicy::AdmitAny,
            &cancels,
        )[2],
        ("Warehouse", Truth::Satisfied)
    );
}

#[test]
#[trace("TC-165", "FR-150-AC-15")]
fn a_projection_claim_leaves_a_global_conformance_result_untouched() {
    let dynamic = worked(PICK, CANCELLED);
    let mut boundary = boundary(&dynamic, "Warehouse", "bounded-static");
    let owner = support::limits::Owner::new(Cancel::new());
    let mut context = owner.context();
    let settled = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        dynamic.linked().declarations(),
        &[],
        &[
            ClaimRequest::Protocol(claim(&dynamic)),
            ClaimRequest::GlobalConformance("conformant"),
        ],
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut context,
    );
    assert!(matches!(
        settled[1],
        ClaimDisposition::GlobalConformance("conformant")
    ));
    let ClaimDisposition::Protocol(ProtocolOutcome::Settled(ClaimSettlement::Result {
        result,
        ..
    })) = &settled[0]
    else {
        panic!("the engine decides the projection");
    };
    assert_eq!(result.truth(), Truth::Satisfied);
}
