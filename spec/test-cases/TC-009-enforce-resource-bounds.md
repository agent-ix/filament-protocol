---
id: TC-009
title: "Enforce every protocol resource boundary"
type: TC
relationships:
  - target: ix://agent-ix/filament-protocol/NFR-002
    type: verifies
---
# TC-009: Enforce every protocol resource boundary

## Description

Verify each authored protocol and caller-supplied resource boundary and
discriminate every guard.

## Test Procedure

Derive a resource inventory independently from every reviewed Rust interface and
production source site that allocates, retains, queues, iterates, or traverses
caller-controlled data, then reconcile it bidirectionally with the retained
inventory. For each declared size and named stage-local search dimension,
execute cases below, at, and above every authored maximum and one positive
caller-supplied limit. Exercise deadline and cancellation through a request-owned
owner at bounded checkpoints. Delete and duplicate each inventory entry, add an
otherwise valid unlisted source site, remove its boundary-case binding, and
remove or reverse each guard in isolated mutations. Substitute an action-capable
test double for business and compensation execution.

## Expected Results

Every bounded-owner path and every budget charge site has exactly one inventory
entry mapped to a real source path and discriminating case. Below-limit data
may be retained, every inclusive at-limit case remains eligible, and a size or
search-bound excess returns its typed stop before the excess item is retained or
the excess search state is entered. Deadline and cancellation preserve their
typed cause. No generic operation or allocation count controls termination. The implementation
reports elapsed overshoot only for a declared indivisible unit. Each inventory
or guard mutant is killed by its assigned test for the intended reason, and the
action-capable double records zero calls.

## Traceability
This test case additionally backs criteria on the object requirements FR-016, FR-017, which cite it as their verification. Those criteria are exercised by the same procedure above; a change here that stops exercising them is a change to their coverage, not only to this test case's.
