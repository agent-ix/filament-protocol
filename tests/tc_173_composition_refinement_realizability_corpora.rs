// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-173: the V1-PROT-028, V1-PROT-029 and V1-PROT-030 corpora of IT-005, each
//! run over real protocols compiled through FSL's checked handoff. No system,
//! subject or guarantee label is built by hand: a transition system comes from
//! FSL's protocol step view, a subject from FSL's `protocol_subject`, and a
//! guarantee's label from the result FSL's engine settled.

mod support {
    pub mod assume_guarantee;
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod projection;
    pub mod realizability;
    pub mod standin;
}

use filament_protocol::assume_guarantee::{AssumeGuaranteeRequest, PremiseList, PremiseLists};
use filament_protocol::closure::AssessmentExecution;
use filament_protocol::composition::{
    Composition, CompositionOutcome, Discharge, DischargedBy, Guarantee, PremiseRef, Unavailable,
    Verdict as ComposedVerdict,
};
use filament_protocol::declarations::Declarations;
use filament_protocol::dispatch::{dispatch_claims, BackendResult, ClaimDisposition, Fragment};
use filament_protocol::engine::EngineResult;
use filament_protocol::refinement::{
    decide, step_system, AssessedSubject, Fault, Party, Refinement, RefinementOutcome,
    RefinementRequest, Side, Undecidable, Verdict,
};
use fsl_analyze::protocol_analysis::ProtocolAnalysisArtifact;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::planner::ClauseForm;
use fsl_replay::protocol_analysis::{AnalysisOutcome, RealizabilityCounterexample};
use fsl_replay::Cancel;
use fsl_replay::{ItemLabel, SettlementBasis, Truth, UnsteppedConstruct};
use ix_trace_rs::trace;
use support::assume_guarantee::{Boundary, Claims, Settled};
use support::limits;
use support::projection::{assessed_root, CANCELLED, PICK};
use support::realizability::{channel, settle as realize, Realizability};

const CHANNELS: [&str; 3] = ["Order", "Pick", "Cancelled"];

// ------------------------------------------------- the reference workflow family

/// `Order`, then `Pick` or `Cancelled`.
fn wide() -> Realizability {
    Realizability::worked(PICK, CANCELLED)
}

/// `Order`, then `Cancelled` or nothing.
fn narrow() -> Realizability {
    Realizability::worked("", CANCELLED)
}

/// `wide` over channels that may lose a message.
fn lossy() -> Realizability {
    Realizability::delivering("at-most-once", "", "", PICK, CANCELLED)
}

/// After `Order`, a loop of `Pick` sends and receives that never ends.
fn spinning() -> Realizability {
    let spin = "repeat Spin by Seller visible () while { true } sequence SpinBody { \
                send PickIt via Pick as (p: PickMsg) { true };\n\
                receive PickedUp via Pick of PickIt as (q: PickMsg) { true }; }";
    Realizability::worked(spin, CANCELLED)
}

/// `wide` with `Warehouse` declared as a replicated role.
fn replicated() -> Realizability {
    let pool = "role Warehouse each M::Depot from depots max 2 lifetime workflow;\n";
    Realizability::delivering("exactly-once-premise", pool, "", PICK, CANCELLED)
}

/// `wide` with a channel of symbolic capacity beside the others.
fn symbolic() -> Realizability {
    let sym = "channel Sym from Buyer to Seller carries Ack ordering unordered \
               delivery exactly-once-premise capacity symbolic(Bound) overflow reject;\n";
    Realizability::worked_with(sym, PICK, CANCELLED)
}

/// `Pick` and `Cancelled` sent from different roles into one channel, so that
/// the uninformed `Warehouse` cannot tell the branches apart.
fn incompatible_merge() -> Realizability {
    let extra = channel("Ready", "Warehouse", "Seller", "PickMsg");
    let ship = "send R1 via Ready as (r1: PickMsg) { true };\n\
        receive R1r via Ready of R1 as (s1: PickMsg) { true };";
    let cancel = "send R2 via Ready as (r2: PickMsg) { true };\n\
        receive R2r via Ready of R2 as (s2: PickMsg) { true };";
    Realizability::worked_with(&extra, ship, cancel)
}

// ------------------------------------------------------------ refinement corpus

fn fragment(of: &Realizability, names: &[&str]) -> Fragment {
    Fragment {
        channels: names.iter().map(|n| of.named("channel", n)).collect(),
        roles: Vec::new(),
    }
}

fn side(
    of: &Realizability,
    fragment: &Fragment,
    context: &mut fsl_eval::context::EvalContext<'_>,
) -> Side {
    Side {
        node: of.clause().clone(),
        system: step_system(
            of.package(),
            of.clause(),
            &of.subject(),
            fragment,
            4096,
            context,
        ),
    }
}

fn asked_over(
    implementation: &Realizability,
    specification: &Realizability,
    names: &[&str],
) -> RefinementRequest {
    let fragment = fragment(implementation, names);
    let draft = assessed_root();
    let owner = support::limits::Owner::new(Cancel::new());
    let mut context = owner.context();
    RefinementRequest {
        implementation: side(implementation, &fragment, &mut context),
        specification: side(specification, &fragment, &mut context),
        fragment,
        assumptions: Vec::new(),
        sources: vec![implementation.clause().clone()],
        max_states: 100_000,
        assessed_root: AssessedSubject {
            observation: draft.observation,
            object: draft.object,
        },
    }
}

fn components<'a>(
    implementation: &'a Realizability,
    specification: &'a Realizability,
) -> [&'a Declarations; 2] {
    [
        implementation.linked().declarations(),
        specification.linked().declarations(),
    ]
}

/// What a corpus case is expected to decide.
enum Expect {
    Refines,
    ExtraTrace,
    Deadlock,
    Divergence,
    Unsupported,
    Incomplete,
}

struct RefinementCase {
    name: &'static str,
    implementation: fn() -> Realizability,
    specification: fn() -> Realizability,
    /// The channels of the claim's fragment.
    channels: &'static [&'static str],
    /// A role of the implementation the fragment names.
    role: Option<&'static str>,
    max_states: Option<usize>,
    expect: Expect,
}

const REFINEMENT_CORPUS: [RefinementCase; 7] = [
    RefinementCase {
        name: "narrow refines wide",
        implementation: narrow,
        specification: wide,
        channels: &CHANNELS,
        role: None,
        max_states: None,
        expect: Expect::Refines,
    },
    RefinementCase {
        name: "wide has an extra trace over narrow",
        implementation: wide,
        specification: narrow,
        channels: &CHANNELS,
        role: None,
        max_states: None,
        expect: Expect::ExtraTrace,
    },
    RefinementCase {
        name: "lossy at-most-once deadlocks where wide continues",
        implementation: lossy,
        specification: wide,
        channels: &CHANNELS,
        role: None,
        max_states: None,
        expect: Expect::Deadlock,
    },
    RefinementCase {
        name: "a hidden loop diverges where narrow stops",
        implementation: spinning,
        specification: narrow,
        channels: &["Order"],
        role: None,
        max_states: None,
        expect: Expect::Divergence,
    },
    RefinementCase {
        name: "a replicated role in the fragment is unsupported",
        implementation: replicated,
        specification: wide,
        channels: &CHANNELS,
        role: Some("Warehouse"),
        max_states: None,
        expect: Expect::Unsupported,
    },
    RefinementCase {
        name: "a channel of symbolic capacity in the fragment is unsupported",
        implementation: symbolic,
        specification: wide,
        channels: &["Order", "Pick", "Cancelled", "Sym"],
        role: None,
        max_states: None,
        expect: Expect::Unsupported,
    },
    RefinementCase {
        name: "a bound below the explored states is incomplete",
        implementation: wide,
        specification: wide,
        channels: &CHANNELS,
        role: None,
        max_states: Some(1),
        expect: Expect::Incomplete,
    },
];

/// The corpus case called `name`.
fn case_named(name: &str) -> &'static RefinementCase {
    REFINEMENT_CORPUS
        .iter()
        .find(|case| case.name == name)
        .unwrap_or_else(|| panic!("no refinement case {name}"))
}

/// A case built into its two real protocols and its request.
fn built(case: &RefinementCase) -> (Realizability, Realizability, RefinementRequest) {
    let (implementation, specification) = ((case.implementation)(), (case.specification)());
    let mut request = asked_over(&implementation, &specification, case.channels);
    if let Some(role) = case.role {
        request.fragment.roles = vec![implementation.named("role", role)];
    }
    if let Some(bound) = case.max_states {
        request.max_states = bound;
    }
    (implementation, specification, request)
}

fn decided(
    implementation: &Realizability,
    specification: &Realizability,
    request: &RefinementRequest,
) -> Refinement {
    let owner = support::limits::Owner::new(Cancel::new());
    let context = owner.context();
    match decide(
        &components(implementation, specification),
        request,
        &context,
    ) {
        RefinementOutcome::Decided(found) => found,
        other => panic!("not decided: {other:?}"),
    }
}

/// The outcome the dispatcher settles for `request`, beside a conformance
/// result that must stay as it was.
fn assert_dispatched_matches(
    implementation: &Realizability,
    specification: &Realizability,
    request: &RefinementRequest,
    expected: &Refinement,
    admission: &mut OutputAdmission,
    cancel: &Cancel,
) {
    let owner = support::limits::Owner::new(cancel.clone());
    let mut context = owner.context();
    let settled: Vec<Settled> = dispatch_claims(
        &mut Boundary::new(),
        implementation.linked().declarations(),
        &components(implementation, specification),
        &[
            Claims::GlobalConformance("conformant"),
            Claims::Refinement(request.clone()),
        ],
        admission,
        fsl_replay::CertificationPolicy::AdmitAny,
        &mut context,
    );
    assert!(matches!(
        &settled[0],
        ClaimDisposition::GlobalConformance("conformant")
    ));
    match &settled[1] {
        ClaimDisposition::Refinement(RefinementOutcome::Decided(found)) => {
            assert_eq!(found.request, expected.request);
            assert_eq!(found.undecidable, expected.undecidable);
            assert_eq!(found.counterexamples, expected.counterexamples);
            assert_eq!(found.stronger_assumptions, expected.stronger_assumptions);
            assert_eq!(found.explored, expected.explored);
            assert_eq!(found.complete, expected.complete);
            assert_eq!(found.verdict(), expected.verdict());
            let wire = |witness: &fsl_replay::RefinementWitness| {
                witness
                    .to_bytes()
                    .expect("the witness has a wire projection")
            };
            assert_eq!(
                found.witness.as_ref().map(wire),
                expected.witness.as_ref().map(wire)
            );
        }
        other => panic!("not a refinement disposition: {other:?}"),
    }
}

fn has_fault(found: &Refinement, wanted: impl Fn(&Fault) -> bool) -> bool {
    found.counterexamples.iter().any(|c| wanted(&c.fault))
}

#[test]
#[trace("TC-173", "FR-301-AC-3")]
#[ignore = "QSL-4632: FSL 4,096-state step-view limit; returns at the cohort repin"]
fn each_refinement_case_of_the_reference_workflow_family_is_decided_alike_by_decide_and_dispatch() {
    for case in &REFINEMENT_CORPUS {
        let (implementation, specification, request) = built(case);
        let found = decided(&implementation, &specification, &request);
        let mut admission = OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 1_000_000,
        });
        let cancel = Cancel::new();
        assert_dispatched_matches(
            &implementation,
            &specification,
            &request,
            &found,
            &mut admission,
            &cancel,
        );
        let (verdict, execution, truth, basis) = match case.expect {
            Expect::Refines => (
                Verdict::Refines,
                AssessmentExecution::Completed,
                Truth::Satisfied,
                SettlementBasis::ClosedScope,
            ),
            Expect::ExtraTrace | Expect::Deadlock | Expect::Divergence => (
                Verdict::Refuted,
                AssessmentExecution::Completed,
                Truth::Violated,
                SettlementBasis::DecisiveCounterexample,
            ),
            Expect::Unsupported => (
                Verdict::Unsupported,
                AssessmentExecution::Unsupported,
                Truth::Unavailable,
                SettlementBasis::Unavailable,
            ),
            Expect::Incomplete => (
                Verdict::Incomplete,
                AssessmentExecution::ResourceIncomplete,
                Truth::Unavailable,
                SettlementBasis::Unavailable,
            ),
        };
        assert_eq!(
            (
                found.verdict(),
                found.execution(),
                found.truth(),
                found.basis()
            ),
            (verdict, execution, truth, basis),
            "{}: {found:?}",
            case.name
        );
    }
}

#[test]
#[trace("TC-173", "FR-202-AC-1")]
fn the_extra_trace_case_carries_a_replayable_pair_of_runs() {
    let case = case_named("wide has an extra trace over narrow");
    let (implementation, specification, request) = built(case);
    let found = decided(&implementation, &specification, &request);
    assert!(has_fault(&found, |f| matches!(f, Fault::ExtraTrace { .. })));
    for counter in &found.counterexamples {
        assert!(
            limits::replay_counterexample(counter, &request),
            "{counter:?}"
        );
    }
    // The same counterexample does not replay against the narrow claim's
    // reverse: the specification is the wide protocol there and accepts it.
    let reversed = asked_over(&specification, &implementation, &CHANNELS);
    for counter in &found.counterexamples {
        assert!(
            !limits::replay_counterexample(counter, &reversed),
            "{counter:?}"
        );
    }
}

#[test]
#[trace("TC-173", "FR-202-AC-2")]
fn the_deadlock_case_carries_a_replayable_pair_of_runs() {
    let (implementation, specification, request) = built(case_named(
        "lossy at-most-once deadlocks where wide continues",
    ));
    let found = decided(&implementation, &specification, &request);
    assert!(has_fault(&found, |f| *f == Fault::Deadlock), "{found:?}");
    for counter in found
        .counterexamples
        .iter()
        .filter(|c| c.fault == Fault::Deadlock)
    {
        assert!(limits::replay_counterexample(counter, &request));
    }
}

#[test]
#[trace("TC-173", "FR-202-AC-3")]
#[ignore = "QSL-4632: FSL 4,096-state step-view limit; returns at the cohort repin"]
fn the_divergence_case_carries_a_replayable_lasso_of_hidden_steps() {
    let (implementation, specification, request) =
        built(case_named("a hidden loop diverges where narrow stops"));
    let found = decided(&implementation, &specification, &request);
    let [counter] = found.counterexamples.as_slice() else {
        panic!("one counterexample: {:?}", found.counterexamples);
    };
    let Fault::Divergence { lasso } = &counter.fault else {
        panic!("a divergence: {counter:?}");
    };
    assert!(!lasso.is_empty());
    assert!(limits::replay_counterexample(counter, &request));
}

#[test]
#[trace("TC-173", "FR-301-AC-2")]
fn the_unsupported_case_names_the_replicated_role_and_invents_no_counterexample() {
    let (implementation, specification, request) = built(case_named(
        "a replicated role in the fragment is unsupported",
    ));
    let warehouse = implementation.named("role", "Warehouse");
    let found = decided(&implementation, &specification, &request);
    assert_eq!(
        found.undecidable,
        vec![
            Undecidable::DynamicRole(warehouse.clone()),
            Undecidable::Construct(
                Party::Implementation,
                UnsteppedConstruct::ReplicatedRole(warehouse)
            ),
        ]
    );
    assert!(found.counterexamples.is_empty());
}

#[test]
#[trace("TC-173", "FR-301-AC-2")]
fn the_symbolic_capacity_case_names_the_channel_and_invents_no_counterexample() {
    let (implementation, specification, request) = built(case_named(
        "a channel of symbolic capacity in the fragment is unsupported",
    ));
    let found = decided(&implementation, &specification, &request);
    assert!(found.undecidable.contains(&Undecidable::UnboundedQueue(
        implementation.named("channel", "Sym")
    )));
    assert!(found.counterexamples.is_empty());
}

#[test]
#[trace("TC-173", "FR-301-AC-4")]
fn a_counterexample_found_before_the_bound_still_refutes() {
    let (implementation, specification, mut request) =
        built(case_named("wide has an extra trace over narrow"));
    let full = decided(&implementation, &specification, &request);
    assert!(full.complete);
    request.max_states = full.explored - 4;
    let cut = decided(&implementation, &specification, &request);
    assert!(!cut.complete);
    assert_eq!(cut.verdict(), Verdict::Refuted);
}

#[test]
#[trace("TC-173", "FR-301-AC-4")]
fn the_incomplete_case_refines_once_its_bound_is_lifted() {
    let case = case_named("a bound below the explored states is incomplete");
    let (implementation, specification, mut request) = built(case);
    assert_eq!(
        decided(&implementation, &specification, &request).verdict(),
        Verdict::Incomplete
    );
    request.max_states = 100_000;
    assert_eq!(
        decided(&implementation, &specification, &request).verdict(),
        Verdict::Refines
    );
}

// ----------------------------------------------------------- realizability corpus

struct RealizabilityCase {
    name: &'static str,
    fixture: fn() -> Realizability,
    truth: Truth,
    basis: SettlementBasis,
    /// Whether the refutation is the lossy channels' environment defeat
    /// rather than indistinguishable histories.
    environment_defeat: bool,
}

const REALIZABILITY_CORPUS: [RealizabilityCase; 4] = [
    RealizabilityCase {
        name: "each role distinguishes the branches",
        fixture: wide,
        truth: Truth::Satisfied,
        basis: SettlementBasis::ClosedScope,
        environment_defeat: false,
    },
    RealizabilityCase {
        name: "lossy delivery defeats realizability",
        fixture: lossy,
        truth: Truth::Violated,
        basis: SettlementBasis::DecisiveCounterexample,
        environment_defeat: true,
    },
    RealizabilityCase {
        name: "a hidden choice is violated",
        fixture: || Realizability::worked(PICK, ""),
        truth: Truth::Violated,
        basis: SettlementBasis::DecisiveCounterexample,
        environment_defeat: false,
    },
    RealizabilityCase {
        name: "an incompatible merge is violated",
        fixture: incompatible_merge,
        truth: Truth::Violated,
        basis: SettlementBasis::DecisiveCounterexample,
        environment_defeat: false,
    },
];

fn settled_truth(result: &EngineResult) -> (Truth, SettlementBasis) {
    (result.truth(), result.basis())
}

#[test]
#[trace("TC-173", "FR-150-AC-17")]
fn each_realizability_case_settles_on_the_real_engine_and_carries_the_witness_unchanged() {
    for case in &REALIZABILITY_CORPUS {
        let fixture = (case.fixture)();
        let mut admission = OutputAdmission::new(OutputAdmissionLimits {
            projected_nodes: 1_000_000,
        });
        let cancel = Cancel::new();
        let result = realize(
            &fixture,
            &mut admission,
            fsl_replay::CertificationPolicy::AdmitAny,
            &cancel,
        );
        assert_eq!(
            settled_truth(&result),
            (case.truth, case.basis),
            "{}",
            case.name
        );
        let found = result
            .artifact()
            .and_then(ProtocolAnalysisArtifact::realizability_outcome)
            .expect("a realizability result");
        match (found, case.truth, case.environment_defeat) {
            (AnalysisOutcome::Proved(_), Truth::Satisfied, _) => {
                assert!(result.witness().is_none(), "{}", case.name);
            }
            (
                AnalysisOutcome::Refuted(RealizabilityCounterexample::EnvironmentDefeat {
                    separating_witness,
                    ..
                }),
                Truth::Violated,
                true,
            )
            | (
                AnalysisOutcome::Refuted(RealizabilityCounterexample::IndistinguishableHistories {
                    separating_witness,
                    ..
                }),
                Truth::Violated,
                false,
            ) => {
                let mut admission = OutputAdmission::new(OutputAdmissionLimits {
                    projected_nodes: 1_000_000,
                });
                let owner = support::limits::Owner::new(Cancel::new());
                assert!(
                    result
                        .run_record()
                        .expect("the protocol record")
                        .witness_is(
                            separating_witness,
                            &mut admission,
                            owner.bounds(),
                            owner.storage(),
                        )
                        .expect("witness comparison is admitted"),
                    "{}",
                    case.name
                );
            }
            (other, _, _) => panic!("{}: unexpected outcome {other:?}", case.name),
        }
    }
}

// ------------------------------------------------------------- composition corpus

type Request = AssumeGuaranteeRequest<filament_contract_model::CheckedNodeId>;

/// FSL's label for the result the real engine settled.
fn label_of(
    fixture: &Realizability,
    admission: &mut OutputAdmission,
    cancel: &Cancel,
) -> ItemLabel {
    let settled = realize(
        fixture,
        admission,
        fsl_replay::CertificationPolicy::AdmitAny,
        cancel,
    );
    let settlement = settled
        .settlement()
        .expect("a realizability result has FSL's settlement");
    ItemLabel::of(&settlement.value)
}

/// Three real components, each a protocol of its own name (`FlowA`, `FlowB`,
/// `FlowC`) compiled by FSL's writer and linked, so their clause nodes differ, each declaring channels of its own that serve as guarantee and
/// assumption identities. A and B are realizable; C hides a choice.
struct Components {
    a: Realizability,
    b: Realizability,
    c: Realizability,
}

fn extra(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| channel(name, "Buyer", "Seller", "Ack"))
        .collect()
}

fn components_of_three() -> Components {
    Components {
        a: Realizability::worked_as("FlowA", &extra(&["GuaranteeA", "EnvA"]), PICK, CANCELLED),
        b: Realizability::worked_as("FlowB", &extra(&["GuaranteeB", "FairB"]), PICK, CANCELLED),
        c: Realizability::worked_as("FlowC", &extra(&["GuaranteeC", "Stronger"]), PICK, ""),
    }
}

impl Components {
    fn node(&self, name: &str) -> filament_contract_model::CheckedNodeId {
        let owner = match name {
            "GuaranteeA" | "EnvA" => &self.a,
            "GuaranteeB" | "FairB" => &self.b,
            _ => &self.c,
        };
        owner.named("channel", name)
    }

    fn guarantee(
        &self,
        name: &str,
        form: ClauseForm,
        uses: &[&str],
        admission: &mut OutputAdmission,
        cancel: &Cancel,
    ) -> Guarantee {
        let owner = match name {
            "GuaranteeA" => &self.a,
            "GuaranteeB" => &self.b,
            _ => &self.c,
        };
        Guarantee {
            id: self.node(name),
            form,
            // FSL's label for the realizability of the component that
            // owns the guarantee, as the real engine settled it.
            label: label_of(owner, admission, cancel),
            uses: uses.iter().map(|used| self.node(used)).collect(),
        }
    }

    /// A relies on nothing but its environment; B relies on A's guarantee and
    /// its own fairness assumption.
    fn request(&self, admission: &mut OutputAdmission, cancel: &Cancel) -> Request {
        Request {
            fragment: Fragment {
                channels: vec![self.a.named("channel", "Order")],
                roles: Vec::new(),
            },
            subjects: vec![self.a.clause().clone(), self.b.clause().clone()],
            assumptions: vec![self.node("EnvA"), self.node("FairB")],
            premises: PremiseLists {
                environment: vec![self.node("EnvA")],
                relies: vec![self.node("GuaranteeA")],
                liveness_dependencies: vec![self.node("GuaranteeB")],
                fairness: vec![self.node("FairB")],
            },
            guarantees: vec![
                self.guarantee(
                    "GuaranteeA",
                    ClauseForm::Safety,
                    &["EnvA"],
                    admission,
                    cancel,
                ),
                self.guarantee(
                    "GuaranteeB",
                    ClauseForm::Liveness,
                    &["GuaranteeA", "FairB"],
                    admission,
                    cancel,
                ),
            ],
            sources: vec![self.a.clause().clone()],
        }
    }

    fn compose(
        &self,
        asked: &Request,
        admission: &mut OutputAdmission,
        cancel: &Cancel,
    ) -> Composition<filament_contract_model::CheckedNodeId> {
        let declarations = [
            self.a.linked().declarations(),
            self.b.linked().declarations(),
            self.c.linked().declarations(),
        ];
        let owner = support::limits::Owner::new(cancel.clone());
        let mut context = owner.context();
        let settled: Vec<Settled> = dispatch_claims(
            &mut Boundary::new(),
            self.a.linked().declarations(),
            &declarations,
            &[Claims::Composition(asked.clone())],
            admission,
            fsl_replay::CertificationPolicy::AdmitAny,
            &mut context,
        );
        match settled.into_iter().next() {
            Some(ClaimDisposition::Composition(CompositionOutcome::Decided(found))) => found,
            other => panic!("not decided: {other:?}"),
        }
    }
}

#[test]
#[trace("TC-173", "FR-150-AC-16")]
fn the_guarantee_labels_come_from_the_real_engine_results_of_the_components() {
    let parts = components_of_three();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let cancel = Cancel::new();
    assert_eq!(
        label_of(&parts.a, &mut admission, &cancel),
        ItemLabel::Proved
    );
    assert_eq!(
        label_of(&parts.b, &mut admission, &cancel),
        ItemLabel::Proved
    );
    assert_eq!(
        label_of(&parts.c, &mut admission, &cancel),
        ItemLabel::Refuted
    );
}

#[test]
#[trace("TC-173", "FR-200-AC-1")]
fn real_components_whose_premises_are_all_discharged_compose_to_proved() {
    let parts = components_of_three();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let cancel = Cancel::new();
    let asked = parts.request(&mut admission, &cancel);
    let found = parts.compose(&asked, &mut admission, &cancel);
    assert_eq!(found.verdict(), ComposedVerdict::Proved, "{found:?}");
    let discharge = |list, by| Discharge {
        premise: PremiseRef { list, index: 0 },
        by,
    };
    assert_eq!(
        found.discharges,
        vec![
            discharge(
                PremiseList::Environment,
                DischargedBy::Assumption(parts.node("EnvA"))
            ),
            discharge(
                PremiseList::Relies,
                DischargedBy::Guarantee(parts.node("GuaranteeA"))
            ),
            discharge(
                PremiseList::LivenessDependencies,
                DischargedBy::Guarantee(parts.node("GuaranteeB"))
            ),
            discharge(
                PremiseList::Fairness,
                DischargedBy::Assumption(parts.node("FairB"))
            ),
        ]
    );
    assert!(found.undischarged.is_empty());
    assert!(found.counterexamples.is_empty());
    assert_eq!(found.binding.request, asked);
}

#[test]
#[trace("TC-173", "FR-200-AC-6")]
fn a_relied_on_guarantee_whose_real_label_is_not_proved_leaves_the_composition_unproved() {
    let parts = components_of_three();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let cancel = Cancel::new();
    // Each label is the one FSL's engine settles for a real component.
    let labels = [
        (
            label_of(&Realizability::worked(PICK, ""), &mut admission, &cancel),
            ItemLabel::Refuted,
        ),
        (
            label_of(&replicated(), &mut admission, &cancel),
            ItemLabel::Unsupported,
        ),
        (
            label_of(&wide().with_depth(1), &mut admission, &cancel),
            ItemLabel::Inconclusive,
        ),
    ];
    for (label, expected) in labels {
        assert_eq!(label, expected);
        let mut asked = parts.request(&mut admission, &cancel);
        asked.guarantees[0].label = label;
        let found = parts.compose(&asked, &mut admission, &cancel);
        assert_eq!(found.verdict(), ComposedVerdict::Unproved, "{expected:?}");
        assert_ne!(found.truth(), Truth::Satisfied);
        assert!(
            found
                .undischarged
                .iter()
                .any(|u| u.why == Unavailable::NotProved(expected)),
            "{expected:?}: {found:?}"
        );
    }
}

#[test]
#[trace("TC-173", "FR-203-AC-1")]
fn real_components_that_prove_each_other_in_a_cycle_compose_to_circular() {
    let parts = components_of_three();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let cancel = Cancel::new();
    let mut asked = parts.request(&mut admission, &cancel);
    asked.guarantees = vec![
        parts.guarantee(
            "GuaranteeA",
            ClauseForm::Safety,
            &["GuaranteeB"],
            &mut admission,
            &cancel,
        ),
        parts.guarantee(
            "GuaranteeB",
            ClauseForm::Liveness,
            &["GuaranteeA"],
            &mut admission,
            &cancel,
        ),
    ];
    let found = parts.compose(&asked, &mut admission, &cancel);
    assert_eq!(found.verdict(), ComposedVerdict::Circular, "{found:?}");
    assert_ne!(found.truth(), Truth::Satisfied);
    // One cycle of the two, in node order.
    let mut members = vec![parts.node("GuaranteeA"), parts.node("GuaranteeB")];
    members.sort();
    assert_eq!(found.cycles, vec![members]);

    // A guarantee that uses itself is a cycle of one.
    let mut own = parts.request(&mut admission, &cancel);
    own.guarantees[0].uses.push(parts.node("GuaranteeA"));
    let found = parts.compose(&own, &mut admission, &cancel);
    assert_eq!(found.verdict(), ComposedVerdict::Circular, "{found:?}");
    assert_eq!(found.cycles, vec![vec![parts.node("GuaranteeA")]]);
}

#[test]
#[trace("TC-173", "FR-204-AC-8")]
fn a_proof_resting_on_an_assumption_the_request_did_not_offer_is_incompatible_with_a_replayable_counterexample(
) {
    let parts = components_of_three();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let cancel = Cancel::new();
    let mut asked = parts.request(&mut admission, &cancel);
    asked.guarantees[0].uses.push(parts.node("Stronger"));
    let found = parts.compose(&asked, &mut admission, &cancel);
    assert_eq!(found.verdict(), ComposedVerdict::Incompatible, "{found:?}");
    // The relied-on guarantee and the liveness dependency that uses it each
    // rest on the unoffered assumption.
    assert_eq!(
        found.counterexamples.len(),
        2,
        "{:?}",
        found.counterexamples
    );
    let mut offered = asked.clone();
    offered.assumptions.push(parts.node("Stronger"));
    for counter in &found.counterexamples {
        assert_eq!(counter.unoffered(), Some(&parts.node("Stronger")));
        assert!(counter.replay(&asked));
        // Offering the stronger assumption removes the counterexample.
        assert!(!counter.replay(&offered));
    }
    assert_eq!(
        parts.compose(&offered, &mut admission, &cancel).verdict(),
        ComposedVerdict::Proved
    );
}

#[test]
#[trace("TC-173", "FR-204-AC-11")]
fn the_verdict_and_counterexample_do_not_depend_on_the_order_of_guarantees_or_components() {
    let parts = components_of_three();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let cancel = Cancel::new();
    let mut asked = parts.request(&mut admission, &cancel);
    asked.guarantees[0].uses.push(parts.node("Stronger"));
    let found = parts.compose(&asked, &mut admission, &cancel);
    let mut reversed = asked.clone();
    reversed.guarantees.reverse();
    reversed.subjects.reverse();
    for guarantee in &mut reversed.guarantees {
        guarantee.uses.reverse();
    }
    assert_ne!(reversed.subjects, asked.subjects);
    let again = parts.compose(&reversed, &mut admission, &cancel);
    assert_eq!(again.verdict(), found.verdict());
    assert_eq!(again.counterexamples, found.counterexamples);
    // The proved case is order independent too.
    let proved = parts.request(&mut admission, &cancel);
    let mut shuffled = proved.clone();
    shuffled.guarantees.reverse();
    assert_eq!(
        parts.compose(&shuffled, &mut admission, &cancel).verdict(),
        ComposedVerdict::Proved
    );
}

#[test]
#[trace("TC-173", "FR-204-AC-11")]
fn a_counterexample_is_still_found_through_an_unproved_or_cycle_member_guarantee() {
    let parts = components_of_three();
    let mut admission = OutputAdmission::new(OutputAdmissionLimits {
        projected_nodes: 1_000_000,
    });
    let cancel = Cancel::new();
    let mut asked = parts.request(&mut admission, &cancel);
    asked.guarantees[0].uses.push(parts.node("Stronger"));
    let found = parts.compose(&asked, &mut admission, &cancel);
    assert_eq!(found.verdict(), ComposedVerdict::Incompatible);

    // The relied-on guarantee is not proved.
    let mut unproved = asked.clone();
    unproved.guarantees[0].label = label_of(&wide().with_depth(1), &mut admission, &cancel);
    assert_ne!(unproved.guarantees[0].label, ItemLabel::Proved);
    let again = parts.compose(&unproved, &mut admission, &cancel);
    assert_eq!(again.verdict(), ComposedVerdict::Incompatible, "{again:?}");
    assert_eq!(again.counterexamples, found.counterexamples);

    // The relied-on guarantee is a cycle member: B uses A, A now uses B.
    let mut cyclic = asked.clone();
    cyclic.guarantees[0].uses.push(parts.node("GuaranteeB"));
    let again = parts.compose(&cyclic, &mut admission, &cancel);
    // The cycle reads as circular, and the counterexample is kept beside it.
    assert!(!again.cycles.is_empty(), "{again:?}");
    assert_eq!(again.verdict(), ComposedVerdict::Circular, "{again:?}");
    assert!(!again.counterexamples.is_empty());
    for counter in &again.counterexamples {
        assert_eq!(counter.unoffered(), Some(&parts.node("Stronger")));
        assert!(counter.replay(&cyclic));
    }
}
