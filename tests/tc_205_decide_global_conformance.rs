// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-205: `global-conformance` claims dispatched to FSL's explicit-state
//! protocol checker over protocols written by FSL's checked-handoff writer
//! (FR-205). The decision, the proof certificate and the counterexample are
//! FSL's; the tests read what FSL settled.

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_checked::model::capability::Capability;
use filament_protocol::conformance::{
    engine_descriptor, ConformanceResult, FslProtocolCheck, ProtocolConformanceItem,
};
use filament_protocol::dispatch::{
    dispatch, BackendResult, Binding, ProtocolClaimKind, ProtocolOutcome, ProviderBoundary,
};
use filament_protocol::disposition::{ClaimSettlement, Disposition, Warning};
use fsl_analyze::analyze::{
    analyze_items, checked_model_subject, derived_protocol_item, EngineBounds, Engines,
    ProtocolDiagnosticSource, ProtocolItem,
};
use fsl_analyze::model_check::manifest as en1;
use fsl_analyze::model_check::{check_protocol, ModelCheckRefusal, ProtocolCheckRequest};
use fsl_analyze::zone_check::manifest as en6;
use fsl_eval::simulation::protocol::ProtocolTransition;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::{
    Cancel, CertificationPolicy, InconclusiveCause, ModelCheckItem, ModelCheckLimits,
    ModelCheckRecord, OwnedCheckItem, ProtocolCertificateRequest, ProtocolCheckSubject,
    ReplayRefusal, ResultLabel, SettlementBasis, TerminalValue, Truth,
};
use fsl_route::model_request::ModelRequest;
use fsl_route::request::ItemKind;
use fsl_route::{ProviderOrigin, Registry};
use fsl_semantics::family::{ClaimExtent, Requirements};
use ix_trace_rs::trace;
use support::projection::{claim_of, Asked, CANCELLED, PICK};
use support::realizability::Realizability;

type Boundary<'p> = ProviderBoundary<'p, Asked, ConformanceResult>;

/// A deadlock-freedom item over the fixture's protocol. `replay` stands for the
/// caller's FSL replay of a counterexample; a handoff carries no source to
/// recompile, so these tests supply a replay that refuses.
fn item(fixture: &Realizability) -> ProtocolItem<'_> {
    let subject = fixture.subject();
    let certificate_subject = fixture.subject();
    let owner = support::limits::Owner::new(Cancel::new());
    let exec = owner.context();
    let checked_subject = ProtocolCheckSubject {
        model: checked_model_subject(&certificate_subject.model, &exec)
            .expect("the checked subject copies within its owner")
            .expect("a checked model subject"),
        protocol: certificate_subject.protocol,
        over: certificate_subject.over,
        roles: certificate_subject.roles,
        capacities: certificate_subject.capacities,
        memory: certificate_subject.memory,
    };
    ProtocolItem {
        clocks: fsl_replay::SettlementClockSelection::RetainedNative,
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
        value: *owner.bounds().limits(),
    }
}

fn boundary(fixture: &Realizability) -> Boundary<'_> {
    let mut boundary = Boundary::new();
    boundary
        .register(
            engine_descriptor(ProviderOrigin::Linked).expect("FSL's own descriptor"),
            FslProtocolCheck::new(move |_: &Binding<()>| fixture.conformance(item(fixture)))
                .expect("FSL's engines register"),
        )
        .expect("the registration is accepted");
    boundary
}

fn claim(fixture: &Realizability) -> filament_protocol::dispatch::ProtocolRequest<()> {
    claim_of(
        ProtocolClaimKind::GlobalConformance,
        fixture.linked(),
        fixture.clause(),
        |form, name| fixture.named(form, name),
    )
}

fn settle(
    fixture: &Realizability,
    output_admission: &mut OutputAdmission,
    certification: CertificationPolicy,
    cancel: &Cancel,
) -> ProtocolOutcome<ConformanceResult, Binding<()>> {
    let bounds = support::limits::bounds_with_cancel(cancel.clone());
    let mut context = support::limits::context_for(&bounds);
    dispatch(
        &mut boundary(fixture),
        fixture.linked().declarations(),
        &claim(fixture),
        output_admission,
        certification,
        &mut context,
    )
}

fn result(outcome: ProtocolOutcome<ConformanceResult, Binding<()>>) -> ConformanceResult {
    match outcome {
        ProtocolOutcome::Settled(ClaimSettlement::Result { result, premises }) => {
            assert_eq!(premises.request.kind, ProtocolClaimKind::GlobalConformance);
            result
        }
        other => panic!("FSL's checker decides the claim: {other:?}"),
    }
}

#[test]
#[trace("TC-205", "FR-205-AC-1")]
fn a_deadlock_free_protocol_is_proved_by_the_checker_and_carried_satisfied() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let result = result(settle(
        &fixture,
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    ));
    assert_eq!(result.truth(), Truth::Satisfied);
    assert_eq!(result.basis(), SettlementBasis::ClosedScope);
    let record = result.record();
    assert_eq!(record.label(), ResultLabel::Proved);
    assert!(matches!(record.value(), TerminalValue::Proved { .. }));
    assert!(record.counterexample().is_none());
}

/// The ship branch sends twice on a channel of capacity one that blocks, and
/// nothing receives: the second send waits forever.
fn deadlocked() -> Realizability {
    let extra = support::realizability::channel("Cap", "Seller", "Warehouse", "PickMsg")
        .replace("capacity 4 overflow reject", "capacity 1 overflow block");
    let ship = "send C1 via Cap as (c1: PickMsg) { true };\n\
        send C2 via Cap as (c2: PickMsg) { true };";
    Realizability::worked_with(&extra, ship, CANCELLED)
}

/// FSL's own settlement of the fixture's item, made by its two calls directly.
fn direct(
    fixture: &Realizability,
    output_admission: &mut OutputAdmission,
    cancel: &Cancel,
) -> ModelCheckRecord<ProtocolTransition, ProtocolDiagnosticSource> {
    let ProtocolConformanceItem {
        temporal,
        run,
        limits,
    } = fixture.conformance(item(fixture));
    let mut registry = Registry::new();
    registry
        .register(en1::descriptor(ProviderOrigin::Linked).expect("EN-1 admits"))
        .expect("registered");
    registry
        .register(en6::descriptor(ProviderOrigin::Linked).expect("EN-6 admits"))
        .expect("registered");
    let mut request = ModelRequest::new();
    request.protocol(
        &temporal,
        &Requirements::new(Capability::TemporalSatisfaction, ClaimExtent::Bounded),
    );
    let bounds = support::limits::bounds_with_cancel(cancel.clone());
    let storage = support::limits::storage();
    let exec = support::limits::context_for(&bounds);
    let written = request
        .derived(&registry, None, &limits, (&bounds, &storage))
        .expect("the derived request fits its owner");
    let derived = written
        .items()
        .iter()
        .find(|item| item.item_kind() == Some(ItemKind::DeadlockFreedom))
        .expect("the request writes a deadlock-freedom item");
    let obligation = written
        .obligation(derived.index())
        .expect("the item's obligation");
    let records = analyze_items(
        &Engines::fsl().expect("FSL's engines register"),
        vec![derived_protocol_item(derived, obligation, run)
            .expect("the protocol item is internally consistent")],
        cancel,
        &exec,
        CertificationPolicy::AdmitAny,
        output_admission,
    )
    .expect("the protocol item analyzes");
    *records
        .into_iter()
        .next()
        .expect("one analyze record")
        .protocol_check
        .expect("the protocol check settled")
}

fn assert_same_record(
    carried: &ModelCheckRecord<ProtocolTransition, ProtocolDiagnosticSource>,
    direct: &ModelCheckRecord<ProtocolTransition, ProtocolDiagnosticSource>,
) {
    let (carried_basis, carried_certification, carried_cause) = match carried.value().native_value()
    {
        TerminalValue::Proved {
            basis,
            certification,
        } => (Some(basis), Some(certification), None),
        TerminalValue::Refuted => (None, None, None),
        TerminalValue::Inconclusive(cause) => (None, None, Some(format!("{cause:?}"))),
        other => panic!("unexpected terminal value for this fixture: {other:?}"),
    };
    let (direct_basis, direct_certification, direct_cause) = match direct.value().native_value() {
        TerminalValue::Proved {
            basis,
            certification,
        } => (Some(basis), Some(certification), None),
        TerminalValue::Refuted => (None, None, None),
        TerminalValue::Inconclusive(cause) => (None, None, Some(format!("{cause:?}"))),
        other => panic!("unexpected terminal value for this fixture: {other:?}"),
    };
    assert_eq!(carried_basis, direct_basis);
    assert_eq!(carried_certification, direct_certification);
    assert_eq!(carried_cause, direct_cause);
    assert_eq!(carried.label(), direct.label());
    assert_eq!(carried.basis(), direct.basis());
    assert_eq!(carried.execution(), direct.execution());
    assert_eq!(carried.truth(), direct.truth());
    assert_eq!(carried.method(), direct.method());
    assert_eq!(carried.depth(), direct.depth());
    assert_eq!(carried.limits(), direct.limits());
    assert_eq!(carried.limit_reached(), direct.limit_reached());
    assert_eq!(carried.memory_bound(), direct.memory_bound());
    assert_eq!(carried.instance_bound(), direct.instance_bound());
    assert_eq!(carried.exploration(), direct.exploration());
    assert_eq!(carried.checker(), direct.checker());
    assert_eq!(carried.hints(), direct.hints());
    assert!(carried.canonical_refusal().is_none());
    assert!(direct.canonical_refusal().is_none());
    assert!(carried.counterexample().is_none());
    assert!(direct.counterexample().is_none());
    assert!(carried.warnings().is_empty());
    assert!(direct.warnings().is_empty());
}

#[test]
#[trace("TC-205", "FR-205-AC-2")]
fn the_dispatched_record_is_the_checkers_own_record_unchanged() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let dispatched = result(settle(
        &fixture,
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    ));
    let mut direct_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    assert_same_record(
        dispatched.record(),
        &direct(&fixture, &mut direct_admission, &Cancel::new()),
    );
}

#[test]
#[trace("TC-205", "FR-205-AC-3")]
fn a_deadlock_whose_counterexample_fsl_cannot_replay_is_not_reported_violated() {
    let fixture = deadlocked();
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let result = result(settle(
        &fixture,
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &Cancel::new(),
    ));
    // What FSL settles from a refused replay, carried unchanged.
    let mut direct_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let settled = direct(&fixture, &mut direct_admission, &Cancel::new());
    assert!(
        matches!(
            settled.value(),
            TerminalValue::Inconclusive(InconclusiveCause::ReplayRefused(_))
        ),
        "{:?}",
        settled.value()
    );
    assert_same_record(result.record(), &settled);
    assert_ne!(settled.truth(), Truth::Violated);
    assert_ne!(result.truth(), Truth::Violated);
    assert!(result.record().counterexample().is_none());
    assert_ne!(result.record().label(), ResultLabel::Refuted);
}

#[test]
#[trace("TC-205", "FR-205-AC-4")]
fn an_empty_registry_settles_the_claim_unsupported_naming_the_capability() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let mut empty = Boundary::new();
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 });
    let outcome = dispatch(
        &mut empty,
        fixture.linked().declarations(),
        &claim(&fixture),
        &mut output_admission,
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert_eq!(outcome.truth(), Truth::Unavailable);
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(found))) =
        outcome
    else {
        panic!("an unsupported disposition");
    };
    assert_eq!(
        found.warnings,
        vec![Warning::UnservedCapability {
            kind: Capability::TemporalSatisfaction,
            backend: None,
        }]
    );
}

#[test]
#[trace("TC-205", "FR-205-AC-5")]
#[ignore = "QSL-4627: FSL v0.3.0 analyzer record drops RequiresBound domains; returns at v0.3.1 repin"]
fn an_unbounded_quantity_root_is_reported_requires_bound_by_the_real_checker_as_the_typed_disposition(
) {
    // The recipe model as FSL ships it: `Total` and `Amount` are unbounded
    // quantities (FSL FR-120), and neither the fixture nor this test bounds
    // them (the in-memory rewrite of the other fixtures is not applied).
    let fixture = Realizability::unbounded();
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    let outcome = settle(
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
    // FSL's typed requires-bound outcome names the unbounded integer roots;
    // no bound is chosen here.
    let Err(ModelCheckRefusal::RequiresBound(direct)) = check_protocol(
        item(&fixture).request,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    ) else {
        panic!("the checker reports the unbounded roots");
    };
    assert_eq!(found.outcome.as_ref(), Some(&direct));
    // The same protocol over the bounded fixture is decided, so the refusal is
    // the model's unbounded root and nothing else.
    let bounded = Realizability::worked(PICK, CANCELLED);
    let mut output_admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 100_000,
    });
    assert_eq!(
        result(settle(
            &bounded,
            &mut output_admission,
            CertificationPolicy::AdmitAny,
            &Cancel::new(),
        ))
        .truth(),
        Truth::Satisfied
    );
}
