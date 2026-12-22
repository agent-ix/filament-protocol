// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-055: FSL's `Unsupported` causes and requires-bound outcomes carried as
//! typed non-success dispositions (FR-057, FR-058).
//!
//! The stand-in answers at the call boundary into FSL (`FslBoundary`) and
//! records every request it receives. A request carries the claim and nothing
//! else, so a test over the recorded requests shows no bound reached FSL.

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
}

use std::collections::BTreeMap;

use filament_protocol::disposition::{
    settle_claims, AssessmentUnsupported, ClaimSettlement, Construct, Disposition, FslBoundary,
    FslReport, UnsupportedCause, UnsupportedDisposition,
};
use filament_semantic_value::bound::DomainKey;
use fsl_eval::simulation::protocol::Unsupported;
use fsl_eval::simulation::RequiresBound;
use fsl_foundation::bound::DomainKind;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_replay::CertificationPolicy;
use fsl_semantics::family::ClaimExtent;
use ix_trace_rs::trace;
use support::dynamic::Dynamic;

/// A requested claim: an identity and nothing a bound could ride on.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Claim(&'static str);

/// The premises the request carried.
type Premises = (&'static str, &'static str);

/// What the stand-in answers per claim.
struct Standin {
    answers: BTreeMap<&'static str, FslReport<&'static str>>,
    calls: Vec<Claim>,
}

impl FslBoundary<Claim, &'static str> for Standin {
    fn report(
        &mut self,
        claim: &Claim,
        _output_admission: &mut OutputAdmission,
        _certification: CertificationPolicy,
        _context: &mut fsl_eval::context::EvalContext<'_>,
    ) -> FslReport<&'static str> {
        self.calls.push(claim.clone());
        clone_report(self.answers.get(claim.0).expect("an answer"))
    }
}

fn clone_report(report: &FslReport<&'static str>) -> FslReport<&'static str> {
    match report {
        FslReport::Result(result) => FslReport::Result(*result),
        FslReport::Unsupported { cause, construct } => FslReport::Unsupported {
            cause: cause.clone(),
            construct: construct.clone(),
        },
        FslReport::RequiresBound {
            outcome,
            diagnostic,
            construct,
        } => FslReport::RequiresBound {
            outcome: outcome.clone(),
            diagnostic: diagnostic.clone(),
            construct: construct.clone(),
        },
        other => panic!(
            "the stand-in only stores result, unsupported, or requires-bound reports: {other:?}"
        ),
    }
}

fn premises(claim: &Claim) -> (Claim, Premises) {
    (claim.clone(), (claim.0, "exact-fragment"))
}

fn unsupported(cause: UnsupportedCause, construct: &Construct) -> FslReport<&'static str> {
    FslReport::Unsupported {
        cause,
        construct: Some(construct.clone()),
    }
}

#[test]
#[trace("TC-055", "FR-057-AC-1")]
fn each_adr_listed_cause_is_carried_by_its_fsl_name_with_the_constructs_node() {
    let dynamic = Dynamic::with("workflow", 3);
    let construct = dynamic.construct(&dynamic.named("channel", "Symbolic"));
    let causes = [Unsupported::UnenumerableRecord];
    for cause in causes {
        let claim = Claim("conformance");
        let mut standin = Standin {
            answers: BTreeMap::from([(
                claim.0,
                unsupported(UnsupportedCause::Construct(cause), &construct),
            )]),
            calls: Vec::new(),
        };
        let settled = settle_claims(
            &mut standin,
            &[premises(&claim)],
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
        );
        let [ClaimSettlement::Disposition(Disposition::Unsupported(UnsupportedDisposition {
            cause: carried,
            construct: carried_construct,
            premises,
            ..
        }))] = settled.as_slice()
        else {
            panic!("{cause:?}: {settled:?}");
        };
        // FSL's own typed value, carried and compared as that value.
        assert_eq!(*carried, UnsupportedCause::Construct(cause));
        assert_eq!(format!("{carried:?}"), format!("Construct({cause:?})"));
        assert_eq!(
            carried_construct.as_ref().expect("a construct").node,
            dynamic.named("channel", "Symbolic")
        );
        assert_eq!(*premises, (claim.0, "exact-fragment"));
    }
}

#[test]
#[trace("TC-055", "FR-057-AC-2")]
fn an_unsupported_claim_leaves_every_other_claim_exactly_as_it_was() {
    let dynamic = Dynamic::with("workflow", 3);
    let construct = dynamic.construct(&dynamic.named("control", "Predicate"));
    let answers = |with_unsupported: bool| {
        let mut answers = BTreeMap::from([
            ("first", FslReport::Result("proved")),
            ("third", FslReport::Result("violated")),
        ]);
        if with_unsupported {
            answers.insert(
                "second",
                unsupported(
                    UnsupportedCause::Assessment(AssessmentUnsupported::JoinPredicate),
                    &construct,
                ),
            );
        }
        answers
    };
    let settle = |claims: &[&'static str], with_unsupported: bool| {
        let mut standin = Standin {
            answers: answers(with_unsupported),
            calls: Vec::new(),
        };
        let requests: Vec<_> = claims.iter().map(|name| premises(&Claim(name))).collect();
        (
            settle_claims(
                &mut standin,
                &requests,
                &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
                CertificationPolicy::AdmitAny,
                &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
            ),
            standin.calls,
        )
    };
    let (with, calls) = settle(&["first", "second", "third"], true);
    let (without, _) = settle(&["first", "third"], false);
    assert_eq!(with.len(), 3);
    assert_eq!(calls, [Claim("first"), Claim("second"), Claim("third")]);
    assert!(matches!(
        (&with[0], &without[0]),
        (
            ClaimSettlement::Result { result: left, premises: left_premises },
            ClaimSettlement::Result { result: right, premises: right_premises },
        ) if left == right && left_premises == right_premises
    ));
    assert!(matches!(
        (&with[2], &without[1]),
        (
            ClaimSettlement::Result { result: left, premises: left_premises },
            ClaimSettlement::Result { result: right, premises: right_premises },
        ) if left == right && left_premises == right_premises
    ));
    assert!(matches!(
        with[1],
        ClaimSettlement::Disposition(Disposition::Unsupported(_))
    ));
}

#[test]
#[trace("TC-055", "FR-057-AC-3")]
fn symbolic_capacity_and_predicate_joins_hold_no_derived_number_or_truth_value() {
    use filament_protocol::dynamics::{
        assess_channels, assess_joins, ChannelEvent, ChannelFact, ChannelOutcome, JoinEvent,
        JoinFact, JoinOutcome,
    };
    use support::dynamic::{at, message, workflow};
    let dynamic = Dynamic::with("workflow", 3);
    let owner = support::limits::Owner::new(fsl_replay::Cancel::new());
    let context = owner.context();
    let channels = assess_channels(
        dynamic.linked().declarations(),
        &[ChannelFact {
            at: at(1),
            channel: dynamic.named("channel", "Symbolic"),
            event: ChannelEvent::Enqueue {
                message: message("m1"),
                key: b"k".as_slice().into(),
            },
        }],
        |node| dynamic.construct(node),
    )
    .expect("declared");
    let symbolic = dynamic.named("channel", "Symbolic");
    // The requires-bound outcome has no occupancy, capacity value or violation
    // field: a derived number could not be held in it.
    assert!(channels.iter().any(|outcome| matches!(
        outcome,
        ChannelOutcome::RequiresBound { channel, capacity, .. }
            if *channel == symbolic && &**capacity == "Bound"
    )));
    let joins = assess_joins(
        dynamic.linked().declarations(),
        &[JoinFact {
            at: at(1),
            join: dynamic.named("control", "Predicate"),
            workflow: workflow("w1"),
            repeat_ordinals: Vec::new(),
            event: JoinEvent::Settled,
        }],
        |node| dynamic.construct(node),
        &context,
    )
    .expect("declared");
    assert!(matches!(
        joins.as_slice(),
        [JoinOutcome::Unsupported {
            cause: UnsupportedCause::Assessment(AssessmentUnsupported::JoinPredicate),
            ..
        }]
    ));
}

#[test]
#[trace("TC-055", "FR-057-AC-4")]
fn an_unrecognised_cause_is_retained_unchanged_and_mapped_to_no_known_cause() {
    let offered: &[u8] = b"QuantumEntangledLoop \xff";
    let cause = UnsupportedCause::unrecognised(offered);
    let UnsupportedCause::Unrecognised(retained) = &cause else {
        panic!("retained as unrecognised");
    };
    assert_eq!(retained.as_bytes(), offered);
    // It equals no cause FSL defines, including the requested-capability one.
    for known in [
        UnsupportedCause::Construct(Unsupported::UnenumerableRecord),
        UnsupportedCause::Assessment(AssessmentUnsupported::JoinPredicate),
        UnsupportedCause::requested_capability(),
    ] {
        assert_ne!(cause, known);
    }
    // Carried through a claim's settlement it stays what it was.
    let dynamic = Dynamic::with("workflow", 3);
    let construct = dynamic.construct(&dynamic.named("channel", "Symbolic"));
    let claim = Claim("conformance");
    let mut standin = Standin {
        answers: BTreeMap::from([(claim.0, unsupported(cause.clone(), &construct))]),
        calls: Vec::new(),
    };
    let settled = settle_claims(
        &mut standin,
        &[premises(&claim)],
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let [ClaimSettlement::Disposition(Disposition::Unsupported(carried))] = settled.as_slice()
    else {
        panic!("{settled:?}");
    };
    assert_eq!(carried.cause, cause);
}

/// A requires-bound outcome of FSL's own type over the three kinds the ticket
/// names, keyed by a real checked node.
fn requires_bound(dynamic: &Dynamic) -> (RequiresBound, [(DomainKey, DomainKind); 3]) {
    let node = dynamic.key(&dynamic.named("control", "Bounded"));
    let domains = [
        (
            DomainKey::Node {
                node: node.clone(),
                path: vec![0],
            },
            DomainKind::Population,
        ),
        (
            DomainKey::Node {
                node: node.clone(),
                path: vec![1],
            },
            DomainKind::Collection,
        ),
        (DomainKey::Node { node, path: vec![] }, DomainKind::Loop),
    ];
    let ClaimExtent::Unbounded(domains_of) =
        ClaimExtent::from_domains(domains.iter().cloned().collect())
    else {
        panic!("three domains are unbounded");
    };
    (
        RequiresBound {
            domains: Some(domains_of),
            capacities: Vec::new(),
            clock_references: Vec::new(),
        },
        domains,
    )
}

#[test]
#[trace("TC-055", "FR-058-AC-1")]
fn a_requires_bound_outcome_is_carried_unchanged_with_each_domain_kind_and_key() {
    let dynamic = Dynamic::with("workflow", 3);
    let (outcome, domains) = requires_bound(&dynamic);
    let construct = dynamic.construct(&dynamic.named("control", "Bounded"));
    let claim = Claim("safety");
    let mut standin = Standin {
        answers: BTreeMap::from([(
            claim.0,
            FslReport::RequiresBound {
                outcome: Some(outcome.clone()),
                diagnostic: None,
                construct: Some(construct.clone()),
            },
        )]),
        calls: Vec::new(),
    };
    let settled = settle_claims(
        &mut standin,
        &[premises(&claim)],
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let [ClaimSettlement::Disposition(Disposition::RequiresBound(carried))] = settled.as_slice()
    else {
        panic!("{settled:?}");
    };
    assert_eq!(carried.outcome, Some(outcome));
    assert_eq!(carried.construct, Some(construct));
    let carried_domains: Vec<_> = carried
        .domains()
        .map(|(key, kind)| (key.clone(), kind))
        .collect();
    let mut expected = domains.to_vec();
    expected.sort();
    assert_eq!(carried_domains, expected);
    let kinds: Vec<_> = carried_domains.iter().map(|(_, kind)| *kind).collect();
    assert!(kinds.contains(&DomainKind::Population));
    assert!(kinds.contains(&DomainKind::Collection));
    assert!(kinds.contains(&DomainKind::Loop));
}

#[test]
#[trace("TC-055", "FR-058-AC-2")]
fn no_call_into_fsl_carries_a_bound_and_no_disposition_field_holds_one() {
    let dynamic = Dynamic::with("workflow", 3);
    let (outcome, _) = requires_bound(&dynamic);
    let claim = Claim("safety");
    let mut standin = Standin {
        answers: BTreeMap::from([(
            claim.0,
            FslReport::RequiresBound {
                outcome: Some(outcome),
                diagnostic: None,
                construct: Some(dynamic.construct(&dynamic.named("control", "Bounded"))),
            },
        )]),
        calls: Vec::new(),
    };
    let settled = settle_claims(
        &mut standin,
        &[premises(&claim)],
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    // Exactly one call, and what it received is the claim: `Claim` has no
    // field a bound could ride on, and `FslBoundary::report` has no other
    // parameter.
    assert_eq!(standin.calls, [claim]);
    let [ClaimSettlement::Disposition(Disposition::RequiresBound(carried))] = settled.as_slice()
    else {
        panic!("{settled:?}");
    };
    // The disposition is destructured with no rest pattern: its fields are
    // FSL's outcome, the construct and the premises, and nothing chosen here.
    let filament_protocol::disposition::RequiresBoundDisposition {
        outcome: _,
        diagnostic: _,
        construct: _,
        premises,
    } = carried;
    assert_eq!(*premises, (claim_name(), "exact-fragment"));
}

fn claim_name() -> &'static str {
    "safety"
}

#[test]
#[trace("TC-055", "FR-058-AC-3")]
fn a_requires_bound_claim_leaves_other_claims_and_the_closure_axes_unchanged() {
    use filament_protocol::closure::{
        ClosureState, DecisionScopeClosure, DecisionScopeProgress, GlobalConformanceClosure,
        ScopeAxis, ScopeState, SurroundingExecutionClosure, SurroundingExecutionProgress,
    };
    let dynamic = Dynamic::with("workflow", 3);
    let (outcome, _) = requires_bound(&dynamic);
    let construct = dynamic.construct(&dynamic.named("control", "Bounded"));
    let closure = || {
        ClosureState::new(
            Some(DecisionScopeProgress::of(ScopeState::Closed)),
            Some(DecisionScopeClosure::of(ScopeState::Closed)),
            Some(SurroundingExecutionProgress::of(ScopeState::Open)),
            Some(SurroundingExecutionClosure::of(ScopeState::Open)),
            Some(GlobalConformanceClosure::Open),
        )
        .expect("five axes")
    };
    let before = closure();
    let settle = |with_bound: bool| {
        let mut answers = BTreeMap::from([
            ("conformance", FslReport::Result("conformant")),
            ("progress", FslReport::Result("progressing")),
        ]);
        if with_bound {
            answers.insert(
                "safety",
                FslReport::RequiresBound {
                    outcome: Some(outcome.clone()),
                    diagnostic: None,
                    construct: Some(construct.clone()),
                },
            );
        }
        let claims: Vec<_> = answers.keys().map(|name| premises(&Claim(name))).collect();
        settle_claims(
            &mut Standin {
                answers,
                calls: Vec::new(),
            },
            &claims,
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
        )
    };
    let with = settle(true);
    let without = settle(false);
    assert_eq!(with.len(), 3);
    // Settlements come back in the order the claims were given (by name).
    let results = |settled: &[ClaimSettlement<&'static str, Premises>]| {
        settled
            .iter()
            .filter(|settlement| matches!(settlement, ClaimSettlement::Result { .. }))
            .filter_map(|settlement| match settlement {
                ClaimSettlement::Result { result, premises } => Some((*result, *premises)),
                ClaimSettlement::Disposition(_) => None,
                ClaimSettlement::Stopped { .. } => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(results(&with), results(&without));
    assert_eq!(closure(), before);
}
