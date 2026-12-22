// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-017: consumer-owned delivery-index validation.

use filament_protocol::bounds::inventory::{
    production_inventory, Budget, BudgetDimension, OperationOutcome, ResourceAccountant,
};
use filament_protocol::delivery_index::{
    CompiledDimension, DeliveryIndex, DeliveryIndexContents, DeliveryIndexError, DeliveryIndexKey,
    DeliveryRoot, IndexRead, IndexedInput, IndexedLimit, IndexedMember, IndexedMutation, InputRole,
    LimitDimension, MemberReadError, ProducerRevision, TemporalBindingRecord,
};
use filament_protocol::version_lock::EntryKey;
use ix_trace_rs::trace;
use filament_exact::{Bounds, Cancel, CancelCause, ValueLimits};

fn request_bounds(cancel: Cancel) -> Bounds {
    Bounds::new(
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
        cancel,
    )
}

fn key(root: &[u8], revision: &[u8]) -> DeliveryIndexKey {
    DeliveryIndexKey::new(DeliveryRoot::new(root), ProducerRevision::new(revision))
}

fn accountant(owner: &str, version: &str) -> EntryKey {
    EntryKey::new(owner.as_bytes(), version.as_bytes()).expect("fixture accountant")
}

fn contents(
    inputs: Vec<IndexedInput>,
    bindings: Vec<TemporalBindingRecord>,
    limits: Vec<IndexedLimit>,
    mutations: Vec<IndexedMutation>,
) -> DeliveryIndexContents {
    DeliveryIndexContents::new(
        IndexedMember::new(b"offer.json", b"{\n  \"exact\": true\n}\n"),
        b"artifact-ref:producer/2",
        inputs,
        b"temporal.json",
        bindings,
        limits,
        mutations,
    )
}

fn build(
    key: DeliveryIndexKey,
    contents: DeliveryIndexContents,
) -> Result<DeliveryIndex, DeliveryIndexError> {
    let inventory = production_inventory().expect("production sites reconcile");
    let budget = Budget::nothing_granted()
        .grant(BudgetDimension::InputByte, 1024 * 1024)
        .expect("positive byte budget");
    let mut resources = ResourceAccountant::new(budget, &inventory);
    let bounds = request_bounds(Cancel::new());
    match DeliveryIndex::new_bounded(key, contents, &bounds, &mut resources)
        .expect("request remains live")
    {
        OperationOutcome::Completed(index) => Ok(index),
        OperationOutcome::DomainError(error) => Err(error),
        other => panic!("generous fixture budget must not stop assembly: {other:?}"),
    }
}

fn observe(
    key: DeliveryIndexKey,
    read: IndexRead,
) -> OperationOutcome<DeliveryIndex, DeliveryIndexError> {
    let inventory = production_inventory().expect("production sites reconcile");
    let budget = Budget::nothing_granted()
        .grant(BudgetDimension::InputByte, 1024 * 1024)
        .expect("positive byte budget");
    let mut resources = ResourceAccountant::new(budget, &inventory);
    let bounds = request_bounds(Cancel::new());
    DeliveryIndex::observed(key, read, &bounds, &mut resources)
        .expect("request remains live")
}

fn valid() -> DeliveryIndex {
    build(
        key(b"delivery-a", b"producer-revision-1"),
        contents(
            vec![IndexedInput::new(
                InputRole::new(b"clock-input"),
                IndexedMember::new(b"clock.json", b"{ \"t\": 1 }\n"),
            )],
            vec![
                TemporalBindingRecord::new(b"producer", 4, b"clock-a.json"),
                TemporalBindingRecord::new(b"producer", 9, b"clock-b.json"),
            ],
            vec![
                IndexedLimit::new(
                    accountant("filament-protocol", "budget/1"),
                    LimitDimension::Protocol(BudgetDimension::InputByte),
                    12,
                ),
                IndexedLimit::new(
                    accountant("filament-spec-language", "compiled/1"),
                    LimitDimension::CompiledProtocol(CompiledDimension::PayloadBytes),
                    12,
                ),
            ],
            vec![IndexedMutation::new(b"wrong-wire", b"seal", b"bad.json")],
        ),
    )
    .expect("valid delivery index")
}

#[test]
#[trace("TC-017", "FR-018-AC-3", "FR-018-AC-6", "FR-018-AC-8", "FR-018-AC-9")]
fn tc_017_retains_exact_state_and_keeps_identity_separate() {
    let index = valid();
    assert_eq!(
        index.offer().bytes().as_bytes(),
        b"{\n  \"exact\": true\n}\n"
    );
    assert_eq!(
        index
            .input(&InputRole::new(b"clock-input"))
            .expect("indexed input")
            .bytes()
            .as_bytes(),
        b"{ \"t\": 1 }\n"
    );
    assert!(matches!(
        index.input(&InputRole::new(b"missing")),
        Err(DeliveryIndexError::UnindexedInputRole(role)) if role.as_bytes() == b"missing"
    ));
    assert_eq!(index.validate_temporal_declarations(&[4, 9]), Ok(()));
    assert_eq!(
        index.validate_temporal_declarations(&[4]),
        Err(DeliveryIndexError::SurplusDeclaration(9))
    );
    assert_eq!(
        index.validate_temporal_declarations(&[4, 9, 10]),
        Err(DeliveryIndexError::MissingDeclaration(10))
    );
    assert_eq!(
        index.validate_temporal_declarations(&[4, 4, 9]),
        Err(DeliveryIndexError::RepeatedDeclaration(4))
    );

    let same_identity_different_state = build(
        key(b"delivery-a", b"producer-revision-1"),
        contents(
            vec![],
            vec![],
            vec![],
            vec![IndexedMutation::new(b"different", b"other", b"other.json")],
        ),
    )
    .expect("state is not identity");
    assert_eq!(index, same_identity_different_state);
    assert_ne!(
        index,
        build(
            key(b"delivery-b", b"producer-revision-1"),
            contents(vec![], vec![], vec![], vec![])
        )
        .expect("other root")
    );
    assert_ne!(
        index,
        build(
            key(b"delivery-a", b"producer-revision-2"),
            contents(vec![], vec![], vec![], vec![])
        )
        .expect("other producer revision")
    );
}

#[test]
#[trace("TC-017", "FR-018-AC-3", "FR-018-AC-5", "FR-018-AC-9")]
fn tc_017_refuses_each_local_ambiguity_without_repair() {
    assert_eq!(
        build(
            key(b"", b"revision"),
            contents(vec![], vec![], vec![], vec![]),
        ),
        Err(DeliveryIndexError::EmptyDeliveryRoot)
    );
    assert_eq!(
        build(key(b"root", b""), contents(vec![], vec![], vec![], vec![]),),
        Err(DeliveryIndexError::EmptyProducerRevision)
    );
    let role = InputRole::new(b"clock-input");
    assert!(matches!(
        build(
            key(b"root", b"rev"),
            contents(
                vec![
                    IndexedInput::new(role.clone(), IndexedMember::new(b"one", b"1")),
                    IndexedInput::new(role, IndexedMember::new(b"two", b"2"))
                ],
                vec![],
                vec![],
                vec![]
            )
        ),
        Err(DeliveryIndexError::RepeatedInputRole(_))
    ));
    assert_eq!(
        build(
            key(b"root", b"rev"),
            contents(
                vec![],
                vec![
                    TemporalBindingRecord::new(b"owner", 2, b"two"),
                    TemporalBindingRecord::new(b"owner", 2, b"two-again")
                ],
                vec![],
                vec![]
            )
        ),
        Err(DeliveryIndexError::RepeatedDeclaration(2))
    );
    assert_eq!(
        build(
            key(b"root", b"rev"),
            contents(
                vec![],
                vec![
                    TemporalBindingRecord::new(b"owner", 9, b"nine"),
                    TemporalBindingRecord::new(b"owner", 4, b"four")
                ],
                vec![],
                vec![]
            )
        ),
        Err(DeliveryIndexError::UnsortedBindings {
            previous: 9,
            declaration: 4
        })
    );
    assert!(matches!(
        build(key(b"root", b"rev"), contents(vec![], vec![], vec![], vec![IndexedMutation::new(b"one", b"seal", b"one.json"), IndexedMutation::new(b"two", b"seal", b"two.json")])),
        Err(DeliveryIndexError::AmbiguousMutation(scenario)) if scenario.as_bytes() == b"seal"
    ));
    let duplicate = IndexedLimit::new(
        accountant("owner", "contract/1"),
        LimitDimension::Protocol(BudgetDimension::InputByte),
        1,
    );
    assert!(matches!(
        build(
            key(b"root", b"rev"),
            contents(vec![], vec![], vec![duplicate.clone(), duplicate], vec![])
        ),
        Err(DeliveryIndexError::RepeatedLimit {
            dimension: LimitDimension::Protocol(BudgetDimension::InputByte),
            ..
        })
    ));
}

#[test]
#[trace("TC-017", "FR-018-AC-5", "FR-018-AC-6")]
fn tc_017_preserves_every_adapter_absence_as_a_distinct_outcome() {
    assert_eq!(
        observe(key(b"", b"producer-revision-1"), IndexRead::MissingRoot),
        OperationOutcome::DomainError(DeliveryIndexError::EmptyDeliveryRoot)
    );
    let selected = key(b"delivery-a", b"producer-revision-1");
    assert!(matches!(
        observe(selected.clone(), IndexRead::MissingRoot),
        OperationOutcome::DomainError(DeliveryIndexError::MissingRoot(root)) if root.as_bytes() == b"delivery-a"
    ));
    assert!(matches!(
        observe(selected.clone(), IndexRead::MissingIndex),
        OperationOutcome::DomainError(DeliveryIndexError::MissingIndex(root)) if root.as_bytes() == b"delivery-a"
    ));
    assert!(matches!(
        observe(selected, IndexRead::Unreadable(filament_protocol::version_lock::ExactBytes::new(b"invalid json"))),
        OperationOutcome::DomainError(DeliveryIndexError::UnreadableIndex { reason, .. }) if reason.as_bytes() == b"invalid json"
    ));
    assert!(matches!(
        IndexedMember::observed(b"missing.json", Err(MemberReadError::Missing)),
        Err(DeliveryIndexError::MissingMember(path)) if path.as_bytes() == b"missing.json"
    ));
    assert!(matches!(
        IndexedMember::observed(b"unreadable.json", Err(MemberReadError::Unreadable(filament_protocol::version_lock::ExactBytes::new(b"permission")))),
        Err(DeliveryIndexError::UnreadableMember { path, reason })
            if path.as_bytes() == b"unreadable.json" && reason.as_bytes() == b"permission"
    ));
}

#[test]
#[trace("TC-017", "FR-018-AC-9")]
fn tc_017_limit_vocabulary_is_typed_and_ordered_without_substitution() {
    let index = valid();
    let limits = index.limits();
    assert!(matches!(
        limits[0].dimension(),
        LimitDimension::Protocol(BudgetDimension::InputByte)
    ));
    assert!(matches!(
        limits[1].dimension(),
        LimitDimension::CompiledProtocol(CompiledDimension::PayloadBytes)
    ));
    assert_ne!(limits[0].dimension(), limits[1].dimension());
}

#[test]
#[trace("TC-017", "NFR-002-AC-1", "NFR-002-AC-3")]
fn tc_017_bounded_assembly_charges_exact_retained_bytes_before_the_index_exists() {
    let inventory = production_inventory().expect("production sites reconcile");
    let bounded_contents = || {
        contents(
            vec![],
            vec![],
            vec![IndexedLimit::new(
                accountant("owner", "contract/1"),
                LimitDimension::Protocol(BudgetDimension::InputByte),
                1,
            )],
            vec![],
        )
    };
    let exact_retained_bytes = b"delivery-a".len()
        + b"producer-revision-1".len()
        + b"offer.json".len()
        + b"{\n  \"exact\": true\n}\n".len()
        + b"artifact-ref:producer/2".len()
        + b"temporal.json".len()
        + b"owner".len()
        + b"contract/1".len();
    let budget = Budget::nothing_granted()
        .grant(BudgetDimension::InputByte, exact_retained_bytes - 1)
        .expect("positive byte budget");
    let mut resources = ResourceAccountant::new(budget, &inventory);
    let bounds = request_bounds(Cancel::new());
    let outcome = DeliveryIndex::new_bounded(
        key(b"delivery-a", b"producer-revision-1"),
        bounded_contents(),
        &bounds,
        &mut resources,
    )
    .expect("request remains live");
    let OperationOutcome::ResourceIncomplete(incomplete) = outcome else {
        panic!("the one-byte budget must stop retention before an index exists");
    };
    assert_eq!(incomplete.dimension(), BudgetDimension::InputByte);
    assert_eq!(resources.usage().consumed(BudgetDimension::InputByte), 0);
    let invalid_budget = Budget::nothing_granted()
        .grant(BudgetDimension::InputByte, 1024 * 1024)
        .expect("positive byte budget");
    let mut invalid_resources = ResourceAccountant::new(invalid_budget, &inventory);
    let bounds = request_bounds(Cancel::new());
    let role = InputRole::new(b"clock-input");
    let invalid = contents(
        vec![
            IndexedInput::new(role.clone(), IndexedMember::new(b"one", b"1")),
            IndexedInput::new(role, IndexedMember::new(b"two", b"2")),
        ],
        vec![],
        vec![],
        vec![],
    );
    assert!(matches!(
        DeliveryIndex::new_bounded(
            key(b"delivery-a", b"producer-revision-1"),
            invalid,
            &bounds,
            &mut invalid_resources,
        )
        .expect("request remains live"),
        OperationOutcome::DomainError(DeliveryIndexError::RepeatedInputRole(_))
    ));
    assert!(
        invalid_resources
            .usage()
            .consumed(BudgetDimension::InputByte)
            > 0,
        "the retained-byte admission precedes duplicate validation"
    );
    let observed_budget = Budget::nothing_granted()
        .grant(BudgetDimension::InputByte, exact_retained_bytes - 1)
        .expect("positive byte budget");
    let mut observed_resources = ResourceAccountant::new(observed_budget, &inventory);
    let bounds = request_bounds(Cancel::new());
    assert!(matches!(
        DeliveryIndex::observed(
            key(b"delivery-a", b"producer-revision-1"),
            IndexRead::Present(bounded_contents()),
            &bounds,
            &mut observed_resources,
        )
        .expect("request remains live"),
        OperationOutcome::ResourceIncomplete(value)
            if value.dimension() == BudgetDimension::InputByte
    ));
    assert_eq!(
        observed_resources
            .usage()
            .consumed(BudgetDimension::InputByte),
        0,
        "the adapter-present path must not bypass bounded construction"
    );

    let sufficient = Budget::nothing_granted()
        .grant(BudgetDimension::InputByte, exact_retained_bytes)
        .expect("positive byte budget");
    let mut fresh = ResourceAccountant::new(sufficient, &inventory);
    let bounds = request_bounds(Cancel::new());
    assert!(matches!(
        DeliveryIndex::new_bounded(
            key(b"delivery-a", b"producer-revision-1"),
            bounded_contents(),
            &bounds,
            &mut fresh,
        )
        .expect("request remains live"),
        OperationOutcome::Completed(_)
    ));
    assert_eq!(
        fresh.usage().consumed(BudgetDimension::InputByte),
        exact_retained_bytes
    );
}

#[test]
#[trace("TC-017", "FR-018-AC-9", "NFR-002-AC-1")]
fn tc_017_cancelled_duplicate_scan_stops_before_validation_or_retention() {
    let inventory = production_inventory().expect("production sites reconcile");
    let budget = Budget::nothing_granted()
        .grant(BudgetDimension::InputByte, 1024 * 1024)
        .expect("positive byte budget");
    let mut resources = ResourceAccountant::new(budget, &inventory);
    let cancel = Cancel::new();
    let bounds = request_bounds(cancel.clone());
    cancel.cancel(CancelCause::Requested);

    assert!(matches!(
        DeliveryIndex::new_bounded(
            key(b"delivery-a", b"producer-revision-1"),
            bounded_contents(),
            &bounds,
            &mut resources,
        ),
        Err(filament_exact::Stop::Cancelled {
            cause: CancelCause::Requested
        })
    ));
    assert_eq!(
        resources.usage().consumed(BudgetDimension::InputByte),
        0,
        "cancellation is polled before retained-byte admission"
    );
}

#[test]
#[trace("TC-017", "FR-018-AC-9")]
fn tc_017_compiled_dimension_vocabulary_is_thirteen_members_in_exact_order() {
    // The exhaustive match fails to compile if a member is added or removed
    // without updating this test.
    fn position(value: CompiledDimension) -> usize {
        match value {
            CompiledDimension::PayloadBytes => 0,
            CompiledDimension::OutputBytes => 1,
            CompiledDimension::SourceBytes => 2,
            CompiledDimension::ContentBytes => 3,
            CompiledDimension::Sources => 4,
            CompiledDimension::Dependencies => 5,
            CompiledDimension::Definitions => 6,
            CompiledDimension::Models => 7,
            CompiledDimension::Declarations => 8,
            CompiledDimension::Entries => 9,
            CompiledDimension::References => 10,
            CompiledDimension::ByteWork => 11,
            CompiledDimension::Depth => 12,
        }
    }
    let expected = [
        CompiledDimension::PayloadBytes,
        CompiledDimension::OutputBytes,
        CompiledDimension::SourceBytes,
        CompiledDimension::ContentBytes,
        CompiledDimension::Sources,
        CompiledDimension::Dependencies,
        CompiledDimension::Definitions,
        CompiledDimension::Models,
        CompiledDimension::Declarations,
        CompiledDimension::Entries,
        CompiledDimension::References,
        CompiledDimension::ByteWork,
        CompiledDimension::Depth,
    ];
    assert_eq!(expected.len(), 13);
    for (index, member) in expected.iter().enumerate() {
        assert_eq!(position(*member), index);
    }
    // Shuffled input sorts back into the declared order with distinct keys.
    let mut shuffled: Vec<LimitDimension> = expected
        .iter()
        .rev()
        .map(|member| LimitDimension::CompiledProtocol(*member))
        .collect();
    shuffled.sort();
    let sorted: Vec<LimitDimension> = expected
        .iter()
        .map(|member| LimitDimension::CompiledProtocol(*member))
        .collect();
    assert_eq!(shuffled, sorted);
    assert!(sorted.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(
        LimitDimension::Protocol(BudgetDimension::ResolutionDeadline) < sorted[0],
        "every Protocol dimension sorts before every compiled-protocol dimension"
    );
}
