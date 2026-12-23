// SPDX-License-Identifier: AGPL-3.0-or-later
//! TC-009: caller-budget boundaries and the bidirectionally reconciled
//! source-site inventory.

use std::collections::BTreeSet;

use filament_exact::{Cancel, CancelCause};
use filament_protocol::bounds::inventory::{
    production_entries, production_inventory, production_sources, BoundaryCase, Budget,
    BudgetDimension, BudgetError, IncompleteCode, Inventory, InventoryEntry, InventoryError,
    LimitAuthority, SourceSite, Termination,
};
use filament_protocol::bounds::{SiteId, SiteKind};
use filament_protocol::ids::WorkflowInstanceId;
use ix_trace_rs::trace;

#[path = "support/limits.rs"]
mod limits;

// ---------------------------------------------------------------------------
// NFR-002-AC-3 / FR-016 — QProtocol caller-budget vocabulary and inventory
// ---------------------------------------------------------------------------

const CALLER_SITE: SiteId = SiteId::new("c30.fixture.caller-controlled-retention");
const CALLER_BOUNDARY: BoundaryCase = BoundaryCase::new("tc_009_caller_budget_boundaries");

fn caller_source() -> SourceSite {
    SourceSite::new(
        CALLER_SITE,
        "c30::fixture::retain",
        BudgetDimension::InputByte,
        SiteKind::Retention,
    )
}

fn caller_entry() -> InventoryEntry {
    InventoryEntry::new(
        caller_source(),
        LimitAuthority::ConsumerOwner,
        Termination::InputLength,
        IncompleteCode::BudgetExceeded,
        CALLER_BOUNDARY,
    )
}

#[trace("TC-009", "NFR-002-AC-3", "FR-016-AC-1")]
#[test]
fn tc_009_caller_budget_vocabulary_is_closed_and_exact() {
    let labels = BudgetDimension::ALL.map(BudgetDimension::as_str);
    assert_eq!(
        labels,
        [
            "input-byte",
            "definition",
            "node",
            "edge",
            "role",
            "message",
            "branch",
            "iteration",
            "active-instance",
            "observation",
            "lineage",
            "result-item",
            "derived-artifact",
            "output-byte",
            "resolution-entry-count",
            "resolution-bytes-digested",
            "resolution-deadline",
        ]
    );
    let unique: BTreeSet<_> = labels.into_iter().collect();
    assert_eq!(unique.len(), BudgetDimension::ALL.len());
}

#[trace("TC-009", "NFR-002-AC-3", "FR-016-AC-7")]
#[test]
fn tc_009_absent_zero_and_duplicate_grants_never_default_or_overwrite() {
    let absent = Budget::nothing_granted();
    assert_eq!(absent.grant_for(BudgetDimension::InputByte), None);
    assert_eq!(
        absent.clone().grant(BudgetDimension::InputByte, 0),
        Err(BudgetError::NonPositiveGrant {
            dimension: BudgetDimension::InputByte,
        })
    );
    let once = absent
        .grant(BudgetDimension::InputByte, 2)
        .expect("first positive grant");
    assert_eq!(
        once.grant(BudgetDimension::InputByte, 3),
        Err(BudgetError::DuplicateGrant {
            dimension: BudgetDimension::InputByte,
        }),
        "a second grant cannot silently replace the selected value"
    );
}

#[trace("TC-009", "NFR-002-AC-3")]
#[test]
fn tc_009_inventory_reconciliation_kills_delete_duplicate_orphan_and_unbound_mutants() {
    let source = caller_source();
    let entry = caller_entry();
    assert!(Inventory::reconcile(&[source], &[entry]).is_ok());

    assert_eq!(
        Inventory::reconcile(&[source], &[]),
        Err(InventoryError::MissingEntry { site: CALLER_SITE })
    );
    assert_eq!(
        Inventory::reconcile(&[source], &[entry, entry]),
        Err(InventoryError::DuplicateEntry { site: CALLER_SITE })
    );
    assert_eq!(
        Inventory::reconcile(&[], &[entry]),
        Err(InventoryError::OrphanEntry { site: CALLER_SITE })
    );
    assert_eq!(
        Inventory::reconcile(&[source, source], &[entry]),
        Err(InventoryError::DuplicateSource { site: CALLER_SITE })
    );

    let unbound = InventoryEntry::new(
        source,
        LimitAuthority::ConsumerOwner,
        Termination::InputLength,
        IncompleteCode::BudgetExceeded,
        BoundaryCase::UNASSIGNED,
    );
    assert_eq!(
        Inventory::reconcile(&[source], &[unbound]),
        Err(InventoryError::BoundaryUnassigned { site: CALLER_SITE })
    );

    let mismatched = InventoryEntry::new(
        SourceSite::new(
            CALLER_SITE,
            "c30::fixture::retain",
            BudgetDimension::OutputByte,
            SiteKind::Retention,
        ),
        LimitAuthority::ConsumerOwner,
        Termination::InputLength,
        IncompleteCode::BudgetExceeded,
        CALLER_BOUNDARY,
    );
    assert_eq!(
        Inventory::reconcile(&[source], &[mismatched]),
        Err(InventoryError::BindingMismatch { site: CALLER_SITE })
    );
}

#[trace("TC-009", "NFR-002-AC-1", "NFR-002-AC-3", "FR-016-AC-2")]
#[test]
fn tc_009_owner_site_inventory_is_bound_to_rust_implementations() {
    let inventory = production_inventory().expect("the production inventory reconciles");
    assert_eq!(inventory.entries(), production_entries());

    let owner_helpers = include_str!("support/limits.rs");
    assert!(owner_helpers.contains("pub struct Owner"));
    assert!(owner_helpers.contains("bounds: Bounds"));
    assert!(owner_helpers.contains("storage: StorageBudget"));
    assert!(owner_helpers.contains("pub fn context(&self) -> EvalContext<'_>"));
    assert!(owner_helpers.contains("context_for(&self.bounds)"));
    assert!(owner_helpers.contains("pub fn storage(&self) -> &StorageBudget"));

    let bounded_owner_sites: BTreeSet<_> =
        filament_protocol::bounds::inventory::bounded_owner_sites()
            .iter()
            .copied()
            .collect();
    assert_eq!(
        bounded_owner_sites,
        [
            "checked_package::admit",
            "compensation::Registration::derive",
            "compensation::Registry::observe",
            "conformance::FslBoundary::report",
            "declarations::Declarations::read",
            "deadline::Wait::new",
            "deadline::Wait::admit",
            "deadline::Wait::judge_candidate",
            "deadline::assess",
            "dispatch::carry_refusal",
            "dispatch::settle_bound",
            "disposition::settle_claim",
            "disposition::settle_claims",
            "dynamics::bind_occurrence",
            "dynamics::assess_joins",
            "dynamics::assess_loops",
            "engine::EngineResult::of",
            "engine::FslEngine::is_the_bound_claim",
            "engine::FslEngine::replay",
            "engine::FslEngine::report",
            "evidence::assess",
            "evidence::package",
            "history::IncrementalHistory::advance",
            "history::IncrementalHistory::new",
            "history::assess",
            "ids::Identity::new",
            "link::link",
            "observation_link::Link::retained_bytes",
            "refinement::decide",
            "refinement::Graph::bounded",
            "refinement::Graph::build",
            "refinement::Refinement::derive_witness",
            "refinement::explore_systems",
            "refinement::explore",
            "refinement::run_to",
            "refinement::lasso",
            "refinement::visible_bounded",
            "refinement::make_counterexample",
            "refinement::TransitionSystem::from_steps",
            "refinement::TransitionSystem::from_view",
            "refinement::step_system",
            "repro::ReproIdentity::new",
            "slot::evaluate",
        ]
        .into_iter()
        .collect(),
        "every protocol path that passes or uses request Bounds/StorageBudget is inventoried"
    );

    let site_ids: BTreeSet<_> = production_sources()
        .iter()
        .map(|site| site.id().as_str())
        .collect();
    assert_eq!(
        site_ids,
        [
            "delivery-index/member/retain",
            "resolution/entry/validate",
            "resolution/bytes/digest",
            "resolution/unit/deadline",
        ]
        .into_iter()
        .collect(),
        "the inventory names every live request-size and deadline charge site"
    );

    let covered: BTreeSet<_> = production_sources()
        .iter()
        .map(|site| site.dimension())
        .collect();
    assert_eq!(
        covered,
        [
            BudgetDimension::InputByte,
            BudgetDimension::ResolutionEntryCount,
            BudgetDimension::ResolutionBytesDigested,
            BudgetDimension::ResolutionDeadline,
        ]
        .into_iter()
        .collect(),
        "production charge sites use only size, search and deadline dimensions"
    );

    let source = |module: &str| match module {
        "delivery_index" => include_str!("../src/delivery_index.rs"),
        "checked_package" => include_str!("../src/checked_package.rs"),
        "compensation" => include_str!("../src/compensation/algebra.rs"),
        "conformance" => include_str!("../src/conformance.rs"),
        "declarations" => include_str!("../src/declarations.rs"),
        "deadline" => include_str!("../src/deadline.rs"),
        "dispatch" => include_str!("../src/dispatch.rs"),
        "disposition" => include_str!("../src/disposition.rs"),
        "dynamics" => include_str!("../src/dynamics.rs"),
        "engine" => include_str!("../src/engine.rs"),
        "evidence" => include_str!("../src/evidence.rs"),
        "history" => include_str!("../src/history.rs"),
        "ids" => include_str!("../src/ids.rs"),
        "link" => include_str!("../src/link.rs"),
        "observation_link" => include_str!("../src/observation_link.rs"),
        "refinement" => include_str!("../src/refinement.rs"),
        "repro" => include_str!("../src/repro.rs"),
        "slot" => include_str!("../src/slot.rs"),
        "version_lock" => include_str!("../src/version_lock.rs"),
        other => panic!("owner-site module {other} has no source mapping"),
    };
    for site in filament_protocol::bounds::inventory::bounded_owner_sites() {
        let (module, symbol) = site.split_once("::").expect("qualified owner site");
        let symbol = symbol.rsplit("::").next().expect("symbol tail");
        let declaration = format!("fn {symbol}");
        assert!(
            source(module).contains(&declaration),
            "inventory site {site} must name a Rust function in its recorded source file"
        );
    }

    // A name in the inventory is not evidence by itself. Bind representative
    // allocation, polling and replay entries to the guard in that exact Rust
    // function body, so deleting the checked guard breaks this case.
    for (module, function, guard, boundary_file, boundary) in [
        (
            "delivery_index",
            "pub fn new_bounded(",
            "resources.charge(INPUT_SOURCE.id(), bytes)",
            "tc_017",
            "tc_017_bounded_assembly_charges_exact_retained_bytes_before_the_index_exists",
        ),
        (
            "version_lock",
            "fn resolve_selected",
            "resources.charge(RESOLUTION_ENTRY_SOURCE.id(), entry_work)",
            "tc_013",
            "tc_013_each_resolution_budget_is_inclusive_one_short_and_fresh",
        ),
        (
            "version_lock",
            "fn resolve_selected",
            "resources.charge(RESOLUTION_BYTES_SOURCE.id(), required_bytes)",
            "tc_013",
            "tc_013_each_resolution_budget_is_inclusive_one_short_and_fresh",
        ),
        (
            "version_lock",
            "fn resolve_selected",
            "resources.run_resolution_unit(MANIFEST_UNIT,",
            "tc_013",
            "tc_013_each_resolution_budget_is_inclusive_one_short_and_fresh",
        ),
        (
            "deadline",
            "pub fn admit(",
            "retained_fact_bytes",
            "tc_154",
            "cancelled_or_storage_denied_admission_leaves_the_wait_unchanged",
        ),
        (
            "deadline",
            "pub fn admit(",
            "bounds.poll()",
            "tc_154",
            "cancelled_or_storage_denied_admission_leaves_the_wait_unchanged",
        ),
        (
            "refinement",
            "fn build(",
            "context.builder().reserve(estimate)",
            "tc_147",
            "an_extra_trace_yields_a_pair_of_runs",
        ),
        (
            "refinement",
            "fn closure(",
            "context.bounds().poll()",
            "tc_147",
            "an_extra_trace_yields_a_pair_of_runs",
        ),
        (
            "refinement",
            "fn after(",
            "context.builder().reserve(",
            "tc_147",
            "an_extra_trace_yields_a_pair_of_runs",
        ),
        (
            "refinement",
            "pub fn replay(",
            "Graph::bounded(",
            "tc_147",
            "a_counterexample_replays_and_an_altered_one_does_not",
        ),
        (
            "refinement",
            "pub fn decide(",
            "context.builder().reserve(",
            "tc_147",
            "an_extra_trace_yields_a_pair_of_runs",
        ),
        (
            "engine",
            "fn of(",
            "artifact.record(context.bounds(), context.builder())",
            "tc_209",
            "realizability_over_an_unbound_symbolic_capacity_is_fsls_unsupported_cause_unchanged",
        ),
    ] {
        let body = source_body(source(module), function)
            .unwrap_or_else(|| panic!("{module} has function {function}"));
        assert!(
            unspaced(body).contains(&unspaced(guard)),
            "{module}::{function} must retain its request-owner guard {guard}"
        );
        let boundary_source = match boundary_file {
            "tc_017" => include_str!("tc_017_delivery_index.rs"),
            "tc_013" => include_str!("../src/version_lock/tests.rs"),
            "tc_154" => include_str!("tc_154_settle_deadline_captures.rs"),
            "tc_147" => include_str!("tc_147_decide_protocol_refinement.rs"),
            "tc_209" => include_str!("tc_209_bind_symbolic_capacity.rs"),
            other => panic!("no trace source for {other}"),
        };
        assert!(
            source_body(boundary_source, boundary).is_some(),
            "{module}::{function} guard must have the recorded discriminating test {boundary}"
        );
    }
}

/// Source text without whitespace, so a guard the formatter wraps still matches.
fn unspaced(source: &str) -> String {
    source.split_whitespace().collect()
}

fn source_body<'a>(source: &'a str, declaration: &str) -> Option<&'a str> {
    let start = source.find(declaration)?;
    let body_open = source[start..].find('{')? + start;
    let mut depth = 0usize;
    let mut string = false;
    let mut escaped = false;
    let mut line_comment = false;
    let mut block_comment = 0usize;
    for (offset, byte) in source.as_bytes()[body_open..].iter().copied().enumerate() {
        let next = source.as_bytes().get(body_open + offset + 1).copied();
        if line_comment {
            if byte == b'\n' {
                line_comment = false;
            }
            continue;
        }
        if block_comment > 0 {
            if byte == b'/' && next == Some(b'*') {
                block_comment += 1;
            } else if byte == b'*' && next == Some(b'/') {
                block_comment -= 1;
            }
            continue;
        }
        if string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                string = false;
            }
            continue;
        }
        if byte == b'/' && next == Some(b'/') {
            line_comment = true;
        } else if byte == b'/' && next == Some(b'*') {
            block_comment = 1;
        } else if byte == b'"' {
            string = true;
        } else if byte == b'{' {
            depth += 1;
        } else if byte == b'}' {
            depth -= 1;
            if depth == 0 {
                return source.get(body_open..=body_open + offset);
            }
        }
    }
    None
}

#[trace("TC-009", "NFR-002-AC-3")]
#[test]
fn tc_009_production_inventory_mutants_fail_bidirectional_reconciliation() {
    let sources = production_sources();
    let entries = production_entries();
    assert_eq!(sources.len(), entries.len());

    for index in 0..sources.len() {
        let mut missing_entry = entries.to_vec();
        let removed = missing_entry.remove(index);
        assert_eq!(
            Inventory::reconcile(sources, &missing_entry),
            Err(InventoryError::MissingEntry {
                site: removed.source().id(),
            })
        );

        let mut missing_source = sources.to_vec();
        let removed = missing_source.remove(index);
        assert_eq!(
            Inventory::reconcile(&missing_source, entries),
            Err(InventoryError::OrphanEntry { site: removed.id() })
        );
    }

    let mut duplicate_entries = entries.to_vec();
    duplicate_entries.push(entries[0]);
    assert_eq!(
        Inventory::reconcile(sources, &duplicate_entries),
        Err(InventoryError::DuplicateEntry {
            site: entries[0].source().id(),
        })
    );

    let mut duplicate_sources = sources.to_vec();
    duplicate_sources.push(sources[0]);
    assert_eq!(
        Inventory::reconcile(&duplicate_sources, entries),
        Err(InventoryError::DuplicateSource {
            site: sources[0].id(),
        })
    );
}

/// A frontend deadline is carried by the request owner's cancellation handle
/// and reaches a real bounded protocol value allocation as a stop.
#[trace("TC-009", "NFR-002-AC-2", "FR-016-AC-6")]
#[test]
fn tc_009_deadline_cancellation_stops_request_owned_retention() {
    let cancel = Cancel::new();
    let owner = limits::Owner::new(cancel.clone());
    let context = owner.context();
    cancel.cancel(CancelCause::Deadline);

    let stopped = WorkflowInstanceId::new(b"request", "request", &context);
    assert!(
        matches!(
            stopped,
            Err(filament_exact::Stop::Cancelled {
                cause: CancelCause::Deadline,
            })
        ),
        "the request deadline stops a bounded value operation"
    );
    assert_eq!(cancel.tripped(), Some(CancelCause::Deadline));
}
