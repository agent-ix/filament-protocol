---
id: NFR-002
title: "Enforce protocol and caller resource bounds"
type: NFR
quality_attribute: performance_efficiency
relationships:
  - target: ix://agent-ix/filament-protocol/US-006
    type: derives_from
  - target: ix://agent-ix/filament-specification/NFR-020
    type: depends_on
  - target: ix://agent-ix/filament-protocol/FR-001
    type: constrains
  - target: ix://agent-ix/filament-protocol/FR-002
    type: constrains
  - target: ix://agent-ix/filament-protocol/FR-003
    type: constrains
  - target: ix://agent-ix/filament-protocol/FR-004
    type: constrains
  - target: ix://agent-ix/filament-protocol/FR-005
    type: constrains
  - target: ix://agent-ix/filament-protocol/FR-006
    type: constrains
  - target: ix://agent-ix/filament-protocol/FR-007
    type: constrains
  - target: ix://agent-ix/filament-protocol/FR-008
    type: constrains
---
# NFR-002: Enforce protocol and caller resource bounds

## Statement

The library SHALL enforce authored size limits, finite search bounds, request
value bounds, retained-storage budgets, deadlines and cancellation through the
single owner supplied for the request.

## Scope

Applies to strict reading, linking, compensation assessment, finite replay,
result construction, support-lineage validation, and E02 projection.

Size maxima are inclusive. The library checks a requested size before retaining
or constructing data and refuses it if it would exceed its maximum. Search
limits bound explored states or other finite search domains; they never count
work as a termination condition. The request owner is polled at bounded steps
and before retained copies so deadline and cancellation stops preserve their
typed cause. Engineering Assurance owns whole-process containment and external
resource enforcement.

This constraint propagates through containment. Where a requirement this
non-functional requirement constrains is an aggregating parent, the constraint
binds every requirement that parent `contains`, to the same extent and without
a separate edge per child. The `constrains` edges in the frontmatter name the
parents; enumerating each child instead would drift the moment a parent gains
one, which is the failure this repository has already paid for elsewhere.

## Rationale

Finite syntax alone does not prevent adversarial size or combinatorial cost.
Protocol authors supply semantic maxima and the request owner supplies execution
budgets; the implementation must enforce both without inventing a universal
threshold.

## Measurement and Evaluation

| Metric | Target | Threshold | Method |
| --- | --- | --- | --- |
| Authored size limits and request-owned storage limits with below/at/over controls | Every declared size boundary | 100% boundary discrimination | Test (TC-009) |
| Deadline and cancellation polling at bounded owner checkpoints | Every declared checkpoint | 100% typed stop discrimination | Test (TC-009) |
| Bounded step admitted after a size/search limit or owner stop | None | 0 cases | Test (TC-009) |
| Caller-controlled collection or traversal source sites missing or duplicated in the resource inventory | None | 0 unmatched sites or entries | Test (TC-009) |
| Business actions or compensations executed during assessment | None | 0 calls | Test (TC-009) |

## Verification

Retain a complete source-bound inventory of every reviewed Rust request/result
field and production path that can allocate, retain, queue, iterate, or traverse
caller-controlled data. Each unique entry identifies its owning interface,
limit authority, finite termination argument, typed
resource-incomplete code, and assigned TC-009 boundary case. Reconcile source
sites and inventory entries in both directions. Boundary tests exercise each
authored maximum and caller-supplied size limit immediately below, at, and above
its limit. Mutation tests delete and duplicate inventory entries, add an
unlisted source site, remove a boundary binding, and remove or reverse each
guard; each assigned bare-traced case must fail for the intended reason. An
action-capable test double proves that assessment invokes no business action or
compensation.

Maintain a separate exact list of protocol paths that pass or use the same
request-owned `Bounds` and `StorageBudget`. This list records owner propagation,
not generic work accounting, and includes the checked-package, identity,
temporal-evidence, deadline, replay, refinement and record-emission paths.

## Acceptance Criteria

| ID | Criteria | Verification |
| --- | --- | --- |
| NFR-002-AC-1 | Every authored maximum and caller-supplied size limit admits its exact inclusive boundary and returns a typed stop before retaining the smallest representable excess; removing or reversing its guard fails the assigned case. | Test (TC-009) |
| NFR-002-AC-2 | The request owner is polled at bounded checkpoints; deadline and cancellation preserve their typed stop cause and prevent later bounded work from starting. | Test (TC-009) |
| NFR-002-AC-3 | Every caller-controlled allocation, retention, queue, iteration and traversal source site has exactly one complete inventory entry and discriminating boundary case, and every deleted, duplicated, unlisted or boundary-unbound inventory mutation fails. | Test (TC-009) |
| NFR-002-AC-4 | An action-capable double records zero business-action and compensation calls during every assessment boundary case. | Test (TC-009) |

## Dependencies

- `ix://agent-ix/filament-specification/NFR-020` is the formal-clause source.
- [FR-001](../functional/FR-001-admit-selected-protocol-profile.md).
- [FR-002](../functional/FR-002-link-finite-protocol-representation.md).
- [FR-003](../functional/FR-003-assess-compensation-state.md).
- [FR-004](../functional/FR-004-assess-finite-global-conformance.md).
- [FR-005](../functional/FR-005-dispatch-independent-protocol-claims.md).
- [FR-006](../functional/FR-006-produce-canonical-protocol-results.md).
- [FR-007](../functional/FR-007-project-results-to-e02.md).
- [FR-008](../functional/FR-008-return-typed-refusals.md).
