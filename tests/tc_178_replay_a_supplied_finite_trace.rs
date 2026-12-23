// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-178: a `finite-replay` claim is decided by FSL's real `protocol-analysis`
//! engine over a supplied finite trace, and FSL's terminal record is carried
//! unchanged or its refusal carried with its code (FR-303, FR-207-AC-3).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_checked::model::capability::Capability;
use filament_protocol::dispatch::{
    dispatch, replay_settlement, BackendResult, Binding, DispositionRefusal, ProtocolClaimKind,
    ProtocolOutcome, ProviderBoundary,
};
use filament_protocol::disposition::{ClaimSettlement, Disposition, FailureCause, Warning};
use filament_protocol::engine::{engine_descriptor, EngineRequest, EngineResult, FslEngine};
use filament_semantic_value::catalog::CatalogCode;
use fsl_analyze::analyze::document::{
    resolve_items, settle_run, AnalyzeRun, Negotiate, SubjectSelection,
};
use fsl_analyze::analyze::{ClaimItem, DispositionDiagnostic, Engines};
use fsl_analyze::protocol_analysis::manifest::BACKEND_ID;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_foundation::{BackendId, RequestIndex};
use fsl_replay::{
    Cancel, Certification, CertificationPolicy, ProofBasis, SettlementBasis, TerminalRecord,
    TerminalValue, Truth,
};
use fsl_route::ProviderOrigin;
use ix_trace_rs::trace;
use serde_json::{json, Value};
use support::dynamic::Dynamic;
use support::projection::{claim_of, Asked, CANCELLED, PICK};
use support::realizability::Realizability;
use support::standin::{always, request, serve, Boundary, Sentinel};

type Outcome = ProtocolOutcome<EngineResult, Binding<()>>;

fn replay_claim(fixture: &Realizability) -> filament_protocol::dispatch::ProtocolRequest<()> {
    claim_of(
        ProtocolClaimKind::FiniteReplay,
        fixture.linked(),
        fixture.clause(),
        |form, name| fixture.named(form, name),
    )
}

/// Dispatch the `finite-replay` claim of the trace `steps` to FSL's engine.
fn replay(
    fixture: &Realizability,
    steps: &[Value],
    admission: &mut OutputAdmission,
    cancel: &Cancel,
) -> Outcome {
    let (snapshots, trace) = fixture.with_trace("t", steps);
    replay_with(
        fixture,
        fixture,
        &snapshots,
        trace,
        |_| {},
        admission,
        cancel,
    )
}

/// Dispatch the claim of `claimed` to an engine bound to `claimed`'s package,
/// sending the replay request `asked` builds over the trace `trace`, adjusted
/// by `adjust`.
fn replay_with(
    claimed: &Realizability,
    asked: &Realizability,
    snapshots: &fsl_semantics::model::observation::DocumentProvision,
    trace: fsl_semantics::model::observation::DocumentRef,
    adjust: impl Fn(&mut filament_protocol::engine::FiniteReplayRequest<'_>),
    admission: &mut OutputAdmission,
    cancel: &Cancel,
) -> Outcome {
    let fixture = claimed;
    let bounds = support::limits::bounds_with_cancel(cancel.clone());
    let mut context = support::limits::context_for(&bounds);
    let mut boundary: ProviderBoundary<'_, Asked, EngineResult> = ProviderBoundary::new();
    let engine = FslEngine::new(fixture.package(), |_: &Binding<()>| {
        let mut request = asked.replay_request(snapshots, trace.clone());
        adjust(&mut request);
        EngineRequest::FiniteReplay(Box::new(request))
    })
    .expect("FSL's linked engines register");
    boundary
        .register(
            engine_descriptor(ProviderOrigin::Linked).expect("FSL's own descriptor"),
            engine,
        )
        .expect("the registration is accepted");
    dispatch(
        &mut boundary,
        fixture.linked().declarations(),
        &replay_claim(fixture),
        admission,
        CertificationPolicy::AdmitAny,
        &mut context,
    )
}

fn refused(outcome: Outcome) -> filament_protocol::disposition::RefusedDisposition<Binding<()>> {
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Refused(refused))) =
        outcome
    else {
        panic!("a refusal: {outcome:?}");
    };
    refused
}

fn refused_with(outcome: Outcome) -> CatalogCode {
    refused(outcome).code
}

/// The negotiation FSL's own tests use: the one candidate serves the item.
struct Sole;

impl Negotiate for Sole {
    fn negotiate(
        &mut self,
        _item: &ClaimItem,
        candidates: &fsl_route::CandidateOutcome,
        _bounds: &filament_exact::Bounds,
        _storage: &filament_exact::StorageBudget,
        _cancel: &Cancel,
    ) -> Result<
        (
            fsl_route::routing::RouteDisposition,
            Option<DispositionDiagnostic>,
        ),
        filament_exact::Stop,
    > {
        let fsl_route::CandidateOutcome::Candidates(set) = candidates else {
            panic!("the item has candidates");
        };
        let [candidate] = set.candidates() else {
            panic!("one engine serves the item");
        };
        Ok((
            fsl_route::routing::RouteDisposition::Supported(candidate.clone()),
            None,
        ))
    }
}

/// The records of FSL's public `settle_run` over the request `asked`, with no
/// protocol library in between.
fn direct_replay(asked: filament_protocol::engine::FiniteReplayRequest<'_>) -> Vec<TerminalRecord> {
    let owner = support::limits::Owner::new(filament_exact::Cancel::new());
    let mut context = owner.context();
    let engines = Engines::fsl().expect("FSL's engines");
    let mut registry = fsl_route::Registry::new();
    for descriptor in engines.registrations() {
        registry
            .register(descriptor.clone())
            .expect("a unique backend");
    }
    let subject = SubjectSelection::default_over(asked.binding.snapshots);
    let selections = [asked.selection];
    let items = resolve_items(
        asked.package,
        &subject,
        Some(&selections),
        &registry,
        &[asked.package.checker_record().source().clone()],
        &asked.binding,
        &asked.limits,
        &mut context,
    );
    let mut sole = Sole;
    settle_run(
        AnalyzeRun {
            package: asked.package,
            binding: asked.binding,
            provision: asked.provision,
            items,
            engines: &engines,
            limits: asked.limits,
            certification: CertificationPolicy::AdmitAny,
            invocation: asked.invocation,
            source_observation: asked.source_observation,
            selections: &selections,
        },
        &mut sole,
        &mut context,
    )
    .expect("the request is admitted")
    .records
}

/// FSL's declined terminal record a refusal carries, and its diagnostic detail.
fn declined(outcome: Outcome) -> serde_json::Map<String, Value> {
    let record = *refused(outcome).record.expect("FSL's declined record");
    assert!(matches!(record.value(), TerminalValue::Declined { .. }));
    record
        .diagnostic_detail()
        .expect("FSL's decline names where it is")
        .clone()
}

#[test]
#[trace("TC-178", "FR-303-AC-1")]
#[trace("TC-178", "FR-207-AC-3")]
fn a_trace_the_protocol_replays_is_proved_and_fsls_record_carried_unchanged() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let steps = fixture.trace_steps(3);
    let ProtocolOutcome::Settled(ClaimSettlement::Result { result, premises }) = replay(
        &fixture,
        &steps,
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    ) else {
        panic!("the engine decides the claim");
    };
    assert_eq!(result.truth(), Truth::Satisfied);
    assert_eq!(result.basis(), SettlementBasis::ClosedScope);
    assert_eq!(
        premises.selected.as_ref().map(|id| id.as_str()),
        Some(BACKEND_ID)
    );
    let record = result.replay_record().expect("FSL's terminal record");
    assert_proved_terminal_record(record);
    // The record is the one FSL's `analyze` returns for the same request.
    let (snapshots, trace) = fixture.with_trace("t", &steps);
    let direct = direct_replay(fixture.replay_request(&snapshots, trace));
    let direct_record = direct.first().expect("FSL's direct record");
    assert_proved_terminal_record(direct_record);
    assert_eq!(direct_record.request_index(), record.request_index());
    assert_eq!(
        direct_record.backend().map(BackendId::as_str),
        record.backend().map(BackendId::as_str)
    );
}

#[test]
#[trace("TC-178", "FR-303-AC-2")]
fn a_trace_with_a_step_not_enabled_at_the_replayed_state_is_refused_with_fsls_code() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    // The second step of the run, replayed from the initial state: the first
    // step it needs has not been taken.
    let steps = fixture.trace_steps(2);
    let outcome = replay(
        &fixture,
        &steps[1..2],
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
    assert_eq!(outcome.truth(), Truth::Unavailable);
    let stale = refused(outcome);
    assert_eq!(
        stale.code,
        CatalogCode::new("invalid_runtime_input", "invalid-value")
    );
    // FSL's record is carried with the step it declined at.
    let detail = declined(replay(
        &fixture,
        &steps[1..2],
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    ));
    assert_eq!(detail.get("position"), Some(&json!(0)));
    assert!(detail.get("path").is_none());
    // A trace from an initial state the subject does not have has the same
    // code and is told apart by its path, not by a step.
    let (snapshots, trace) = fixture.with_trace_from("t", Some(99), &steps);
    let outcome = replay_with(
        &fixture,
        &fixture,
        &snapshots,
        trace,
        |_| {},
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
    let detail = declined(outcome);
    assert_eq!(detail.get("path"), Some(&json!("/initial_state")));
    assert!(detail.get("position").is_none());
}

#[test]
#[trace("TC-178", "FR-303-AC-3")]
fn a_send_step_without_its_send_record_is_refused_before_any_step_replays() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let mut steps = fixture.trace_steps(2);
    steps[0]
        .as_object_mut()
        .expect("a step")
        .remove("send_record")
        .expect("the first step is a send");
    let outcome = replay(
        &fixture,
        &steps,
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
    let missing = refused(outcome);
    assert_eq!(
        missing.code,
        CatalogCode::new("invalid_runtime_input", "missing-member")
    );
    let detail = missing
        .record
        .expect("FSL's declined record")
        .diagnostic_detail()
        .expect("FSL names the member")
        .clone();
    assert_eq!(detail.get("path"), Some(&json!("/prefix/0/send_record")));
    assert_eq!(detail.get("position"), Some(&json!(0)));
}

#[test]
#[trace("TC-178", "FR-303-AC-4")]
fn a_request_of_another_kind_than_the_claim_is_refused_inapplicable_kind() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let inapplicable = CatalogCode::new("invalid_capability", "inapplicable-kind");
    let (snapshots, trace) = fixture.with_trace("t", &fixture.trace_steps(1));
    // A finite-replay claim, a realizability request.
    let mut boundary: ProviderBoundary<'_, Asked, EngineResult> = ProviderBoundary::new();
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
    let outcome = dispatch(
        &mut boundary,
        fixture.linked().declarations(),
        &replay_claim(&fixture),
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert_eq!(refused_with(outcome), inapplicable);
    // A realizability claim, a finite-replay request.
    let mut boundary: ProviderBoundary<'_, Asked, EngineResult> = ProviderBoundary::new();
    let engine = FslEngine::new(fixture.package(), |_: &Binding<()>| {
        EngineRequest::FiniteReplay(Box::new(fixture.replay_request(&snapshots, trace.clone())))
    })
    .expect("FSL's linked engines register");
    boundary
        .register(
            engine_descriptor(ProviderOrigin::Linked).expect("FSL's own descriptor"),
            engine,
        )
        .expect("the registration is accepted");
    let claim = claim_of(
        ProtocolClaimKind::Realizability,
        fixture.linked(),
        fixture.clause(),
        |form, name| fixture.named(form, name),
    );
    let outcome = dispatch(
        &mut boundary,
        fixture.linked().declarations(),
        &claim,
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert_eq!(refused_with(outcome), inapplicable);
}

#[test]
#[trace("TC-178", "FR-303-AC-5")]
fn an_empty_registry_settles_a_finite_replay_claim_unsupported() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let mut boundary: ProviderBoundary<'_, Asked, EngineResult> = ProviderBoundary::new();
    let outcome = dispatch(
        &mut boundary,
        fixture.linked().declarations(),
        &replay_claim(&fixture),
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert_eq!(outcome.truth(), Truth::Unavailable);
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(
        unsupported,
    ))) = outcome
    else {
        panic!("unsupported: {outcome:?}");
    };
    assert_eq!(
        unsupported.warnings,
        vec![Warning::UnservedCapability {
            kind: Capability::FiniteReplay,
            backend: None,
        }]
    );
}

#[test]
#[trace("TC-178", "FR-303-AC-7")]
fn an_item_stated_unsupported_settles_the_typed_unsupported_path_not_a_failure() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let steps = fixture.trace_steps(1);
    let (snapshots, trace) = fixture.with_trace("t", &steps);
    let outcome = replay_with(
        &fixture,
        &fixture,
        &snapshots,
        trace,
        |request| {
            request.disposition = fsl_route::routing::RouteDisposition::Unsupported;
        },
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
    assert_eq!(outcome.truth(), Truth::Unavailable);
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(found))) =
        outcome
    else {
        panic!("the typed unsupported path: {outcome:?}");
    };
    assert_eq!(found.truth(), Truth::Unavailable);
    assert_eq!(found.basis(), SettlementBasis::Unavailable);
}

#[test]
#[trace("TC-178", "FR-303-AC-8")]
fn fsls_outcome_axes_give_a_replay_records_truth_and_basis() {
    // FSL emits no `refuted` replay record yet (it proves or declines), so the
    // `refuted` row is read from FSL's axes on the value alone.
    assert_eq!(
        replay_settlement(&TerminalValue::Refuted),
        (Truth::Violated, SettlementBasis::DecisiveCounterexample)
    );
    assert_eq!(
        replay_settlement(proved_record().value()),
        (Truth::Satisfied, SettlementBasis::ClosedScope)
    );
    assert_eq!(
        replay_settlement(&TerminalValue::Failed),
        (Truth::Unavailable, SettlementBasis::Unavailable)
    );
}

#[test]
#[trace("TC-178", "FR-303-AC-9")]
fn a_replay_request_for_another_protocols_clause_is_not_run() {
    let claimed = Realizability::worked(PICK, CANCELLED);
    let other = Realizability::worked_as("Other", "", PICK, CANCELLED);
    let (snapshots, trace) = other.with_trace("t", &other.trace_steps(1));
    let outcome = replay_with(
        &claimed,
        &other,
        &snapshots,
        trace,
        |_| {},
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Failed(failed))) =
        outcome
    else {
        panic!("a typed failure: {outcome:?}");
    };
    assert!(matches!(failed.cause, FailureCause::ReplayNotTheBoundClaim));
}

#[test]
#[trace("TC-178", "FR-303-AC-10")]
fn fsls_refusal_to_admit_the_request_is_carried_as_its_display_text() {
    let fixture = Realizability::worked(PICK, CANCELLED);
    let (snapshots, trace) = fixture.with_trace("t", &fixture.trace_steps(1));
    // No source is provisioned under the label the package names.
    let outcome = replay_with(
        &fixture,
        &fixture,
        &snapshots,
        trace,
        |request| {
            request.provision = fsl_analyze::analyze::SourceProvision::default();
        },
        &mut OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 100_000,
        }),
        &Cancel::new(),
    );
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Failed(failed))) =
        outcome
    else {
        panic!("a typed failure: {outcome:?}");
    };
    let FailureCause::AnalyzeRefused(text) = failed.cause else {
        panic!("FSL's refusal: {:?}", failed.cause);
    };
    assert!(
        text.starts_with("the analyze source provision did not admit"),
        "{text}"
    );
    assert!(
        !text.contains("Provision("),
        "FSL's Display, not Debug: {text}"
    );
}

/// A stand-in result for a `finite-replay` claim.
fn replayed(truth: Truth, basis: SettlementBasis, record: Option<TerminalRecord>) -> Sentinel {
    let mut result = Sentinel::new("replay", truth, basis);
    result.terminal = record;
    result
}

fn proved_record() -> TerminalRecord {
    TerminalRecord::proved_by_replay(RequestIndex::new(0), BackendId::new(BACKEND_ID), 3)
}

fn assert_proved_terminal_record(record: &TerminalRecord) {
    assert_eq!(record.request_index(), RequestIndex::new(0));
    assert_eq!(record.backend().map(BackendId::as_str), Some(BACKEND_ID));
    assert!(matches!(
        record.value().native_value(),
        TerminalValue::Proved {
            basis: ProofBasis::BoundedComplete { depth: 3 },
            certification: Certification::Certified,
        }
    ));
}

fn standin_outcome(result: Sentinel) -> ProtocolOutcome<Sentinel, support::standin::Bind> {
    let dynamic = Dynamic::with("workflow", 3);
    let mut boundary = Boundary::new();
    serve(
        &mut boundary,
        "backend",
        &[Capability::FiniteReplay],
        always(result),
    );
    dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &request(&dynamic, ProtocolClaimKind::FiniteReplay, &["Head"]),
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    )
}

#[test]
#[trace("TC-178", "FR-303-AC-6")]
fn a_replay_result_without_a_coherent_terminal_record_is_unsupported_or_refused() {
    // The coherent result is carried.
    let carried = standin_outcome(replayed(
        Truth::Satisfied,
        SettlementBasis::ClosedScope,
        Some(proved_record()),
    ));
    assert!(matches!(
        carried,
        ProtocolOutcome::Settled(ClaimSettlement::Result { .. })
    ));
    // No record: the claim settles unsupported with the warning.
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::Unsupported(
        unsupported,
    ))) = standin_outcome(replayed(
        Truth::Satisfied,
        SettlementBasis::ClosedScope,
        None,
    ))
    else {
        panic!("unsupported");
    };
    assert!(matches!(
        unsupported.warnings.as_slice(),
        [Warning::NoRunRecord {
            kind: Capability::FiniteReplay,
            ..
        }]
    ));
    // A record that is not the proved one, a truth or a basis the record does
    // not state, and a witness a replay does not have.
    let declined = TerminalRecord::declined_with(
        RequestIndex::new(0),
        BackendId::new(BACKEND_ID),
        fsl_replay::ProofRefusalCause::InvalidInput,
        fsl_replay::DeclineCode::Fsl(fsl_foundation::Code::InvalidRuntimeInput),
        CatalogCode::new("invalid_runtime_input", "invalid-value"),
    );
    for (what, result, refusal) in [
        (
            "a declined record",
            replayed(
                Truth::Satisfied,
                SettlementBasis::ClosedScope,
                Some(declined),
            ),
            DispositionRefusal::ReplayWithoutItsRecord,
        ),
        (
            "another truth",
            replayed(
                Truth::Violated,
                SettlementBasis::ClosedScope,
                Some(proved_record()),
            ),
            DispositionRefusal::ReplayWithoutItsRecord,
        ),
        (
            "another basis",
            replayed(
                Truth::Satisfied,
                SettlementBasis::Unsettled,
                Some(proved_record()),
            ),
            DispositionRefusal::ReplayWithoutItsRecord,
        ),
        (
            "a witness",
            {
                let dynamic = Dynamic::with("workflow", 3);
                let mut result = replayed(
                    Truth::Satisfied,
                    SettlementBasis::ClosedScope,
                    Some(proved_record()),
                );
                result.witness = Some(support::standin::witness(&dynamic, Vec::new()));
                result
            },
            DispositionRefusal::WitnessWithoutDecisiveBasis,
        ),
    ] {
        let outcome = standin_outcome(result);
        let matches_refusal = matches!(
            (outcome, refusal),
            (
                ProtocolOutcome::Refused(DispositionRefusal::ReplayWithoutItsRecord),
                DispositionRefusal::ReplayWithoutItsRecord,
            ) | (
                ProtocolOutcome::Refused(DispositionRefusal::WitnessWithoutDecisiveBasis),
                DispositionRefusal::WitnessWithoutDecisiveBasis,
            )
        );
        assert!(matches_refusal, "{what}");
    }
}
