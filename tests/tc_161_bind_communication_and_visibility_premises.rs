// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-161: communication and visibility premises bound to projection and
//! realizability dispositions (FR-151).

mod support {
    pub mod dynamic;
    pub mod handoff;
    pub mod limits;
    pub mod standin;
}

use filament_checked::model::capability::Capability;
use filament_contract_model::CheckedNodeId;
use filament_protocol::declarations::Ordering;
use filament_protocol::dispatch::{
    dispatch, dispatch_claims, ClaimDisposition, ClaimRequest, DispositionRefusal, Internality,
    ProtocolClaimKind, ProtocolOutcome,
};
use filament_protocol::disposition::{ClaimSettlement, Disposition, FslReport};
use filament_semantic_value::bound::DomainKey;
use fsl_eval::simulation::RequiresBound;
use fsl_foundation::budget::{OutputAdmission, OutputAdmissionLimits};
use fsl_package::protocol_view::Delivery;
use fsl_replay::{
    Cancel, CertificationPolicy, DomainKind, InconclusiveCause, SettlementBasis, Truth,
};
use fsl_semantics::family::ClaimExtent;
use ix_trace_rs::trace;
use support::dynamic::Dynamic;
use support::standin::{always, request, serve, Boundary, Sentinel};

const KIND: ProtocolClaimKind = ProtocolClaimKind::Realizability;

fn sentinel() -> Sentinel {
    Sentinel::new("ok", Truth::Satisfied, SettlementBasis::ClosedScope)
}

fn serving() -> (Boundary, support::standin::Calls) {
    let mut boundary = Boundary::new();
    let calls = serve(
        &mut boundary,
        "backend",
        &[Capability::Realizability],
        always(sentinel()),
    );
    (boundary, calls)
}

#[test]
#[trace("TC-161", "FR-151-AC-1")]
fn the_backend_receives_and_the_disposition_retains_the_premises_as_authored() {
    let dynamic = Dynamic::with("workflow", 3);
    let (mut boundary, calls) = serving();
    let asked = request(&dynamic, KIND, &["Head", "Reject"]);
    let outcome = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &asked,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let received = calls.all();
    let [call] = received.as_slice() else {
        panic!("one call");
    };
    let declarations = dynamic.linked().declarations();
    for (index, node) in asked.fragment.channels.iter().enumerate() {
        assert_eq!(Some(&call.channels[index]), declarations.channel(node));
        assert_eq!(
            call.request.premises.channels[node],
            asked.premises.channels[node]
        );
    }
    for (index, node) in asked.fragment.roles.iter().enumerate() {
        assert_eq!(Some(&call.roles[index]), declarations.role(node));
        assert_eq!(
            call.request.premises.roles[node],
            asked.premises.roles[node]
        );
    }
    let ProtocolOutcome::Settled(ClaimSettlement::Result { premises, .. }) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(&premises, call);
}

#[test]
#[trace("TC-161", "FR-151-AC-2")]
fn requests_differing_in_one_premise_component_differ_in_identity_and_provenance() {
    let dynamic = Dynamic::with("workflow", 3);
    let base = request(&dynamic, KIND, &["Head"]);
    let (mut boundary, _) = serving();
    let base_binding = match dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &base,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    ) {
        ProtocolOutcome::Settled(ClaimSettlement::Result { premises, .. }) => premises,
        other => panic!("{other:?}"),
    };
    let mut retained = vec![base_binding];
    // The requester states a role's internality; the channel's components all
    // come from the linked declaration.
    for role in base.fragment.roles.clone() {
        let mut other = base.clone();
        let stated = other.premises.roles.get_mut(&role).expect("premise");
        *stated = Internality::External;
        assert_ne!(base, other);
        let (mut boundary, _) = serving();
        let settled = dispatch(
            &mut boundary,
            dynamic.linked().declarations(),
            &other,
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
        );
        let ProtocolOutcome::Settled(ClaimSettlement::Result { premises, .. }) = settled else {
            panic!("{settled:?}");
        };
        assert_eq!(premises.request, other);
        retained.push(premises);
    }
    for (left, first) in retained.iter().enumerate() {
        for second in &retained[left + 1..] {
            assert_ne!(first, second);
        }
    }
}

#[test]
#[trace("TC-161", "FR-151-AC-3")]
fn an_omitted_premise_refuses_only_that_disposition_and_calls_no_backend() {
    let dynamic = Dynamic::with("workflow", 3);
    let head = dynamic.named("channel", "Head");
    let role = dynamic.named("role", "S");
    let complete = request(&dynamic, KIND, &["Head"]);
    let mut no_channel = complete.clone();
    no_channel.premises.channels.remove(&head);
    let mut no_role = complete.clone();
    no_role.premises.roles.remove(&role);
    let (mut boundary, calls) = serving();
    let declarations = dynamic.linked().declarations();
    let settled = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        declarations,
        &[],
        &[
            ClaimRequest::GlobalConformance("conformant"),
            ClaimRequest::Protocol(no_channel),
            ClaimRequest::Protocol(no_role),
        ],
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert!(matches!(
        &settled[1],
        ClaimDisposition::Protocol(ProtocolOutcome::Refused(
            DispositionRefusal::AbsentChannelPremise(found)
        )) if found == &head
    ));
    assert!(matches!(
        &settled[2],
        ClaimDisposition::Protocol(ProtocolOutcome::Refused(
            DispositionRefusal::AbsentRoleInternality(found)
        )) if found == &role
    ));
    assert!(matches!(
        &settled[0],
        ClaimDisposition::GlobalConformance("conformant")
    ));
    assert_eq!(calls.len(), 0);
}

#[test]
#[trace("TC-161", "FR-151-AC-4")]
fn an_external_role_reaches_the_backend_as_external_and_nothing_more() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut asked = request(&dynamic, KIND, &["Head"]);
    let role = dynamic.named("role", "R");
    asked
        .premises
        .roles
        .insert(role.clone(), Internality::External);
    let (mut boundary, calls) = serving();
    dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &asked,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let received = calls.all();
    let [call] = received.as_slice() else {
        panic!("one call");
    };
    assert_eq!(call.request.premises.roles[&role], Internality::External);
    assert_eq!(call.request.premises.roles.len(), 2);
    assert_eq!(call.request.premises, asked.premises);
}

#[test]
#[trace("TC-161", "FR-151-AC-5")]
fn inconclusive_and_requires_bound_are_carried_and_hold_no_decided_truth() {
    let dynamic = Dynamic::with("workflow", 3);
    let asked = request(&dynamic, KIND, &["Head"]);
    // The backend's own `pending` is carried; a decided `satisfied` beside an
    // Inconclusive verdict is not.
    for (stated, expected) in [
        (Truth::Pending, Truth::Pending),
        (Truth::Satisfied, Truth::Unavailable),
    ] {
        let cause = InconclusiveCause::BoundReached { depth: 3 };
        let mut inconclusive = Sentinel::new("v6", stated, SettlementBasis::Unsettled);
        inconclusive.inconclusive = Some(cause);
        let mut boundary = Boundary::new();
        serve(
            &mut boundary,
            "backend",
            &[Capability::Realizability],
            always(inconclusive),
        );
        let outcome = dispatch(
            &mut boundary,
            dynamic.linked().declarations(),
            &asked,
            &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
            CertificationPolicy::AdmitAny,
            &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
        );
        assert_eq!(outcome.truth(), expected);
        let ProtocolOutcome::Settled(ClaimSettlement::Result { result, .. }) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(result.label, "v6");
        assert_eq!(result.truth, stated);
        assert_eq!(result.basis, SettlementBasis::Unsettled);
        assert!(matches!(
            result.inconclusive.as_ref(),
            Some(InconclusiveCause::BoundReached { depth: 3 })
        ));
    }

    let node = dynamic.key(&dynamic.named("control", "Bounded"));
    let ClaimExtent::Unbounded(domains) = ClaimExtent::from_domains(
        [(DomainKey::Node { node, path: vec![] }, DomainKind::Loop)]
            .into_iter()
            .collect(),
    ) else {
        panic!("an unbounded domain");
    };
    let bound = RequiresBound {
        domains: Some(domains),
        capacities: Vec::new(),
        clock_references: Vec::new(),
    };
    let mut boundary = Boundary::new();
    let reported = bound.clone();
    serve(
        &mut boundary,
        "backend",
        &[Capability::Realizability],
        Box::new(move |_| FslReport::RequiresBound {
            outcome: Some(reported.clone()),
            diagnostic: None,
            construct: None,
        }),
    );
    let outcome = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &asked,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert!(!matches!(
        outcome.truth(),
        Truth::Satisfied | Truth::Violated
    ));
    let ProtocolOutcome::Settled(ClaimSettlement::Disposition(Disposition::RequiresBound(carried))) =
        outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(carried.outcome, Some(bound));
}

#[test]
#[trace("TC-161", "FR-151-AC-6")]
fn a_refused_disposition_holds_no_decided_truth_and_the_restored_premise_is_sent_exactly() {
    let dynamic = Dynamic::with("workflow", 3);
    let head = dynamic.named("channel", "Head");
    let complete = request(&dynamic, KIND, &["Head"]);
    let mut omitted = complete.clone();
    omitted.premises.channels.remove(&head);
    let (mut boundary, calls) = serving();
    let refused = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &omitted,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert!(matches!(refused, ProtocolOutcome::Refused(_)));
    assert!(!matches!(
        refused.truth(),
        Truth::Satisfied | Truth::Violated
    ));
    // The refusal names the node only; it holds no value for the premise.
    assert!(matches!(
        &refused,
        ProtocolOutcome::Refused(DispositionRefusal::AbsentChannelPremise(found))
            if found == &head
    ));
    assert_eq!(calls.len(), 0);

    let mut restored = omitted;
    let value = complete.premises.channels[&head].clone();
    restored
        .premises
        .channels
        .insert(head.clone(), value.clone());
    dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &restored,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let received = calls.all();
    let [call] = received.as_slice() else {
        panic!("one call");
    };
    assert_eq!(call.request.premises.channels[&head], value);
}

#[test]
#[trace("TC-161", "FR-151-AC-8")]
fn a_requester_premise_that_disagrees_with_the_package_is_refused_alone() {
    let dynamic = Dynamic::with("workflow", 3);
    let head = dynamic.named("channel", "Head");
    let complete = request(&dynamic, KIND, &["Head"]);
    let declared = dynamic
        .linked()
        .declarations()
        .channel(&head)
        .expect("Head")
        .clone();
    let mut wrong_ordering = complete.clone();
    wrong_ordering
        .premises
        .channels
        .get_mut(&head)
        .expect("premise")
        .ordering = Ordering::Unordered;
    let mut wrong_delivery = complete;
    wrong_delivery
        .premises
        .channels
        .get_mut(&head)
        .expect("premise")
        .delivery = if declared.delivery == Delivery::AtMostOnce {
        Delivery::AtLeastOnce
    } else {
        Delivery::AtMostOnce
    };
    let (mut boundary, calls) = serving();
    let settled = dispatch_claims::<_, _, CheckedNodeId, _>(
        &mut boundary,
        dynamic.linked().declarations(),
        &[],
        &[
            ClaimRequest::Protocol(wrong_ordering),
            ClaimRequest::Protocol(wrong_delivery),
            ClaimRequest::GlobalConformance("conformant"),
        ],
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    for refused in &settled[..2] {
        assert!(matches!(
            refused,
            ClaimDisposition::Protocol(ProtocolOutcome::Refused(
                DispositionRefusal::SubstitutedChannelPremise(found)
            )) if found == &head
        ));
    }
    assert!(matches!(
        &settled[2],
        ClaimDisposition::GlobalConformance("conformant")
    ));
    assert_eq!(calls.len(), 0);
}

#[test]
#[trace("TC-161", "FR-151-AC-9")]
fn each_role_internality_is_the_bindings_own_and_an_omitted_one_is_refused() {
    let dynamic = Dynamic::with("workflow", 3);
    let mut asked = request(&dynamic, KIND, &["Head"]);
    let sender = dynamic.named("role", "S");
    let receiver = dynamic.named("role", "R");
    asked
        .premises
        .roles
        .insert(sender.clone(), Internality::Internal);
    asked
        .premises
        .roles
        .insert(receiver.clone(), Internality::External);
    let (mut boundary, calls) = serving();
    dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &asked,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    let received = calls.all();
    let [call] = received.as_slice() else {
        panic!("one call");
    };
    assert_eq!(call.request.premises.roles[&sender], Internality::Internal);
    assert_eq!(
        call.request.premises.roles[&receiver],
        Internality::External
    );
    // The checked role declarations carry no internality: it is read only
    // from the binding, so a role the binding omits is refused with no
    // backend call, never defaulted from the package.
    asked.premises.roles.remove(&receiver);
    let (mut boundary, calls) = serving();
    let outcome = dispatch(
        &mut boundary,
        dynamic.linked().declarations(),
        &asked,
        &mut OutputAdmission::new(OutputAdmissionLimits { projected_nodes: 0 }),
        CertificationPolicy::AdmitAny,
        &mut support::limits::Owner::new(filament_exact::Cancel::new()).context(),
    );
    assert!(matches!(
        &outcome,
        ProtocolOutcome::Refused(DispositionRefusal::AbsentRoleInternality(found))
            if found == &receiver
    ));
    assert_eq!(calls.len(), 0);
}
