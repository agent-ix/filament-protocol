// SPDX-License-Identifier: AGPL-3.0-or-later
//! The stand-in backend of TC-160 to TC-163. It is registered at the provider
//! boundary under a descriptor FSL's registry accepts, records every call it
//! receives, and answers from a function of the call. It decides nothing.

// Each test binary uses a different part of these helpers.
#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;

use filament_checked::model::capability::Capability;
use filament_protocol::dispatch::{
    BackendResult, Binding, ChannelPremise, Fragment, Internality, Premises, ProtocolClaimKind,
    ProtocolRequest, ProviderBoundary,
};
use filament_protocol::disposition::{FslBoundary, FslReport};
use filament_semantic_value::provenance::OccurrenceKey;
use filament_semantic_value::value_path::{
    ObservationIdentity, RuntimeValuePath, ValuePathStep, ValuePathSubject,
};
use fsl_foundation::BackendId;
use fsl_replay::spine::ProtocolAnalysisRecord;
use fsl_replay::{
    DecidingElement, InconclusiveCause, SeparatingWitnessRecord, SettlementBasis, TerminalRecord,
    TracePosition, Truth,
};
use fsl_route::{BackendDescriptor, Candidate, Mode, ProviderOrigin};

use super::dynamic::Dynamic;

pub type Assumptions = &'static str;
pub type Req = ProtocolRequest<Assumptions>;
pub type Bind = Binding<Assumptions>;
/// The unified claim a provider is asked about; these tests ask no
/// composition or refinement, whose entries are therefore `()`.
pub type Asked = Binding<Assumptions>;
pub type Boundary = ProviderBoundary<'static, Asked, Sentinel>;

/// The result a stand-in returns, with the parts the dispatcher reads.
#[derive(Debug)]
pub struct Sentinel {
    pub label: &'static str,
    pub truth: Truth,
    pub basis: SettlementBasis,
    pub witness: Option<SeparatingWitnessRecord>,
    pub record: Option<ProtocolAnalysisRecord>,
    pub terminal: Option<TerminalRecord>,
    pub inconclusive: Option<InconclusiveCause>,
    pub artifact: Option<&'static str>,
}

/// The protocol-family witness fields relevant to carrying a stand-in result.
#[derive(Debug, Eq, PartialEq)]
pub struct WitnessIdentity {
    pub quantifier: Option<OccurrenceKey>,
    pub deciding_element: String,
    pub index: Option<u64>,
    pub observation: ObservationIdentity,
    pub subject: ValuePathSubject,
    pub trace_position: Option<TracePosition>,
}

/// Capture the equality-bearing protocol witness identity without cloning an FSL record.
pub fn witness_identity(witness: &SeparatingWitnessRecord) -> WitnessIdentity {
    assert!(witness.deciding_comparison.is_none());
    assert!(witness.operands.is_none());
    assert!(witness.decision_path.is_none());
    assert!(witness.value_path.steps.is_empty());
    WitnessIdentity {
        quantifier: witness.quantifier.clone(),
        deciding_element: format!("{:?}", witness.deciding_element),
        index: witness.index,
        observation: witness.value_path.observation.clone(),
        subject: witness.value_path.subject.clone(),
        trace_position: witness.trace_position.clone(),
    }
}

/// Assert the simple stand-in payload without requiring structural equality on FSL records.
pub fn assert_simple_result(actual: &Sentinel, label: &'static str) {
    assert_eq!(actual.label, label);
    assert_eq!(actual.truth(), Truth::Satisfied);
    assert_eq!(actual.basis(), SettlementBasis::ClosedScope);
    assert!(actual.witness.is_none());
    assert!(actual.record.is_none());
    assert!(actual.terminal.is_none());
    assert!(actual.inconclusive.is_none());
    assert!(actual.artifact.is_none());
}

impl Sentinel {
    pub fn new(label: &'static str, truth: Truth, basis: SettlementBasis) -> Self {
        Self {
            label,
            truth,
            basis,
            witness: None,
            record: None,
            terminal: None,
            inconclusive: None,
            artifact: None,
        }
    }
}

impl BackendResult for Sentinel {
    fn truth(&self) -> Truth {
        self.truth
    }
    fn basis(&self) -> SettlementBasis {
        self.basis
    }
    fn witness(&self) -> Option<&SeparatingWitnessRecord> {
        self.witness.as_ref()
    }
    fn run_record(&self) -> Option<&ProtocolAnalysisRecord> {
        self.record.as_ref()
    }
    fn terminal_record(&self) -> Option<&TerminalRecord> {
        self.terminal.as_ref()
    }
    fn inconclusive(&self) -> Option<&InconclusiveCause> {
        self.inconclusive.as_ref()
    }
}

pub type Reply = Box<dyn FnMut(&Bind) -> FslReport<Sentinel>>;

/// The calls a stand-in received.
#[derive(Clone, Default)]
pub struct Calls(Rc<RefCell<Vec<Bind>>>);

impl Calls {
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }
    pub fn all(&self) -> Vec<Bind> {
        self.0.borrow().clone()
    }
}

pub struct Standin {
    answer: Reply,
    calls: Calls,
}

impl Standin {
    pub fn new(answer: Reply, calls: Calls) -> Self {
        Self { answer, calls }
    }
}

impl FslBoundary<Asked, Sentinel> for Standin {
    fn report(
        &mut self,
        bound: &Asked,
        _output_admission: &mut fsl_foundation::budget::OutputAdmission,
        _certification: fsl_replay::CertificationPolicy,
        _context: &mut fsl_eval::context::EvalContext<'_>,
    ) -> FslReport<Sentinel> {
        self.calls.0.borrow_mut().push(bound.clone());
        (self.answer)(bound)
    }
}

pub fn id(name: &str) -> BackendId {
    BackendId::new(name)
}

pub fn candidate(name: &str) -> Candidate {
    Candidate::new(id(name))
}

/// Register a stand-in named `name` serving `kinds`; its calls are the
/// returned record.
pub fn serve(boundary: &mut Boundary, name: &str, kinds: &[Capability], answer: Reply) -> Calls {
    let calls = Calls::default();
    let descriptor = BackendDescriptor::new(
        candidate(name),
        ProviderOrigin::Linked,
        fsl_route::ProviderParty::FirstParty,
        kinds.iter().map(|kind| (*kind, Mode::Unbounded)),
        None,
        None,
        None,
    )
    .expect("a descriptor FSL's registry accepts");
    boundary
        .register(
            descriptor,
            Standin {
                answer,
                calls: calls.clone(),
            },
        )
        .expect("the registration is accepted");
    calls
}

/// An answer that returns `result` for every call.
pub fn always(result: Sentinel) -> Reply {
    let repeatable = result.witness.is_none()
        && result.record.is_none()
        && result.terminal.is_none()
        && result.inconclusive.is_none();
    let label = result.label;
    let truth = result.truth;
    let basis = result.basis;
    let artifact = result.artifact;
    let mut first = Some(result);
    Box::new(move |_| {
        let result = first.take().unwrap_or_else(|| {
            assert!(
                repeatable,
                "a non-cloneable stand-in result was requested again"
            );
            let mut result = Sentinel::new(label, truth, basis);
            result.artifact = artifact;
            result
        });
        FslReport::Result(result)
    })
}

/// A request over the fragment of the channels `channels` and roles `S`, `R`,
/// with every premise supplied.
pub fn request(dynamic: &Dynamic, kind: ProtocolClaimKind, channels: &[&str]) -> Req {
    let channel_nodes: Vec<_> = channels
        .iter()
        .map(|name| dynamic.named("channel", name))
        .collect();
    let roles = vec![dynamic.named("role", "S"), dynamic.named("role", "R")];
    Req {
        kind,
        fragment: Fragment {
            channels: channel_nodes.clone(),
            roles: roles.clone(),
        },
        backend: None,
        assumptions: "met",
        premises: Premises {
            channels: channel_nodes
                .into_iter()
                .map(|node| {
                    let declared = dynamic
                        .linked()
                        .declarations()
                        .channel(&node)
                        .expect("a declared channel");
                    let premise = ChannelPremise {
                        ordering: declared.ordering.clone(),
                        delivery: declared.delivery,
                    };
                    (node, premise)
                })
                .collect(),
            roles: roles
                .into_iter()
                .map(|node| (node, Internality::Internal))
                .collect(),
        },
        sources: vec![dynamic.clause().clone()],
    }
}

/// A separating-witness record over `dynamic`, with `steps` in its value path.
pub fn witness(dynamic: &Dynamic, steps: Vec<ValuePathStep>) -> SeparatingWitnessRecord {
    let bounds = super::limits::bounds_with_cancel(fsl_replay::Cancel::new());
    let storage = super::limits::storage();
    let occurrence = OccurrenceKey::generated(dynamic.key(dynamic.clause()), &bounds, &storage)
        .expect("fixture occurrence fits its owner");
    SeparatingWitnessRecord {
        quantifier: Some(occurrence.clone()),
        deciding_comparison: None,
        operands: None,
        decision_path: None,
        deciding_element: fsl_replay::DecidingElement::Value(filament_exact::Value::Integer(
            filament_exact::Integer::from(600_i64),
        )),
        index: Some(2),
        value_path: RuntimeValuePath {
            observation: ObservationIdentity {
                authority: "fixture".to_owned(),
                identity: "o1".to_owned(),
            },
            subject: ValuePathSubject::Built(occurrence),
            steps,
        },
        trace_position: Some(TracePosition::new("frame-7".to_owned())),
    }
}
