// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-209: a `symbolic(<name>)` queue capacity dispatched to FSL's real engines
//! (FR-054, FR-058, FR-150, FR-205; FSpec FR-785). The capacity binding is
//! FSL's own `CapacityBinding` in the request's protocol subject. FSL decides
//! with the bound, or reports the unbound capacities as requires-bound, or
//! refuses the binding as `invalid_runtime_input`; the tests read that the
//! library carries each of those unchanged.

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_protocol::conformance::{engine_descriptor, ConformanceResult, FslProtocolCheck};
use filament_protocol::dispatch::{
    dispatch, BackendResult, Binding, ProtocolClaimKind, ProtocolOutcome, ProviderBoundary,
};
use filament_protocol::disposition::{ClaimSettlement, Disposition};
use filament_protocol::engine::{EngineRequest, EngineResult, FslEngine};
use fsl_analyze::analyze::{checked_model_subject, EngineBounds, ProtocolItem};
use fsl_analyze::model_check::{check_protocol, ModelCheckRefusal, ProtocolCheckRequest};
use fsl_analyze::protocol_analysis::ProtocolAnalysisArtifact;
use fsl_eval::simulation::protocol::ProtocolTransition;
use fsl_eval::simulation::protocol::{ProtocolRefusal, UnboundCapacity};
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::protocol_analysis::{AnalysisOutcome, UnsupportedSlug};
use fsl_replay::Cancel;
use fsl_replay::{
    Certification, CertificationPolicy, ModelCheckItem, ModelCheckLimits, ModelCheckOutcome,
    ModelCheckRecord, OwnedCheckItem, ProofBasis, ProtocolCertificateRequest, ProtocolCheckSubject,
    ReplayRefusal, SettlementClockSelection, TerminalValue, Truth,
};
use fsl_route::ProviderOrigin;
use ix_trace_rs::trace;
use support::limits::Owner;
use support::projection::{claim_of, Asked, CANCELLED};
use support::realizability::{channel, Realizability};

/// The ship branch sends twice on `Cap`, which blocks when full and which
/// nothing receives from: a deadlock at capacity one, none at capacity two.
fn blocking(capacity: &str) -> Realizability {
    let extra = channel("Cap", "Seller", "Warehouse", "PickMsg").replace(
        "capacity 4 overflow reject",
        &format!("capacity {capacity} overflow block"),
    );
    let ship = "send C1 via Cap as (c1: PickMsg) { true };\n\
        send C2 via Cap as (c2: PickMsg) { true };";
    Realizability::worked_with(&extra, ship, CANCELLED)
}

fn symbolic() -> Realizability {
    blocking("symbolic(Bound)")
}

fn item(fixture: &Realizability) -> ProtocolItem<'_> {
    let subject = fixture.subject();
    let certificate_subject = fixture.subject();
    let owner = Owner::new(Cancel::new());
    let context = owner.context();
    let checked_subject = ProtocolCheckSubject {
        model: checked_model_subject(&certificate_subject.model, &context)
            .expect("the checked subject is admitted")
            .expect("a checked model subject"),
        protocol: certificate_subject.protocol,
        over: certificate_subject.over,
        roles: certificate_subject.roles,
        capacities: certificate_subject.capacities,
        memory: certificate_subject.memory,
    };
    ProtocolItem {
        clocks: SettlementClockSelection::RetainedNative,
        request: ProtocolCheckRequest {
            subject,
            workers: 1,
            temporal_clock_selections: &[],
            item: ModelCheckItem::DeadlockFreedom,
            constraint: None,
            max_depth: None,
            fingerprint: None,
            spill_memory_ceiling_bytes: None,
            max_store_buffer: None,
            max_messages: None,
            ignore_memory_constraints: false,
            max_live_instances: None,
            limits: ModelCheckLimits::default(),
        },
        certificate: ProtocolCertificateRequest {
            subject: checked_subject,
            package_provision: Ok(None),
            temporal_clock_selections: &[],
            item: OwnedCheckItem::DeadlockFreedom,
            max_store_buffer: None,
            max_messages: None,
            max_live_instances: None,
        },
        replay: Err(ReplayRefusal::SourceCount(0)),
        engines: EngineBounds::default(),
        value: support::limits::value_limits(),
    }
}

fn assert_same_record<D>(
    actual: &ModelCheckRecord<ProtocolTransition, D>,
    expected: &ModelCheckRecord<ProtocolTransition>,
) {
    assert_eq!(actual.label(), expected.label());
    assert_eq!(actual.basis(), expected.basis());
    assert_eq!(actual.execution(), expected.execution());
    assert_eq!(actual.truth(), expected.truth());
    assert_eq!(actual.method(), expected.method());
    assert_eq!(actual.depth(), expected.depth());
    assert_eq!(actual.limits(), expected.limits());
    assert_eq!(actual.limit_reached(), expected.limit_reached());
    assert_eq!(actual.memory_bound(), expected.memory_bound());
    assert_eq!(actual.instance_bound(), expected.instance_bound());
    assert_eq!(actual.exploration(), expected.exploration());
    assert_eq!(actual.checker(), expected.checker());
    assert_eq!(actual.hints(), expected.hints());
    assert!(actual.canonical_refusal().is_none());
    assert!(expected.canonical_refusal().is_none());
    assert!(actual.counterexample().is_none());
    assert!(expected.counterexample().is_none());
    assert!(actual.warnings().is_empty());
    assert!(expected.warnings().is_empty());
    let (actual_basis, actual_certification) = match actual.value() {
        TerminalValue::Proved {
            basis,
            certification,
        } => (basis, certification),
        other => panic!("expected FSL's proved terminal value: {other:?}"),
    };
    let (expected_basis, expected_certification) = match expected.value() {
        TerminalValue::Proved {
            basis,
            certification,
        } => (basis, certification),
        other => panic!("expected FSL's proved terminal value: {other:?}"),
    };
    assert_eq!(actual_basis, expected_basis);
    assert_eq!(actual_certification, expected_certification);
    assert!(matches!(actual_basis, ProofBasis::Exhaustive));
    assert!(matches!(actual_certification, Certification::Certified));
}

fn conformance(
    fixture: &Realizability,
    output_admission: &mut OutputAdmission,
    certification: CertificationPolicy,
    cancel: &Cancel,
) -> ProtocolOutcome<ConformanceResult, Binding<()>> {
    let owner = Owner::new(cancel.clone());
    let mut context = owner.context();
    let mut boundary: ProviderBoundary<'_, Asked, ConformanceResult> = ProviderBoundary::new();
    boundary
        .register(
            engine_descriptor(ProviderOrigin::Linked).expect("FSL's own descriptor"),
            FslProtocolCheck::new(move |_: &Binding<()>| fixture.conformance(item(fixture)))
                .expect("FSL's engines register"),
        )
        .expect("the registration is accepted");
    let asked = claim_of(
        ProtocolClaimKind::GlobalConformance,
        fixture.linked(),
        fixture.clause(),
        |form, name| fixture.named(form, name),
    );
    dispatch(
        &mut boundary,
        fixture.linked().declarations(),
        &asked,
        output_admission,
        certification,
        &mut context,
    )
}

fn realizability(
    fixture: &Realizability,
    output_admission: &mut OutputAdmission,
    certification: CertificationPolicy,
    cancel: &Cancel,
) -> ProtocolOutcome<EngineResult, Binding<()>> {
    let owner = Owner::new(cancel.clone());
    let mut context = owner.context();
    fixture.with_package_request(&mut context, |package, request, context| {
        let mut request = Some(request);
        let mut boundary: ProviderBoundary<'_, Asked, EngineResult> = ProviderBoundary::new();
        let engine = FslEngine::new(package, move |_: &Binding<()>| {
            EngineRequest::Realizability(Box::new(
                request.take().expect("one protocol claim asks once"),
            ))
        })
        .expect("FSL's linked engines register");
        boundary
            .register(
                filament_protocol::engine::engine_descriptor(ProviderOrigin::Linked)
                    .expect("FSL's own descriptor"),
                engine,
            )
            .expect("the registration is accepted");
        let asked = claim_of(
            ProtocolClaimKind::Realizability,
            fixture.linked(),
            fixture.clause(),
            |form, name| fixture.named(form, name),
        );
        dispatch(
            &mut boundary,
            fixture.linked().declarations(),
            &asked,
            output_admission,
            certification,
            context,
        )
    })
}

/// What the checker itself does with the fixture's deadlock-freedom item.
fn direct(
    fixture: &Realizability,
    cancel: &Cancel,
) -> Result<ModelCheckOutcome<ProtocolTransition>, ModelCheckRefusal> {
    let owner = Owner::new(cancel.clone());
    let mut context = owner.context();
    check_protocol(item(fixture).request, &mut context)
}

fn unbound_bound() -> Vec<UnboundCapacity> {
    vec![UnboundCapacity {
        name: "Bound".to_owned(),
        channels: vec!["Flow::Cap".to_owned()],
    }]
}

#[test]
#[trace("TC-209", "FR-058-AC-4", "FR-205-AC-6")]
fn an_unbound_symbolic_capacity_is_requires_bound_with_fsls_list_carried_unchanged() {
    let fixture = symbolic();
    // The checker itself explores nothing and names the capacity and the
    // channel whose queue uses it.
    let Err(ModelCheckRefusal::UnboundCapacity(direct)) = direct(&fixture, &Cancel::new()) else {
        panic!("the checker reports the unbound capacity");
    };
    assert_eq!(direct, unbound_bound());
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let outcome = conformance(
        &fixture,
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(outcome.truth(), Truth::Unavailable);
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::UnboundCapacity(found))) =
        outcome
    else {
        panic!("the typed requires-bound disposition (FR-058): {outcome:?}");
    };
    assert_eq!(found.capacities, direct);
}

#[test]
#[ignore = "QSL-4627: FSL v0.3.0 analyzer record drops RequiresBound domains; returns at v0.3.1 repin"]
#[trace("TC-209", "FR-058-AC-4")]
fn beside_an_unbounded_root_fsls_requires_bound_names_the_capacity_with_the_domains() {
    // The recipe model as FSL ships it (unbounded `Total` and `Amount`) with a
    // symbolic channel added and no binding for it.
    let extra = channel("Cap", "Seller", "Warehouse", "PickMsg").replace(
        "capacity 4 overflow reject",
        "capacity symbolic(Bound) overflow block",
    );
    let fixture = Realizability::unbounded_with(&extra);
    let Err(ModelCheckRefusal::RequiresBound(direct)) = direct(&fixture, &Cancel::new()) else {
        panic!("the checker reports a requires-bound outcome");
    };
    assert!(!direct.capacities.is_empty());
    assert!(direct.domains.iter().next().is_some());
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let outcome = conformance(
        &fixture,
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(outcome.truth(), Truth::Unavailable);
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::RequiresBound(found))) =
        outcome
    else {
        panic!("the typed requires-bound disposition (FR-058): {outcome:?}");
    };
    assert_eq!(found.outcome.as_ref(), Some(&direct));
    assert_eq!(
        found.outcome.as_ref().map(|bound| bound.capacities.clone()),
        Some(unbound_bound())
    );
}

#[test]
#[trace("TC-209", "FR-205-AC-7")]
fn a_bound_symbolic_capacity_is_decided_by_fsl_with_the_bound_and_its_record_carried_unchanged() {
    // At capacity one the second send waits forever; at two the run finishes.
    // The same protocol with the capacity written as a literal decides alike.
    for (value, literal) in [(1, "1"), (2, "2")] {
        let bound = symbolic().bound(&[("Bound", value)]);
        let written = blocking(literal);
        let (Ok(with_binding), Ok(with_literal)) = (
            direct(&bound, &Cancel::new()),
            direct(&written, &Cancel::new()),
        ) else {
            panic!("FSL checks the bound subject");
        };
        assert_eq!(
            matches!(with_binding, ModelCheckOutcome::Violated { .. }),
            value == 1,
            "capacity {value}"
        );
        assert_eq!(
            std::mem::discriminant(&with_binding),
            std::mem::discriminant(&with_literal)
        );
    }
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let ProtocolOutcome::Settled(ClaimSettlement::Result { result, .. }) = conformance(
        &symbolic().bound(&[("Bound", 2)]),
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    ) else {
        panic!("FSL decides a bound subject");
    };
    assert_eq!(result.truth(), Truth::Satisfied);
    // The dispatched record is the checker's own for the bound subject.
    let bound = symbolic().bound(&[("Bound", 2)]);
    let direct_item = item(&bound);
    let limits = direct_item.request.limits;
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let cancel = Cancel::new();
    let owner = Owner::new(cancel.clone());
    let mut context = owner.context();
    let outcome = check_protocol(direct_item.request, &mut context).expect("checks");
    let settled = fsl_replay::settle_protocol_check(
        outcome,
        fsl_replay::ProtocolSettlementRequest {
            limits: &limits,
            certificate: &direct_item.certificate,
            clocks: direct_item.clocks,
            replay: direct_item.replay,
        },
        &mut output_admission,
        &mut context,
    )
    .expect("the protocol outcome settles");
    assert_same_record(result.record(), &settled);
}

#[test]
#[trace("TC-209", "FR-205-AC-8")]
fn a_refused_capacity_binding_is_fsls_invalid_runtime_input_carried_unchanged() {
    for (bindings, cause) in [
        (&[("Nope", 3)][..], "unknown-member"),
        (&[("Bound", 2), ("Bound", 2)][..], "duplicate-member"),
    ] {
        let fixture = symbolic().bound(bindings);
        let Err(ModelCheckRefusal::Protocol(ProtocolRefusal::Capacity(refusal))) =
            direct(&fixture, &Cancel::new())
        else {
            panic!("FSL refuses the binding {bindings:?}");
        };
        assert_eq!(refusal.cause(), cause);
        let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        });
        let outcome = conformance(
            &fixture,
            &mut output_admission,
            CertificationPolicy::AdmitAny,
            &Cancel::new(),
        );
        assert_eq!(outcome.truth(), Truth::Unavailable);
        let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Refused(found))) =
            outcome
        else {
            panic!("FSL's refusal, carried: {outcome:?}");
        };
        assert_eq!(found.code.code(), "invalid_runtime_input");
        assert_eq!(found.code.cause(), cause);
    }
}

/// FSL's `bounded-static` realizability profile admits literal capacities
/// only, so FSL settles a symbolic one `unsupported` (`symbolic-queue-capacity`)
/// whatever the binding is; its bounded profile is not available yet. The
/// library carries FSL's record as it is and defines no cause of its own.
fn assert_unsupported_symbolic_queue_capacity(
    fixture: &Realizability,
    output_admission: &mut OutputAdmission,
    cancel: &Cancel,
) {
    let outcome = realizability(
        fixture,
        output_admission,
        CertificationPolicy::AdmitAny,
        cancel,
    );
    let outcome_debug = format!("{outcome:?}");
    let ProtocolOutcome::Settled(ClaimSettlement::Result { result, .. }) = outcome else {
        panic!("FSL settles the item: {outcome_debug}");
    };
    assert_eq!(result.truth(), Truth::Unavailable);
    let Some(found) = result
        .artifact()
        .and_then(ProtocolAnalysisArtifact::realizability_outcome)
    else {
        panic!("a realizability result");
    };
    let AnalysisOutcome::Unsupported(cause) = found else {
        panic!("FSL's unsupported outcome: {found:?}");
    };
    assert_eq!(cause.slug, UnsupportedSlug::SymbolicQueueCapacity);
    assert_eq!(cause.detail.as_deref(), Some("Bound"));
}

#[test]
#[trace("TC-209", "FR-150-AC-21")]
fn realizability_over_an_unbound_symbolic_capacity_is_fsls_unsupported_cause_unchanged() {
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    assert_unsupported_symbolic_queue_capacity(&symbolic(), &mut output_admission, &Cancel::new());
}

#[test]
#[trace("TC-209", "FR-150-AC-21")]
fn realizability_over_a_bound_symbolic_capacity_is_still_fsls_unsupported_cause_unchanged() {
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    assert_unsupported_symbolic_queue_capacity(
        &symbolic().bound(&[("Bound", 2)]),
        &mut output_admission,
        &Cancel::new(),
    );
}

#[test]
#[trace("TC-209", "FR-150-AC-21")]
fn realizability_over_a_refused_capacity_binding_carries_fsls_refusal() {
    let fixture = symbolic().bound(&[("Nope", 3)]);
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let outcome = realizability(
        &fixture,
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    );
    assert_eq!(outcome.truth(), Truth::Unavailable);
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Refused(found))) =
        outcome
    else {
        panic!("FSL's refusal, carried: {outcome:?}");
    };
    assert_eq!(found.code.code(), "invalid_runtime_input");
    assert_eq!(found.code.cause(), "unknown-member");
}
