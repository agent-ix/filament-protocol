// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-301, FR-202, FR-204: the protocol refinement decision procedure
//! (ADR-010 Decision 6).
//!
//! This library decides whether an implementation protocol refines a
//! specification protocol, each a finite [`TransitionSystem`] derived from FSL's
//! view of the checked protocol. The
//! decision is over observable traces, hiding the internal steps:
//!
//! - **Extra traces.** The implementation has an observable trace the
//!   specification does not allow.
//! - **Deadlock.** The implementation reaches a non-final state with no step
//!   at all while the specification, after the same observable trace, can
//!   still continue and none of the specification states reached is itself
//!   stuck in a non-final state (an implementation that follows such a
//!   branch refines the specification).
//! - **Divergence.** The implementation can take internal steps forever after
//!   an observable trace after which the specification cannot.
//! - **Stronger assumptions.** Either system rests on an assumption the request
//!   did not offer.
//! - **Unsupported dynamics.** A replicated role, a symbolic queue capacity or
//!   a construct the system builder could not step in the fragment is never
//!   decided: the claim never refines (FSL FR-148's rule for what it cannot
//!   decide).
//!
//! The specification side is explored by subset construction over its
//! internal-step closure, so a specification that is nondeterministic or takes
//! internal steps of its own is judged correctly. Every finding is kept beside
//! the verdict, and the findings depend on neither the order of the transitions
//! nor the order of any list.
//!
//! The transition system is this library's own small type, derived from FSL's
//! read-only protocol step view (FSL FR-578) by [`TransitionSystem::from_view`]
//! and [`step_system`], the only ways to get one. Which steps are observable is
//! this library's to define (FR-301): a `send` or `receive` on a channel of the
//! claim's fragment is observable, labelled by the channel's checked node and
//! by send or receive; every other step is hidden. Atomic and temporal obligations stay FSL's and are not evaluated
//! here.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use filament_contract_model::{CheckedNodeId, CheckedNodePathSegment, CheckedPackageV2};
use filament_exact::{Needed, ObjectReference, PhysicalStop, Stop, StorageLease};
use filament_semantic_value::value_path::ObservationIdentity;
use fsl_analyze::protocol_analysis::protocol_step_view;
use fsl_eval::context::EvalContext;
use fsl_eval::model_subject::ProtocolSubject;
use fsl_eval::simulation::protocol::StepKind;
use fsl_foundation::stop_record::StopRecord;
use fsl_foundation::value_wire::ValueWireError;
use fsl_package::wire_id::WireGraph;
use fsl_package::RoleReplication;
use fsl_replay::protocol_analysis::{AssessedRoot, AssessedRootDraft};
use fsl_replay::{
    CauseCodecError, ProtocolStepView, ProtocolSteps, RefinementWitness, RefinementWitnessError,
    SettlementBasis, StateIndex, Truth, UnsteppedConstruct,
};
use ix_trace_rs::implements;

use crate::assume_guarantee::{bind_fragment, owner};
use crate::closure::AssessmentExecution;
use crate::declarations::{Capacity, Declarations};
use crate::dispatch::{DispositionRefusal, Fragment};

/// A state of a [`TransitionSystem`], by its index in that system.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct StateId(pub u32);

/// An observable action: a send or a receive on a channel of the claim's
/// fragment (FR-301). A send and a receive on one channel are different
/// actions, so the order in which a channel is written and read is part of the
/// trace.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Action {
    /// The channel's checked node.
    pub channel: CheckedNodeId,
    /// FSL's step kind: [`StepKind::Send`] or [`StepKind::Receive`].
    pub kind: StepKind,
}

/// What a step does.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Label {
    /// An internal step, hidden from the observable trace.
    Internal,
    /// An observable action.
    Observable(Action),
}

/// One step of a transition system.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Transition {
    /// The state it leaves.
    pub from: StateId,
    /// What it does.
    pub label: Label,
    /// The state it reaches.
    pub to: StateId,
}

/// A finite protocol system. The only ways to get one are
/// [`TransitionSystem::from_view`] and [`step_system`]: a system always comes
/// from FSL's view of a checked protocol, never from the caller's statement
/// of it (FR-301).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransitionSystem {
    initial: StateId,
    final_states: Vec<StateId>,
    transitions: Vec<Transition>,
    assumptions: Vec<CheckedNodeId>,
    unsupported: Vec<UnsteppedConstruct>,
    incomplete: Option<String>,
    stopped: Option<Stopped>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Stopped {
    stop: Option<Stop>,
    record: Box<StopRecord>,
}

enum SystemBuildFailure {
    Stopped(Stop),
    Incomplete(&'static str),
}

impl TransitionSystem {
    /// The initial state.
    #[must_use]
    pub fn initial(&self) -> StateId {
        self.initial
    }

    /// The states in which the protocol may legitimately stop.
    #[must_use]
    pub fn final_states(&self) -> &[StateId] {
        &self.final_states
    }

    /// The steps.
    #[must_use]
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// The assumptions the system's behaviour rests on.
    #[must_use]
    pub fn assumptions(&self) -> &[CheckedNodeId] {
        &self.assumptions
    }

    /// The constructs the builder could not step, as FSL names them.
    #[must_use]
    pub fn unsupported(&self) -> &[UnsteppedConstruct] {
        &self.unsupported
    }

    /// Why the builder produced no system when FSL's view stopped (a bound, an
    /// undetermined state, a refused read); `None` for a built system. A
    /// system with a reason holds no steps and is never explored.
    #[must_use]
    pub fn incomplete(&self) -> Option<&str> {
        self.incomplete.as_deref()
    }

    /// The system of FSL's step view `view` of the protocol in `package`, with
    /// the steps observable that send or receive on a channel in `observed`
    /// (FR-301). Every other step is internal.
    ///
    /// A view that holds unsupported constructs gives a system that names
    /// them and has no step. A multi-state initial set gets one extra
    /// internal start state that steps to each. The assumptions are the
    /// directly required temporal clauses; the protocol's own scheduler and
    /// memory fairness are not claim assumptions.
    #[must_use]
    pub fn from_view(
        package: &CheckedPackageV2,
        view: ProtocolStepView,
        observed: &[CheckedNodeId],
        context: &EvalContext<'_>,
    ) -> Self {
        let held = |unsupported, incomplete| Self {
            initial: StateId(0),
            final_states: Vec::new(),
            transitions: Vec::new(),
            assumptions: Vec::new(),
            unsupported,
            incomplete,
            stopped: None,
        };
        match view {
            ProtocolStepView::Unsupported(found) => held(found, None),
            ProtocolStepView::Steps(steps) => {
                match Self::from_steps(package, &steps, observed, context) {
                    Ok(system) => system,
                    Err(SystemBuildFailure::Incomplete(why)) => {
                        held(Vec::new(), Some(why.to_owned()))
                    }
                    Err(SystemBuildFailure::Stopped(stop)) => {
                        match context.portable_stop(stop.clone(), None) {
                            Ok(record) => Self {
                                initial: StateId(0),
                                final_states: Vec::new(),
                                transitions: Vec::new(),
                                assumptions: Vec::new(),
                                unsupported: Vec::new(),
                                incomplete: None,
                                stopped: Some(Stopped {
                                    stop: Some(stop),
                                    record,
                                }),
                            },
                            Err(not_stop) => held(
                                Vec::new(),
                                Some(format!("non-portable kernel outcome: {:?}", not_stop.0)),
                            ),
                        }
                    }
                }
            }
        }
    }

    fn from_steps(
        package: &CheckedPackageV2,
        steps: &ProtocolSteps,
        observed: &[CheckedNodeId],
        context: &EvalContext<'_>,
    ) -> Result<Self, SystemBuildFailure> {
        let id = |at: StateIndex| {
            u32::try_from(at.0)
                .map(StateId)
                .map_err(|_| SystemBuildFailure::Incomplete("a state index is beyond a state id"))
        };
        let mut transitions = Vec::with_capacity(steps.steps.len());
        for step in &steps.steps {
            let communicates = matches!(step.kind, StepKind::Send | StepKind::Receive);
            let label = match &step.channel {
                Some(channel) if communicates && observed.contains(channel) => {
                    Label::Observable(Action {
                        channel: channel.clone(),
                        kind: step.kind,
                    })
                }
                _ => Label::Internal,
            };
            transitions.push(Transition {
                from: id(step.from)?,
                label,
                to: id(step.to)?,
            });
        }
        let initial = match steps.initial.as_slice() {
            [only] => id(*only)?,
            many => {
                let origin = id(StateIndex(steps.states))?;
                for at in many {
                    transitions.push(Transition {
                        from: origin,
                        label: Label::Internal,
                        to: id(*at)?,
                    });
                }
                origin
            }
        };
        let mut assumptions = Vec::new();
        let mut required = steps
            .assumptions
            .iter()
            .filter_map(|held| held.required_temporal.as_ref())
            .peekable();
        if required.peek().is_some() {
            // One wire graph and one key per node, read once for every
            // required clause.
            let nodes = &package.resolved_graph().nodes;
            let graph = WireGraph::new(
                nodes.iter().map(|node| &node.node_id),
                context.bounds(),
                context.builder(),
            )
            .map_err(|error| match error {
                fsl_package::wire_id::WireIdError::Stopped(stop) => {
                    SystemBuildFailure::Stopped(stop)
                }
                _ => SystemBuildFailure::Incomplete("the package has no wire identities"),
            })?;
            let mut keyed = Vec::with_capacity(nodes.len());
            for node in nodes {
                let key = graph
                    .key(&node.node_id, context.bounds(), context.builder())
                    .map_err(|error| match error {
                        fsl_package::wire_id::WireIdError::Stopped(stop) => {
                            SystemBuildFailure::Stopped(stop)
                        }
                        _ => SystemBuildFailure::Incomplete("the package has no wire identities"),
                    })?;
                keyed.push((key, &node.node_id));
            }
            for required in required {
                let (_, clause) = keyed
                    .iter()
                    .find(|(key, _)| *key == required.clause)
                    .ok_or(SystemBuildFailure::Incomplete(
                        "a required temporal clause names no node",
                    ))?;
                assumptions.push((*clause).clone());
            }
        }
        Ok(Self {
            initial,
            final_states: steps
                .final_states
                .iter()
                .map(|at| id(*at))
                .collect::<Result<_, _>>()?,
            transitions,
            assumptions,
            unsupported: Vec::new(),
            incomplete: None,
            stopped: None,
        })
    }
}

/// FSL's step view of the protocol clause `protocol` of `package` over
/// `subject`, as a [`TransitionSystem`] observing the channels of `fragment`
/// (FR-301). FSL's refusal, including more than `max_states` states, gives a
/// system that records why and is never explored: the claim settles
/// `incomplete`, never `refines`.
#[must_use]
pub fn step_system(
    package: &CheckedPackageV2,
    protocol: &CheckedNodeId,
    subject: &ProtocolSubject<'_>,
    fragment: &Fragment,
    max_states: usize,
    context: &mut EvalContext<'_>,
) -> TransitionSystem {
    match protocol_step_view(package, protocol, subject, max_states, context) {
        Ok(view) => TransitionSystem::from_view(package, view, &fragment.channels, context),
        Err(fsl_replay::StepViewRefusal::Stopped(expansion)) => expansion_failure_system(expansion),
        Err(refusal) => TransitionSystem {
            initial: StateId(0),
            final_states: Vec::new(),
            transitions: Vec::new(),
            assumptions: Vec::new(),
            unsupported: Vec::new(),
            incomplete: Some(refusal.to_string()),
            stopped: None,
        },
    }
}

fn expansion_failure_system(expansion: fsl_eval::simulation::ExpansionFailure) -> TransitionSystem {
    let (incomplete, stopped) = match expansion {
        fsl_eval::simulation::ExpansionFailure::Stopped(record) => (
            None,
            Some(Stopped {
                stop: None,
                record: Box::new(record),
            }),
        ),
        other => (Some(other.to_string()), None),
    };
    TransitionSystem {
        initial: StateId(0),
        final_states: Vec::new(),
        transitions: Vec::new(),
        assumptions: Vec::new(),
        unsupported: Vec::new(),
        incomplete,
        stopped,
    }
}

fn stopped_outcome(stopped: &Stopped) -> RefinementOutcome {
    match stopped.stop.clone() {
        Some(stop) => RefinementOutcome::Stopped {
            stop,
            record: stopped.record.clone(),
        },
        None => RefinementOutcome::RecordedStop {
            record: stopped.record.clone(),
        },
    }
}

/// One protocol of a refinement: its checked node and its system.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Side {
    /// The protocol's checked node.
    pub node: CheckedNodeId,
    /// Its system.
    pub system: TransitionSystem,
}

/// Which protocol of a refinement.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Party {
    /// The implementation.
    Implementation,
    /// The specification.
    Specification,
}

/// One requested `refinement` claim: the implementation refines the
/// specification under the offered assumptions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefinementRequest {
    /// The admitted fragment the claim ranges over.
    pub fragment: Fragment,
    /// The implementation protocol.
    pub implementation: Side,
    /// The specification protocol.
    pub specification: Side,
    /// The assumptions the claim is requested under.
    pub assumptions: Vec<CheckedNodeId>,
    /// The source identities the disposition retains (FR-030).
    pub sources: Vec<CheckedNodeId>,
    /// The most product states the decision may explore.
    pub max_states: usize,
    /// The claim's assessed-subject root, the input of the FR-302 witness
    /// this library does not derive. A refuted claim without it is refused.
    pub assessed_root: AssessedSubject,
}

/// The claim's assessed-subject root (FR-302): the observation identity and
/// the declared object FSL's FR-351 record names. Either absent leaves a
/// refuted claim without its witness.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AssessedSubject {
    /// The observation identity.
    pub observation: Option<ObservationIdentity>,
    /// The declared object identity.
    pub object: Option<ObjectReference>,
}

/// Why a claim is not decided.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Undecidable {
    /// The fragment holds a replicated role (dynamic population).
    DynamicRole(CheckedNodeId),
    /// The fragment holds a channel with a symbolic capacity (unbounded).
    UnboundedQueue(CheckedNodeId),
    /// A system's builder could not step this construct.
    Construct(Party, UnsteppedConstruct),
}

/// The side of a counterexample that says what the specification can do.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SpecSide {
    /// The observable trace the implementation run shows, up to the offending
    /// action for an extra trace.
    pub trace: Vec<Action>,
    /// The specification states reachable on that trace, internal steps
    /// included.
    pub reached: BTreeSet<StateId>,
}

/// What went wrong in one counterexample.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Fault {
    /// The run's last step is an observable action the specification cannot
    /// take after `SpecSide::trace`.
    ExtraTrace {
        /// The offending action.
        action: Action,
    },
    /// The run ends in a non-final state with no step, where the specification
    /// can continue.
    Deadlock,
    /// After the run the implementation takes internal steps forever, and the
    /// specification cannot.
    Divergence {
        /// Internal steps from the run's end, the last of which returns to a
        /// state already on the lasso.
        lasso: Vec<Transition>,
    },
}

/// The pair of runs that refutes a refinement: the implementation's and the
/// specification's.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Counterexample {
    /// What went wrong.
    pub fault: Fault,
    /// The implementation run from its initial state.
    pub implementation: Vec<Transition>,
    /// What the specification can do on the same observable trace.
    pub specification: SpecSide,
}

/// A system rests on an assumption the request did not offer (FR-204).
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct StrongerAssumption {
    /// The system that rests on it.
    pub party: Party,
    /// The assumption.
    pub assumption: CheckedNodeId,
    /// The offered side: the request's assumptions.
    pub offered: Vec<CheckedNodeId>,
}

/// The decided refinement: every finding, bound to its request (FR-030).
#[derive(Debug)]
pub struct Refinement {
    /// The request, unchanged.
    pub request: RefinementRequest,
    /// What the procedure could not decide.
    pub undecidable: Vec<Undecidable>,
    /// The extra traces, deadlocks and divergences found.
    pub counterexamples: Vec<Counterexample>,
    /// The assumptions rested on and not offered.
    pub stronger_assumptions: Vec<StrongerAssumption>,
    /// The product states explored.
    pub explored: usize,
    /// Whether the exploration reached every product state.
    pub complete: bool,
    /// The FR-302 trace-position witness of a refuted claim, FSL's own
    /// record; `None` for any other verdict.
    pub witness: Option<RefinementWitness>,
    /// Retained owner charge for the explored graph frontier and findings.
    _storage: Option<StorageLease>,
    /// Retained owner charge for the request and stronger-assumption copies.
    _request_storage: StorageLease,
}

/// What a decided refinement is. The precedence is `Unsupported`, then
/// `Refuted`, then `Incomplete`, then `Refines`, whatever the order of the
/// transitions and of any list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// Every observable trace is allowed, no deadlock or divergence is added
    /// and no assumption is stronger.
    Refines,
    /// A counterexample or a stronger assumption was found.
    Refuted,
    /// The exploration reached its bound before every product state.
    Incomplete,
    /// Something in the claim cannot be decided.
    Unsupported,
}

impl Refinement {
    /// The verdict. `Refines` only when there is no finding of any other kind.
    #[must_use]
    pub fn verdict(&self) -> Verdict {
        if !self.undecidable.is_empty() {
            Verdict::Unsupported
        } else if !self.counterexamples.is_empty() || !self.stronger_assumptions.is_empty() {
            Verdict::Refuted
        } else if !self.complete {
            Verdict::Incomplete
        } else {
            Verdict::Refines
        }
    }

    /// The FR-241 assessment-execution value.
    #[must_use]
    pub fn execution(&self) -> AssessmentExecution {
        match self.verdict() {
            Verdict::Refines | Verdict::Refuted => AssessmentExecution::Completed,
            Verdict::Incomplete => AssessmentExecution::ResourceIncomplete,
            Verdict::Unsupported => AssessmentExecution::Unsupported,
        }
    }

    /// The FR-242 truth: `satisfied` only for [`Verdict::Refines`].
    #[must_use]
    pub fn truth(&self) -> Truth {
        match self.verdict() {
            Verdict::Refines => Truth::Satisfied,
            Verdict::Refuted => Truth::Violated,
            Verdict::Incomplete | Verdict::Unsupported => Truth::Unavailable,
        }
    }

    /// The FR-243 settlement basis.
    #[must_use]
    pub fn basis(&self) -> SettlementBasis {
        match self.verdict() {
            Verdict::Refines => SettlementBasis::ClosedScope,
            Verdict::Refuted => SettlementBasis::DecisiveCounterexample,
            Verdict::Incomplete | Verdict::Unsupported => SettlementBasis::Unavailable,
        }
    }
}

impl Refinement {
    /// The FR-302 trace-position witness of a refuted claim, as FSL's FR-351
    /// record built by [`RefinementWitness::new`] under the claim's assessed
    /// `root`; `None` for any other verdict. Never recomputed from the bytes:
    /// the carried record is FSL's own writer's.
    ///
    /// The deciding element and position come from the shortest
    /// counterexample (ties by the counterexample's own order), so they
    /// depend on neither the order of the transitions nor of any list:
    /// an extra trace is decided by the offending action's channel node at
    /// the offending step's zero-based position in the implementation run; a
    /// deadlock or divergence by the implementation protocol's node at the
    /// run's length. A refutation by a stronger assumption alone is decided
    /// by that assumption at position zero.
    ///
    /// # Errors
    ///
    /// [`RefinementWitnessError`] when FSL cannot write the record.
    fn derive_witness(
        &self,
        root: &AssessedRoot,
        context: &EvalContext<'_>,
    ) -> Result<Option<RefinementWitness>, RefinementWitnessError> {
        if self.verdict() != Verdict::Refuted {
            return Ok(None);
        }
        let (deciding, position) = match self
            .counterexamples
            .iter()
            .min_by_key(|found| (found.implementation.len(), *found))
        {
            Some(Counterexample {
                fault: Fault::ExtraTrace { action },
                implementation,
                ..
            }) => (&action.channel, implementation.len().saturating_sub(1)),
            Some(Counterexample { implementation, .. }) => {
                (&self.request.implementation.node, implementation.len())
            }
            None => match self.stronger_assumptions.first() {
                Some(stronger) => (&stronger.assumption, 0),
                None => return Ok(None),
            },
        };
        RefinementWitness::new(
            root,
            deciding,
            position,
            context.bounds(),
            context.builder(),
        )
        .map(Some)
    }
}

/// The settlement of one refinement claim.
// One outcome per requested claim, held briefly; boxing would only hide the
// decision the caller matches on.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum RefinementOutcome {
    /// Bounded execution stopped before a refinement verdict.
    Stopped {
        /// The exact stop returned by the owner.
        stop: Stop,
        /// The portable record produced from that same owner and context.
        record: Box<StopRecord>,
    },
    /// FSL returned a portable bounded-stop record without a kernel stop.
    /// The record is preserved, but no typed kernel outcome is available.
    RecordedStop {
        /// FSL's portable record for the stopped protocol expansion.
        record: Box<StopRecord>,
    },
    /// The procedure decided the claim.
    Decided(Refinement),
    /// The claim is refused under FR-030; it holds no success.
    Refused(DispositionRefusal),
}

/// A system as sorted adjacency, with the states from which internal steps can
/// go on forever.
struct Graph {
    initial: StateId,
    state_capacity: usize,
    finals: BTreeSet<StateId>,
    succ: BTreeMap<StateId, BTreeSet<(Label, StateId)>>,
    divergent: BTreeSet<StateId>,
    _storage: StorageLease,
}

impl Graph {
    #[implements("FR-301-AC-4", "NFR-002-AC-1", "NFR-002-AC-2")]
    fn bounded(system: &TransitionSystem, context: &EvalContext<'_>) -> Result<Self, Stop> {
        Self::build(system, context)
    }

    #[implements("FR-301-AC-4", "NFR-002-AC-1", "NFR-002-AC-2", "NFR-002-AC-3")]
    fn build(system: &TransitionSystem, context: &EvalContext<'_>) -> Result<Self, Stop> {
        let state_capacity = system
            .transitions
            .len()
            .checked_mul(2)
            .and_then(|states| states.checked_add(system.final_states.len()))
            .and_then(|states| states.checked_add(1))
            .ok_or_else(refinement_capacity_stop)?;
        let transition_bytes = system.transitions.iter().try_fold(0usize, |total, step| {
            context.bounds().poll()?;
            let label_bytes = match &step.label {
                Label::Internal => std::mem::size_of::<Label>(),
                Label::Observable(action) => checked_node_clone_bytes(&action.channel)
                    .and_then(|bytes| bytes.checked_add(std::mem::size_of::<Action>()))
                    .ok_or_else(refinement_capacity_stop)?,
            };
            total
                .checked_add(std::mem::size_of::<(StateId, Label, StateId)>() + 96)
                .and_then(|bytes| bytes.checked_add(label_bytes))
                .ok_or_else(refinement_capacity_stop)
        })?;
        let estimate = Some(transition_bytes)
            .and_then(|bytes| {
                system
                    .final_states
                    .len()
                    .checked_mul(std::mem::size_of::<StateId>() + 32)
                    .and_then(|finals| bytes.checked_add(finals))
            })
            .and_then(|bytes| {
                state_capacity
                    .checked_mul((std::mem::size_of::<StateId>() + 32) * 3)
                    .and_then(|temporary| bytes.checked_add(temporary))
            })
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or_else(refinement_capacity_stop)?;
        context.bounds().poll()?;
        let storage = context.builder().reserve(estimate)?;
        let mut succ: BTreeMap<StateId, BTreeSet<(Label, StateId)>> = BTreeMap::new();
        for step in &system.transitions {
            context.bounds().poll()?;
            succ.entry(step.from)
                .or_default()
                .insert((step.label.clone(), step.to));
        }
        // The greatest set in which every state has an internal step into it.
        let sources: BTreeSet<StateId> = succ.keys().copied().collect();
        let mut divergent = BTreeSet::new();
        for state in &sources {
            context.bounds().poll()?;
            if let Some(steps) = succ.get(state) {
                for (label, to) in steps {
                    context.bounds().poll()?;
                    if *label == Label::Internal && sources.contains(to) {
                        divergent.insert(*state);
                        break;
                    }
                }
            }
        }
        loop {
            context.bounds().poll()?;
            let mut keep = BTreeSet::new();
            for state in &divergent {
                context.bounds().poll()?;
                if let Some(steps) = succ.get(state) {
                    for (label, to) in steps {
                        context.bounds().poll()?;
                        if *label == Label::Internal && divergent.contains(to) {
                            keep.insert(*state);
                            break;
                        }
                    }
                }
            }
            if keep.len() == divergent.len() {
                break;
            }
            divergent = keep;
        }
        context.bounds().poll()?;
        Ok(Self {
            initial: system.initial,
            state_capacity,
            finals: system.final_states.iter().copied().collect(),
            succ,
            divergent,
            _storage: storage,
        })
    }

    fn steps(&self, state: StateId) -> impl Iterator<Item = &(Label, StateId)> {
        self.succ.get(&state).into_iter().flatten()
    }

    fn has(&self, step: &Transition) -> bool {
        self.succ
            .get(&step.from)
            .is_some_and(|steps| steps.contains(&(step.label.clone(), step.to)))
    }

    /// `set` with every state reachable from it by internal steps.
    #[implements("FR-301-AC-4", "NFR-002-AC-1", "NFR-002-AC-2")]
    fn closure(
        &self,
        set: &BTreeSet<StateId>,
        context: &EvalContext<'_>,
    ) -> Result<BTreeSet<StateId>, Stop> {
        context.bounds().poll()?;
        let capacity = self.state_capacity.max(set.len());
        let bytes = capacity
            .checked_mul((std::mem::size_of::<StateId>() + 32) * 2)
            .ok_or_else(refinement_capacity_stop)?;
        let _scratch = context
            .builder()
            .reserve(u64::try_from(bytes).map_err(|_| refinement_capacity_stop())?)?;
        let mut seen = set.clone();
        let mut stack = Vec::new();
        stack
            .try_reserve(capacity)
            .map_err(|_| refinement_capacity_stop())?;
        stack.extend(set.iter().copied());
        while let Some(state) = stack.pop() {
            context.bounds().poll()?;
            for (label, to) in self.steps(state) {
                context.bounds().poll()?;
                if *label == Label::Internal && seen.insert(*to) {
                    stack.push(*to);
                }
            }
        }
        Ok(seen)
    }

    /// The closure of the states `set` reaches by the observable `action`.
    #[implements("FR-301-AC-4", "NFR-002-AC-1", "NFR-002-AC-2")]
    fn after(
        &self,
        set: &BTreeSet<StateId>,
        action: &Action,
        context: &EvalContext<'_>,
    ) -> Result<BTreeSet<StateId>, Stop> {
        context.bounds().poll()?;
        let capacity = self.state_capacity.max(set.len());
        let bytes = capacity
            .checked_mul(std::mem::size_of::<StateId>() + 32)
            .ok_or_else(refinement_capacity_stop)?;
        let _scratch = context
            .builder()
            .reserve(u64::try_from(bytes).map_err(|_| refinement_capacity_stop())?)?;
        let mut reached = BTreeSet::new();
        for state in set {
            context.bounds().poll()?;
            for (label, to) in self.steps(*state) {
                context.bounds().poll()?;
                if matches!(label, Label::Observable(node) if node == action) {
                    reached.insert(*to);
                }
            }
        }
        self.closure(&reached, context)
    }

    /// Whether the specification, in any of `set`, can continue, and none of
    /// them is itself a non-final state with no step: an implementation that
    /// follows a specification branch which stops there refines it (FR-301),
    /// as one that follows a branch which diverges does.
    fn can_outlast_a_stop(
        &self,
        set: &BTreeSet<StateId>,
        context: &EvalContext<'_>,
    ) -> Result<bool, Stop> {
        let stops = |state: &StateId| self.steps(*state).next().is_none();
        let mut can_continue = false;
        let mut nonfinal_stop = false;
        for state in set {
            context.bounds().poll()?;
            can_continue |= !stops(state);
            nonfinal_stop |= stops(state) && !self.finals.contains(state);
        }
        Ok(can_continue && !nonfinal_stop)
    }

    fn start(&self, context: &EvalContext<'_>) -> Result<BTreeSet<StateId>, Stop> {
        self.closure(&BTreeSet::from([self.initial]), context)
    }
}

fn checked_node_clone_bytes(node: &CheckedNodeId) -> Option<usize> {
    let mut bytes = std::mem::size_of::<CheckedNodeId>()
        .checked_add(node.package.len())?
        .checked_add(
            node.path
                .len()
                .checked_mul(std::mem::size_of::<CheckedNodePathSegment>())?,
        )?;
    for segment in &node.path {
        let extra = match segment {
            CheckedNodePathSegment::Name(name) => name.len(),
            CheckedNodePathSegment::Dependency { package, .. } => package.len(),
            CheckedNodePathSegment::Node(_) => 0,
            CheckedNodePathSegment::Index(_) | CheckedNodePathSegment::Operand(_) => 0,
        };
        bytes = bytes.checked_add(extra)?;
    }
    Some(bytes)
}

fn checked_node_identity_bytes(node: &CheckedNodeId) -> Option<usize> {
    checked_node_clone_bytes(node)?.checked_sub(std::mem::size_of::<CheckedNodeId>())
}

fn checked_action_clone_bytes(action: &Action) -> Option<usize> {
    std::mem::size_of::<Action>().checked_add(checked_node_clone_bytes(&action.channel)?)
}

fn checked_transition_clone_bytes(step: &Transition) -> Option<usize> {
    checked_transition_clone_bytes_for(&step.label)
}

fn checked_transition_clone_bytes_for(label: &Label) -> Option<usize> {
    let label = match label {
        Label::Internal => 0,
        Label::Observable(action) => checked_action_clone_bytes(action)?,
    };
    std::mem::size_of::<Transition>().checked_add(label)
}

fn checked_transition_vec_clone_bytes(steps: &[Transition]) -> Option<usize> {
    steps.iter().try_fold(0usize, |bytes, step| {
        bytes.checked_add(checked_transition_clone_bytes(step)?)
    })
}

fn refinement_allocation_stop(requested_bytes: usize) -> Stop {
    Stop::Physical(PhysicalStop::Allocation { requested_bytes })
}

#[derive(Default)]
struct DebugSize(usize);

impl std::fmt::Write for DebugSize {
    fn write_str(&mut self, value: &str) -> std::fmt::Result {
        self.0 = self.0.checked_add(value.len()).ok_or(std::fmt::Error)?;
        Ok(())
    }
}

/// Conservative retained-byte estimate for the variable data copied into a
/// decided refinement. `CheckedNodeId` owns its package and named path bytes;
/// the other vectors contribute their element storage. Object references clone
/// their admitted storage handles, so their bytes remain owned by that store.
fn request_copy_bytes(
    request: &RefinementRequest,
    context: &EvalContext<'_>,
) -> Result<usize, Stop> {
    fn add(total: &mut usize, bytes: usize) -> Result<(), Stop> {
        *total = total
            .checked_add(bytes)
            .ok_or_else(refinement_capacity_stop)?;
        Ok(())
    }
    fn add_node(
        total: &mut usize,
        node: &CheckedNodeId,
        context: &EvalContext<'_>,
    ) -> Result<(), Stop> {
        context.bounds().poll()?;
        let mut bytes = std::mem::size_of::<CheckedNodeId>()
            .checked_add(node.package.len())
            .and_then(|total| {
                node.path
                    .len()
                    .checked_mul(std::mem::size_of::<CheckedNodePathSegment>())
                    .and_then(|path| total.checked_add(path))
            })
            .ok_or_else(refinement_capacity_stop)?;
        for segment in &node.path {
            context.bounds().poll()?;
            let extra = match segment {
                CheckedNodePathSegment::Name(name) => name.len(),
                CheckedNodePathSegment::Dependency { package, .. } => package.len(),
                CheckedNodePathSegment::Node(_)
                | CheckedNodePathSegment::Index(_)
                | CheckedNodePathSegment::Operand(_) => 0,
            };
            bytes = bytes
                .checked_add(extra)
                .ok_or_else(refinement_capacity_stop)?;
        }
        add(total, bytes)
    }

    let mut total = std::mem::size_of::<RefinementRequest>();
    add(&mut total, std::mem::size_of::<Fragment>())?;
    add(
        &mut total,
        request
            .fragment
            .channels
            .len()
            .checked_mul(std::mem::size_of::<CheckedNodeId>())
            .ok_or_else(refinement_capacity_stop)?,
    )?;
    for node in &request.fragment.channels {
        add_node(&mut total, node, context)?;
    }
    add(
        &mut total,
        request
            .fragment
            .roles
            .len()
            .checked_mul(std::mem::size_of::<CheckedNodeId>())
            .ok_or_else(refinement_capacity_stop)?,
    )?;
    for node in &request.fragment.roles {
        add_node(&mut total, node, context)?;
    }
    for node in &request.sources {
        add_node(&mut total, node, context)?;
    }
    for node in &request.assumptions {
        add_node(&mut total, node, context)?;
    }
    for side in [&request.implementation, &request.specification] {
        context.bounds().poll()?;
        add(&mut total, std::mem::size_of::<Side>())?;
        add_node(&mut total, &side.node, context)?;
        add(&mut total, std::mem::size_of::<TransitionSystem>())?;
        add(
            &mut total,
            side.system
                .final_states
                .len()
                .checked_mul(std::mem::size_of::<StateId>())
                .ok_or_else(refinement_capacity_stop)?,
        )?;
        add(
            &mut total,
            side.system
                .transitions
                .len()
                .checked_mul(std::mem::size_of::<Transition>())
                .ok_or_else(refinement_capacity_stop)?,
        )?;
        for transition in &side.system.transitions {
            context.bounds().poll()?;
            if let Label::Observable(action) = &transition.label {
                add_node(&mut total, &action.channel, context)?;
            }
        }
        for node in &side.system.assumptions {
            add_node(&mut total, node, context)?;
        }
        add(
            &mut total,
            side.system
                .unsupported
                .len()
                .checked_mul(std::mem::size_of::<UnsteppedConstruct>())
                .ok_or_else(refinement_capacity_stop)?,
        )?;
        for construct in &side.system.unsupported {
            context.bounds().poll()?;
            match construct {
                UnsteppedConstruct::ActivationOnEach(node)
                | UnsteppedConstruct::ReplicatedRole(node) => add_node(&mut total, node, context)?,
                UnsteppedConstruct::Construct(_) | UnsteppedConstruct::Refused(_) => {
                    let mut debug_size = DebugSize::default();
                    std::fmt::Write::write_fmt(&mut debug_size, format_args!("{construct:?}"))
                        .map_err(|_| refinement_capacity_stop())?;
                    add(&mut total, debug_size.0)?;
                }
            }
        }
        if let Some(incomplete) = &side.system.incomplete {
            add(&mut total, incomplete.len())?;
        }
    }
    if let Some(observation) = &request.assessed_root.observation {
        add(&mut total, observation.authority.len())?;
        add(&mut total, observation.identity.len())?;
    }
    add(&mut total, std::mem::size_of::<Option<ObjectReference>>())?;
    Ok(total)
}

/// The observable actions along `run`, in order.
fn visible_bounded(
    run: &[Transition],
    storage: &mut StorageLease,
    context: &EvalContext<'_>,
) -> Result<Vec<Action>, Stop> {
    let mut actions = Vec::new();
    for step in run {
        context.bounds().poll()?;
        if let Label::Observable(action) = &step.label {
            reserve_refinement_bytes(
                storage,
                checked_action_clone_bytes(action).ok_or_else(refinement_capacity_stop)?,
                context,
            )?;
            actions
                .try_reserve(1)
                .map_err(|_| refinement_capacity_stop())?;
            actions.push(action.clone());
        }
    }
    Ok(actions)
}

/// A product state: an implementation state and the specification states
/// reachable on the same observable trace.
type Node = (StateId, BTreeSet<StateId>);

/// What the exploration found.
struct Explored {
    findings: BTreeSet<Counterexample>,
    states: usize,
    complete: bool,
    storage: Option<StorageLease>,
}

fn refinement_capacity_stop() -> Stop {
    Stop::Physical(PhysicalStop::Capacity {
        requested: Needed::Unrepresentable,
    })
}

fn refinement_storage_bytes(states: usize, set_width: usize) -> Result<u64, Stop> {
    let per_state = std::mem::size_of::<Node>()
        .checked_add(std::mem::size_of::<Transition>() * 2)
        .and_then(|bytes| {
            set_width
                .checked_mul(std::mem::size_of::<StateId>() + 32)
                .and_then(|set| bytes.checked_add(set))
        })
        .and_then(|bytes| bytes.checked_add(160))
        .ok_or_else(refinement_capacity_stop)?;
    states
        .checked_mul(per_state)
        .and_then(|bytes| u64::try_from(bytes).ok())
        .ok_or_else(refinement_capacity_stop)
}

fn reserve_refinement_bytes(
    storage: &mut StorageLease,
    bytes: usize,
    context: &EvalContext<'_>,
) -> Result<(), Stop> {
    context.bounds().poll()?;
    let bytes = u64::try_from(bytes).map_err(|_| refinement_capacity_stop())?;
    let total = storage
        .bytes()
        .checked_add(bytes)
        .ok_or_else(refinement_capacity_stop)?;
    storage.resize(total)
}

/// The implementation run that first reached `node`.
fn run_to(
    parents: &BTreeMap<Node, Option<(Node, Transition)>>,
    node: &Node,
    storage: &mut StorageLease,
    context: &EvalContext<'_>,
) -> Result<Vec<Transition>, Stop> {
    let mut run = Vec::new();
    let mut at = node;
    while let Some(Some((before, step))) = parents.get(at) {
        reserve_refinement_bytes(
            storage,
            checked_transition_clone_bytes(step).ok_or_else(refinement_capacity_stop)?,
            context,
        )?;
        run.try_reserve(1).map_err(|_| refinement_capacity_stop())?;
        run.push(step.clone());
        at = before;
    }
    run.reverse();
    Ok(run)
}

/// The internal steps from `state`, within `divergent`, until a state repeats.
fn lasso(
    graph: &Graph,
    state: StateId,
    retained: &mut StorageLease,
    scratch: &mut StorageLease,
    context: &EvalContext<'_>,
) -> Result<Vec<Transition>, Stop> {
    let mut steps = Vec::new();
    reserve_refinement_bytes(scratch, std::mem::size_of::<StateId>() + 32, context)?;
    let mut seen = BTreeSet::new();
    seen.insert(state);
    let mut at = state;
    while let Some((_, to)) = graph
        .steps(at)
        .find(|(label, to)| *label == Label::Internal && graph.divergent.contains(to))
    {
        reserve_refinement_bytes(retained, std::mem::size_of::<Transition>(), context)?;
        reserve_refinement_bytes(scratch, std::mem::size_of::<StateId>() + 32, context)?;
        steps
            .try_reserve(1)
            .map_err(|_| refinement_capacity_stop())?;
        steps.push(Transition {
            from: at,
            label: Label::Internal,
            to: *to,
        });
        if !seen.insert(*to) {
            break;
        }
        at = *to;
    }
    Ok(steps)
}

fn make_counterexample(
    fault: Fault,
    implementation: Vec<Transition>,
    trace_run: &[Transition],
    reached: &BTreeSet<StateId>,
    storage: &mut StorageLease,
    context: &EvalContext<'_>,
) -> Result<Counterexample, Stop> {
    let reached_bytes = reached
        .len()
        .checked_mul(std::mem::size_of::<StateId>() + 32)
        .ok_or_else(refinement_capacity_stop)?;
    reserve_refinement_bytes(storage, reached_bytes, context)?;
    let trace = visible_bounded(trace_run, storage, context)?;
    context.bounds().poll()?;
    Ok(Counterexample {
        fault,
        implementation,
        specification: SpecSide {
            trace,
            reached: reached.clone(),
        },
    })
}

/// Breadth-first exploration of the product, shortest runs first.
#[implements("FR-301-AC-4", "NFR-002-AC-1", "NFR-002-AC-2", "NFR-002-AC-3")]
fn explore(
    implementation: &Graph,
    specification: &Graph,
    max_states: usize,
    context: &EvalContext<'_>,
) -> Result<Explored, Stop> {
    context.bounds().poll()?;
    let mut storage = context.builder().reserve(0)?;
    let set_width = specification.state_capacity;
    let mut findings = BTreeSet::new();
    let mut parents: BTreeMap<Node, Option<(Node, Transition)>> = BTreeMap::new();
    let mut complete = true;
    if max_states == 0 {
        return Ok(Explored {
            findings,
            states: 0,
            complete: false,
            storage: Some(storage),
        });
    }
    let mut frontier_bytes = refinement_storage_bytes(1, set_width)?;
    let mut transition_identity_bytes = 0usize;
    storage.resize(frontier_bytes)?;
    context.bounds().poll()?;
    let start: Node = (implementation.initial, specification.start(context)?);
    let mut queue = VecDeque::new();
    queue
        .try_reserve(1)
        .map_err(|_| refinement_capacity_stop())?;
    parents.insert(start.clone(), None);
    queue.push_back(start);
    while let Some(node) = queue.pop_front() {
        context.bounds().poll()?;
        let (state, spec_set) = &node;
        let mut scratch = context.builder().reserve(0)?;
        let run = run_to(&parents, &node, &mut scratch, context)?;
        let stuck = implementation.steps(*state).next().is_none();
        if stuck
            && !implementation.finals.contains(state)
            && specification.can_outlast_a_stop(spec_set, context)?
        {
            let clone_bytes =
                checked_transition_vec_clone_bytes(&run).ok_or_else(refinement_capacity_stop)?;
            reserve_refinement_bytes(&mut storage, clone_bytes, context)?;
            let copy = run.clone();
            let finding = make_counterexample(
                Fault::Deadlock,
                copy,
                &run,
                &spec_set,
                &mut storage,
                context,
            )?;
            findings.insert(finding);
        }
        // Reported where the divergence starts, not at every state along it.
        let diverges = |at: &Node| {
            implementation.divergent.contains(&at.0)
                && at.1.iter().all(|q| !specification.divergent.contains(q))
        };
        let starts_here = diverges(&node)
            && !matches!(parents.get(&node), Some(Some((before, _))) if diverges(before));
        if starts_here {
            let lasso = lasso(implementation, *state, &mut storage, &mut scratch, context)?;
            let clone_bytes =
                checked_transition_vec_clone_bytes(&run).ok_or_else(refinement_capacity_stop)?;
            reserve_refinement_bytes(&mut storage, clone_bytes, context)?;
            let copy = run.clone();
            let finding = make_counterexample(
                Fault::Divergence { lasso },
                copy,
                &run,
                spec_set,
                &mut storage,
                context,
            )?;
            findings.insert(finding);
        }
        for (label, to) in implementation.steps(*state) {
            context.bounds().poll()?;
            // This edge's temporary transition and specification subset die
            // before the next edge. Their lease must die with them instead of
            // accumulating as an implicit edge-count ceiling.
            let mut edge_scratch = context.builder().reserve(0)?;
            let transition_bytes =
                checked_transition_clone_bytes_for(label).ok_or_else(refinement_capacity_stop)?;
            reserve_refinement_bytes(&mut edge_scratch, transition_bytes, context)?;
            let step = Transition {
                from: *state,
                label: label.clone(),
                to: *to,
            };
            let next_set = match label {
                Label::Internal => {
                    let bytes = spec_set
                        .len()
                        .checked_mul(std::mem::size_of::<StateId>() + 32)
                        .ok_or_else(refinement_capacity_stop)?;
                    reserve_refinement_bytes(&mut edge_scratch, bytes, context)?;
                    spec_set.clone()
                }
                Label::Observable(action) => {
                    let bytes = set_width
                        .checked_mul(std::mem::size_of::<StateId>() + 32)
                        .ok_or_else(refinement_capacity_stop)?;
                    reserve_refinement_bytes(&mut edge_scratch, bytes, context)?;
                    let after = specification.after(spec_set, action, context)?;
                    if after.is_empty() {
                        let clone_bytes = checked_transition_vec_clone_bytes(&run)
                            .ok_or_else(refinement_capacity_stop)?;
                        reserve_refinement_bytes(&mut storage, clone_bytes, context)?;
                        reserve_refinement_bytes(
                            &mut storage,
                            checked_action_clone_bytes(action)
                                .ok_or_else(refinement_capacity_stop)?,
                            context,
                        )?;
                        reserve_refinement_bytes(
                            &mut storage,
                            checked_transition_clone_bytes(&step)
                                .ok_or_else(refinement_capacity_stop)?,
                            context,
                        )?;
                        let mut offending = run.clone();
                        offending
                            .try_reserve(1)
                            .map_err(|_| refinement_capacity_stop())?;
                        offending.push(step);
                        let finding = make_counterexample(
                            Fault::ExtraTrace {
                                action: action.clone(),
                            },
                            offending,
                            &run,
                            spec_set,
                            &mut storage,
                            context,
                        )?;
                        findings.insert(finding);
                        continue;
                    }
                    after
                }
            };
            let next: Node = (*to, next_set);
            if parents.contains_key(&next) {
                continue;
            }
            if parents.len() >= max_states {
                complete = false;
                continue;
            }
            let next_transition_identity_bytes = transition_identity_bytes
                .checked_add(match &step.label {
                    Label::Internal => 0,
                    Label::Observable(action) => checked_node_identity_bytes(&action.channel)
                        .ok_or_else(refinement_capacity_stop)?,
                })
                .ok_or_else(refinement_capacity_stop)?;
            let next_count = parents
                .len()
                .checked_add(1)
                .ok_or_else(refinement_capacity_stop)?;
            let next_frontier = refinement_storage_bytes(next_count, set_width)?
                .checked_add(
                    u64::try_from(next_transition_identity_bytes)
                        .map_err(|_| refinement_capacity_stop())?,
                )
                .ok_or_else(refinement_capacity_stop)?;
            if next_frontier > frontier_bytes {
                reserve_refinement_bytes(
                    &mut storage,
                    usize::try_from(next_frontier - frontier_bytes)
                        .map_err(|_| refinement_capacity_stop())?,
                    context,
                )?;
                frontier_bytes = next_frontier;
                transition_identity_bytes = next_transition_identity_bytes;
            }
            context.bounds().poll()?;
            queue
                .try_reserve(1)
                .map_err(|_| refinement_capacity_stop())?;
            parents.insert(next.clone(), Some((node.clone(), step)));
            queue.push_back(next);
        }
    }
    Ok(Explored {
        findings,
        states: parents.len(),
        complete,
        storage: Some(storage),
    })
}

fn explore_systems(
    request: &RefinementRequest,
    context: &EvalContext<'_>,
) -> Result<Explored, Stop> {
    context.bounds().poll()?;
    let implementation = Graph::bounded(&request.implementation.system, context)?;
    context.bounds().poll()?;
    let specification = Graph::bounded(&request.specification.system, context)?;
    context.bounds().poll()?;
    explore(&implementation, &specification, request.max_states, context)
}

impl Counterexample {
    /// Replay the counterexample against `request`: the implementation run
    /// starts at its initial state and every step is one of its transitions;
    /// the specification side is exactly what the specification reaches on
    /// the run's observable trace; and the fault holds there.
    ///
    /// # Errors
    ///
    /// Returns the request owner's typed Stop if either graph or any replay
    /// scan cannot continue under its bounds or storage budget.
    #[must_use]
    #[implements("FR-301-AC-4", "NFR-002-AC-1", "NFR-002-AC-2")]
    pub fn replay(
        &self,
        request: &RefinementRequest,
        context: &EvalContext<'_>,
    ) -> Result<bool, Stop> {
        let implementation = Graph::bounded(&request.implementation.system, context)?;
        let specification = Graph::bounded(&request.specification.system, context)?;
        let mut retained = context.builder().reserve(0)?;
        let retained_bytes = refinement_storage_bytes(
            1,
            specification
                .succ
                .len()
                .saturating_add(specification.finals.len())
                .saturating_add(1),
        )?;
        reserve_refinement_bytes(
            &mut retained,
            usize::try_from(retained_bytes).map_err(|_| refinement_capacity_stop())?,
            context,
        )?;
        let Some(end) = walk_bounded(
            &implementation,
            implementation.initial,
            &self.implementation,
            context,
        )?
        else {
            return Ok(false);
        };
        let mut reached = specification.start(context)?;
        for action in &self.specification.trace {
            reached = specification.after(&reached, action, context)?;
        }
        if reached.is_empty() || reached != self.specification.reached {
            return Ok(false);
        }
        let mut scratch = context.builder().reserve(0)?;
        let shown = visible_bounded(&self.implementation, &mut scratch, context)?;
        Ok(match &self.fault {
            Fault::ExtraTrace { action } => {
                let trace = &self.specification.trace;
                self.implementation
                    .last()
                    .is_some_and(|last| last.label == Label::Observable(action.clone()))
                    && shown.len() == trace.len().saturating_add(1)
                    && shown.get(..trace.len()) == Some(trace.as_slice())
                    && shown.last() == Some(action)
                    && specification.after(&reached, action, context)?.is_empty()
            }
            Fault::Deadlock => {
                shown == self.specification.trace
                    && implementation.steps(end).next().is_none()
                    && !implementation.finals.contains(&end)
                    && specification.can_outlast_a_stop(&reached, context)?
            }
            Fault::Divergence { lasso } => {
                let Some(back) = walk_bounded(&implementation, end, lasso, context)? else {
                    return Ok(false);
                };
                // The last step returns to a state the lasso already left.
                let left: BTreeSet<StateId> = std::iter::once(end)
                    .chain(lasso.iter().map(|step| step.from))
                    .collect();
                shown == self.specification.trace
                    && !lasso.is_empty()
                    && lasso.iter().all(|step| step.label == Label::Internal)
                    && left.contains(&back)
                    && reached.iter().all(|q| !specification.divergent.contains(q))
            }
        })
    }
}

/// The state `steps` leads to from `from`, when each is a transition of
/// `graph` that starts where the previous one ended.
fn walk_bounded(
    graph: &Graph,
    from: StateId,
    steps: &[Transition],
    context: &EvalContext<'_>,
) -> Result<Option<StateId>, Stop> {
    let mut at = from;
    for step in steps {
        context.bounds().poll()?;
        if step.from != at || !graph.has(step) {
            return Ok(None);
        }
        at = step.to;
    }
    Ok(Some(at))
}

impl StrongerAssumption {
    /// Replay against `request`: the party's system rests on the assumption,
    /// the request does not offer it, and the offered side is the request's.
    #[must_use]
    pub fn replay(&self, request: &RefinementRequest) -> bool {
        let side = match self.party {
            Party::Implementation => &request.implementation,
            Party::Specification => &request.specification,
        };
        side.system.assumptions.contains(&self.assumption)
            && !request.assumptions.contains(&self.assumption)
            && self.offered == request.assumptions
    }
}

/// Bind a refinement request (FR-030, FR-301): the fragment, both protocols,
/// the assumptions, the observable labels and the sources, each checked
/// against the component package that owns the node.
///
/// # Errors
///
/// [`DispositionRefusal`] naming the absent or undeclared node.
pub fn bind(
    components: &[&Declarations],
    request: &RefinementRequest,
) -> Result<(), DispositionRefusal> {
    bind_fragment(components, &request.fragment)?;
    let declared = |node: &CheckedNodeId| owner(components, node).is_some();
    for side in [&request.implementation, &request.specification] {
        if !declared(&side.node) {
            return Err(DispositionRefusal::UndeclaredSubject(side.node.clone()));
        }
        if let Some(node) = side.system.assumptions.iter().find(|node| !declared(node)) {
            return Err(DispositionRefusal::UndeclaredAssumption(node.clone()));
        }
        // Each observable label is a channel of the claim's fragment (FR-301).
        let outside = side
            .system
            .transitions
            .iter()
            .filter_map(|step| match &step.label {
                Label::Observable(action) => Some(&action.channel),
                Label::Internal => None,
            })
            .find(|channel| !request.fragment.channels.contains(channel));
        if let Some(node) = outside {
            return Err(DispositionRefusal::UndeclaredLabel(node.clone()));
        }
    }
    if let Some(node) = request.assumptions.iter().find(|node| !declared(node)) {
        return Err(DispositionRefusal::UndeclaredAssumption(node.clone()));
    }
    if let Some(node) = request.sources.iter().find(|node| !declared(node)) {
        return Err(DispositionRefusal::UndeclaredSource(node.clone()));
    }
    Ok(())
}

/// The order findings about unstepped constructs are kept in, whatever the
/// order the view listed them.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum ConstructRank {
    Activation(CheckedNodeId),
    Role(CheckedNodeId),
    Construct(&'static str),
    Refused(String),
}

fn construct_rank(construct: &UnsteppedConstruct) -> ConstructRank {
    match construct {
        UnsteppedConstruct::ActivationOnEach(node) => ConstructRank::Activation(node.clone()),
        UnsteppedConstruct::ReplicatedRole(node) => ConstructRank::Role(node.clone()),
        UnsteppedConstruct::Construct(construct) => ConstructRank::Construct(construct.construct()),
        UnsteppedConstruct::Refused(refusal) => ConstructRank::Refused(refusal.to_string()),
    }
}

/// What the fragment's declarations and the two systems say the procedure
/// cannot decide.
fn undecidable(components: &[&Declarations], request: &RefinementRequest) -> Vec<Undecidable> {
    let mut found = Vec::new();
    for node in &request.fragment.roles {
        let replicated = owner(components, node)
            .and_then(|declarations| declarations.role_replication(node))
            .is_some_and(|replication| !matches!(replication, RoleReplication::Static));
        if replicated {
            found.push(Undecidable::DynamicRole(node.clone()));
        }
    }
    for node in &request.fragment.channels {
        let symbolic = owner(components, node)
            .and_then(|declarations| declarations.channel(node))
            .is_some_and(|channel| matches!(channel.capacity, Capacity::Symbolic(_)));
        if symbolic {
            found.push(Undecidable::UnboundedQueue(node.clone()));
        }
    }
    let mut constructs: Vec<(Party, UnsteppedConstruct)> = [
        (Party::Implementation, &request.implementation),
        (Party::Specification, &request.specification),
    ]
    .into_iter()
    .flat_map(|(party, side)| {
        side.system
            .unsupported
            .iter()
            .map(move |u| (party, u.clone()))
    })
    .collect();
    constructs.sort_by_cached_key(|(party, construct)| (*party, construct_rank(construct)));
    constructs.dedup();
    found.extend(
        constructs
            .into_iter()
            .map(|(party, construct)| Undecidable::Construct(party, construct)),
    );
    found
}

/// The assumptions in `rested` that `offered` does not hold, each once.
fn for_each_unoffered<T: Ord>(
    rested: &[T],
    offered: &[T],
    context: &EvalContext<'_>,
    mut visit: impl FnMut(&T) -> Result<(), Stop>,
) -> Result<(), Stop> {
    for assumption in rested {
        context.bounds().poll()?;
        let mut is_offered = false;
        for offered_assumption in offered {
            context.bounds().poll()?;
            if offered_assumption == assumption {
                is_offered = true;
                break;
            }
        }
        if !is_offered {
            visit(assumption)?;
        }
    }
    Ok(())
}

#[cfg(test)]
fn unoffered<'a, T: Ord>(rested: &'a [T], offered: &'a [T]) -> impl Iterator<Item = &'a T> + 'a {
    rested
        .iter()
        .filter(|assumption| !offered.contains(assumption))
}

/// Decide one `refinement` claim (FR-301): bind it, then run the procedure.
/// A `refines` or `refuted` verdict needs a source identity to be attributed
/// to (FR-030).
#[implements(
    "FR-301-AC-4",
    "FR-302-AC-1",
    "FR-204-AC-1",
    "NFR-002-AC-1",
    "NFR-002-AC-2"
)]
pub fn decide(
    components: &[&Declarations],
    request: &RefinementRequest,
    context: &EvalContext<'_>,
) -> RefinementOutcome {
    if let Err(stop) = context.bounds().poll() {
        return match context.portable_stop(stop.clone(), None) {
            Ok(record) => RefinementOutcome::Stopped { stop, record },
            Err(_) => RefinementOutcome::Refused(DispositionRefusal::WitnessNotTheRecords),
        };
    }
    if let Err(refusal) = bind(components, request) {
        return RefinementOutcome::Refused(refusal);
    }
    if let Some(stopped) = [
        &request.implementation.system,
        &request.specification.system,
    ]
    .into_iter()
    .find_map(|system| system.stopped.as_ref())
    {
        return stopped_outcome(stopped);
    }
    let sides = [
        &request.implementation.system,
        &request.specification.system,
    ];
    // A system with no steps because its builder could not step the protocol,
    // or stopped, is not the protocol: exploring it would invent faults.
    let steppable = sides.iter().all(|system| {
        system.unsupported.is_empty() && system.incomplete.is_none() && system.stopped.is_none()
    });
    let explored = if steppable {
        match explore_systems(request, context) {
            Ok(explored) => explored,
            Err(stop) => {
                return match context.portable_stop(stop.clone(), None) {
                    Ok(record) => RefinementOutcome::Stopped { stop, record },
                    Err(_) => RefinementOutcome::Refused(DispositionRefusal::WitnessNotTheRecords),
                };
            }
        }
    } else {
        Explored {
            findings: BTreeSet::new(),
            states: 0,
            complete: sides.iter().all(|system| system.incomplete.is_none()),
            storage: None,
        }
    };
    let output = (|| -> Result<(Vec<StrongerAssumption>, StorageLease), Stop> {
        let request_copy_bytes = request_copy_bytes(request, context)?;
        let stronger = [
            (Party::Implementation, &request.implementation),
            (Party::Specification, &request.specification),
        ];
        let mut stronger_count = 0usize;
        let mut stronger_bytes = 0usize;
        let mut offered_bytes = 0usize;
        for node in &request.assumptions {
            context.bounds().poll()?;
            offered_bytes = offered_bytes
                .checked_add(checked_node_clone_bytes(node).ok_or_else(refinement_capacity_stop)?)
                .ok_or_else(refinement_capacity_stop)?;
        }
        for (_, side) in stronger {
            for_each_unoffered(
                &side.system.assumptions,
                &request.assumptions,
                context,
                |assumption| {
                    stronger_count = stronger_count
                        .checked_add(1)
                        .ok_or_else(refinement_capacity_stop)?;
                    stronger_bytes = stronger_bytes
                        .checked_add(std::mem::size_of::<StrongerAssumption>())
                        .and_then(|bytes| {
                            checked_node_clone_bytes(assumption)
                                .and_then(|node_bytes| bytes.checked_add(node_bytes))
                        })
                        .and_then(|bytes| bytes.checked_add(offered_bytes))
                        .ok_or_else(refinement_capacity_stop)?;
                    Ok(())
                },
            )?;
        }
        let output_bytes = request_copy_bytes
            .checked_add(stronger_bytes)
            .ok_or_else(refinement_capacity_stop)?;
        context.bounds().poll()?;
        let request_storage = context
            .builder()
            .reserve(u64::try_from(output_bytes).map_err(|_| refinement_capacity_stop())?)?;
        let mut stronger_assumptions = Vec::new();
        stronger_assumptions
            .try_reserve_exact(stronger_count)
            .map_err(|_| {
                let bytes = stronger_count
                    .checked_mul(std::mem::size_of::<StrongerAssumption>())
                    .unwrap_or(usize::MAX);
                refinement_allocation_stop(bytes)
            })?;
        for (party, side) in stronger {
            for_each_unoffered(
                &side.system.assumptions,
                &request.assumptions,
                context,
                |assumption| {
                    let mut offered = Vec::new();
                    offered
                        .try_reserve_exact(request.assumptions.len())
                        .map_err(|_| refinement_allocation_stop(offered_bytes))?;
                    offered.extend(request.assumptions.iter().cloned());
                    stronger_assumptions.push(StrongerAssumption {
                        party,
                        assumption: assumption.clone(),
                        offered,
                    });
                    Ok(())
                },
            )?;
        }
        stronger_assumptions.sort();
        stronger_assumptions.dedup();
        Ok((stronger_assumptions, request_storage))
    })();
    let (stronger_assumptions, request_storage) = match output {
        Ok(output) => output,
        Err(stop) => {
            return match context.portable_stop(stop.clone(), None) {
                Ok(record) => RefinementOutcome::Stopped { stop, record },
                Err(_) => RefinementOutcome::Refused(DispositionRefusal::WitnessNotTheRecords),
            };
        }
    };
    let mut refinement = Refinement {
        request: request.clone(),
        undecidable: undecidable(components, request),
        counterexamples: explored.findings.into_iter().collect(),
        stronger_assumptions,
        explored: explored.states,
        complete: explored.complete,
        witness: None,
        _storage: explored.storage,
        _request_storage: request_storage,
    };
    refinement.witness = match refinement.carried_witness(context) {
        Ok(witness) => witness,
        Err(stop) => {
            return match context.portable_stop(stop.clone(), None) {
                Ok(record) => RefinementOutcome::Stopped { stop, record },
                Err(_) => RefinementOutcome::Refused(DispositionRefusal::WitnessNotTheRecords),
            };
        }
    };
    match carry_refusal(&refinement) {
        Some(refusal) => RefinementOutcome::Refused(refusal),
        None => RefinementOutcome::Decided(refinement),
    }
}

impl Refinement {
    /// The witness built under the request's assessed root, when the claim is
    /// refuted and the root is whole and FSL writes the record.
    #[implements("FR-302-AC-1", "NFR-002-AC-2")]
    fn carried_witness(
        &self,
        context: &EvalContext<'_>,
    ) -> Result<Option<RefinementWitness>, Stop> {
        let subject = &self.request.assessed_root;
        let Ok(root) = AssessedRoot::new(Some(AssessedRootDraft {
            observation: subject.observation.clone(),
            object: subject.object.clone(),
        })) else {
            return Ok(None);
        };
        match self.derive_witness(&root, context) {
            Ok(witness) => Ok(witness),
            Err(RefinementWitnessError::Shape(CauseCodecError::ValueWire(
                ValueWireError::Stopped(stop),
            ))) => Err(stop),
            Err(RefinementWitnessError::Shape(
                CauseCodecError::Stopped(stop) | CauseCodecError::IdentityComparison(stop),
            )) => Err(stop),
            Err(_) => Ok(None),
        }
    }
}

/// FR-030, FR-302: a decisive result is carried beside the source identities
/// the disposition retains, and a refuted one with the trace-position witness
/// of FSL's FR-351 record; without them it is refused. A result that is not
/// refuted carries no witness.
fn carry_refusal(refinement: &Refinement) -> Option<DispositionRefusal> {
    let verdict = refinement.verdict();
    if !matches!(verdict, Verdict::Refines | Verdict::Refuted) {
        return refinement
            .witness
            .as_ref()
            .map(|_| DispositionRefusal::WitnessWithoutDecisiveBasis);
    }
    if refinement.request.sources.is_empty() {
        return Some(DispositionRefusal::NoSourceIdentity);
    }
    match (verdict, &refinement.witness) {
        (Verdict::Refuted, None) => Some(DispositionRefusal::DecisiveWithoutWitness),
        (Verdict::Refines, Some(_)) => Some(DispositionRefusal::WitnessWithoutDecisiveBasis),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use filament_eval::StorageLimits;
    use filament_exact::{Bounds, Cancel, CancelCause, StopRecord, ValueLimits};
    use fsl_eval::context::StorageSettings;
    use ix_trace_rs::trace;

    use super::{
        checked_node_clone_bytes, checked_transition_clone_bytes, expansion_failure_system,
        stopped_outcome, unoffered, Action, CheckedNodeId, CheckedNodePathSegment, Graph, Label,
        RefinementOutcome, StateId, StepKind, Stopped, Transition, TransitionSystem,
    };

    // The pure set difference that compares the assumptions a system rests on
    // with the offered ones, over plain values. The same criteria over real
    // protocols that require a temporal clause are tested in
    // `tests/tc_204_refine_under_stronger_assumptions.rs`.

    #[test]
    #[trace("TC-204", "FR-204-AC-1")]
    fn systems_resting_on_exactly_the_offered_assumptions_have_no_stronger_one() {
        assert_eq!(unoffered(&["head", "tail"], &["head", "tail"]).count(), 0);
        assert_eq!(unoffered(&["head"], &["head", "tail"]).count(), 0);
    }

    #[test]
    #[trace("TC-204", "FR-204-AC-2")]
    fn an_assumption_not_offered_is_named_once_in_order() {
        let rested = ["new", "head", "block", "new"];
        let mut found: Vec<_> = unoffered(&rested, &["head"]).collect();
        found.sort();
        found.dedup();
        assert_eq!(found, [&"block", &"new"]);
    }

    #[test]
    #[trace("TC-204", "FR-204-AC-3")]
    fn offered_assumptions_nothing_rests_on_change_nothing() {
        assert_eq!(unoffered::<&str>(&[], &["head", "tail"]).count(), 0);
        assert_eq!(unoffered::<&str>(&[], &[]).count(), 0);
    }

    #[test]
    #[trace("TC-147", "FR-301-AC-4")]
    fn an_fsl_portable_stop_remains_a_typed_stop_without_inventing_a_kernel_stop() {
        let record = StopRecord::interruption(CancelCause::Requested);
        let system = expansion_failure_system(fsl_eval::simulation::ExpansionFailure::Stopped(
            record.clone(),
        ));

        assert!(system.incomplete.is_none());
        let stopped = system.stopped.as_ref().expect("FSL stop is retained");
        assert!(stopped.stop.is_none());
        assert_eq!(stopped.record.as_ref(), &record);
        assert!(matches!(
            stopped_outcome(stopped),
            RefinementOutcome::RecordedStop { record: returned } if returned.as_ref() == &record
        ));
    }

    #[test]
    #[trace("TC-147", "FR-301-AC-4", "NFR-002-AC-2")]
    fn graph_admission_preserves_the_request_cancellation_cause() {
        let cancel = Cancel::new();
        let bounds = Bounds::new(
            ValueLimits {
                integer_bits: 1024,
                decimal_digits: 1024,
                scale_expansion: 1024,
                text_input_bytes: 1024,
                text_scalars: 1024,
                normalized_scalars: 1024,
                unit_edges: 1024,
                value_occurrences: 1024,
            },
            cancel.clone(),
        );
        let context = fsl_eval::context::EvalContext::route_root(
            &bounds,
            StorageLimits::default(),
            StorageSettings {
                builder: "storage.builder_bytes",
                pending: "storage.pending_bytes",
            },
        );
        cancel.cancel(CancelCause::Requested);
        let system = TransitionSystem {
            initial: StateId(0),
            final_states: Vec::new(),
            transitions: vec![Transition {
                from: StateId(0),
                label: Label::Internal,
                to: StateId(1),
            }],
            assumptions: Vec::new(),
            unsupported: Vec::new(),
            incomplete: None,
            stopped: None,
        };
        assert!(matches!(
            Graph::bounded(&system, &context),
            Err(filament_exact::Stop::Cancelled {
                cause: CancelCause::Requested
            })
        ));
    }

    #[test]
    #[trace("TC-147", "FR-301-AC-4", "NFR-002-AC-1", "NFR-002-AC-2")]
    fn closure_admits_a_source_with_many_terminal_targets() {
        let target_count = 64u32;
        let system = TransitionSystem {
            initial: StateId(0),
            final_states: Vec::new(),
            transitions: (1..=target_count)
                .map(|target| Transition {
                    from: StateId(0),
                    label: Label::Internal,
                    to: StateId(target),
                })
                .collect(),
            assumptions: Vec::new(),
            unsupported: Vec::new(),
            incomplete: None,
            stopped: None,
        };
        let bounds = Bounds::new(
            ValueLimits {
                integer_bits: 1024,
                decimal_digits: 1024,
                scale_expansion: 1024,
                text_input_bytes: 1024,
                text_scalars: 1024,
                normalized_scalars: 1024,
                unit_edges: 1024,
                value_occurrences: 1024,
            },
            Cancel::new(),
        );
        let context = fsl_eval::context::EvalContext::route_root(
            &bounds,
            StorageLimits::default(),
            StorageSettings {
                builder: "storage.builder_bytes",
                pending: "storage.pending_bytes",
            },
        );
        let graph = Graph::bounded(&system, &context).expect("graph is admitted");
        assert!(graph.state_capacity >= target_count as usize + 1);
        let closure = graph
            .closure(&BTreeSet::from([StateId(0)]), &context)
            .expect("closure has room for every terminal target");
        assert_eq!(closure.len(), target_count as usize + 1);
    }

    #[test]
    #[trace("TC-147", "FR-301-AC-4", "NFR-002-AC-1")]
    fn transition_copy_admission_includes_the_full_channel_identity() {
        let channel = CheckedNodeId {
            package: "package".to_owned().into(),
            path: vec![CheckedNodePathSegment::Name("channel".repeat(8_192).into())],
            ordinal: 7,
        };
        let step = Transition {
            from: StateId(0),
            label: Label::Observable(Action {
                channel: channel.clone(),
                kind: StepKind::Send,
            }),
            to: StateId(1),
        };
        let charged = checked_transition_clone_bytes(&step).expect("representable size");
        let channel_bytes = checked_node_clone_bytes(&channel).expect("representable identity");
        assert_eq!(
            charged,
            std::mem::size_of::<Transition>() + std::mem::size_of::<Action>() + channel_bytes
        );
        assert!(charged > std::mem::size_of::<Transition>() + 30_000);
    }
}
