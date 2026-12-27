// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-150, FR-152, FR-153, FR-302, FR-303: the provider that runs FSL's own
//! `protocol-analysis` engine behind the dispatch boundary.
//!
//! The engine, its descriptor and its result are FSL's (ADR-036). This module
//! adds no decision procedure: it builds the engine's `analyze` item from the
//! request the caller supplies, runs it on FSL's linked engines, and returns
//! the engine's record unchanged, so the dispatcher carries the witness as the
//! engine wrote it. A report FSL gives no result for stays the typed
//! `unsupported` path of FR-153. A supplied finite trace (FR-303) is replayed
//! by FSL's `finite-replay` item through FSL's public `settle_run` entry; this module
//! replays no step.

use filament_checked::model::capability::Capability;
use filament_contract_model::CheckedPackageV2;
use filament_exact::{NodeKey, Stop};
use filament_semantic_value::catalog::CatalogCode;
use filament_semantic_value::value_path::InvocationDocumentRef;
use fsl_analyze::analyze::document::{
    resolve_items, settle_run, AnalyzeDocumentError, AnalyzeRun, ItemSelection, Negotiate,
    ResolvedItem, SubjectSelection,
};
use fsl_analyze::analyze::{
    analyze_items, AnalysisSettlement, AnalyzeLimits, AnalyzeRecord, ClaimItem, Disposed,
    DispositionDiagnostic, DispositionKind, Engines, Payload, SourceProvision, SubjectBinding,
};
use fsl_analyze::protocol_analysis::manifest::descriptor;
use fsl_analyze::protocol_analysis::{
    projection_item, realizability_item, ProjectionRequest, ProtocolAnalysisArtifact,
    RealizabilityRequest,
};
use fsl_eval::context::EvalContext;
use fsl_foundation::budget::OutputAdmission;
use fsl_foundation::RequestIndex;
use fsl_package::wire_id::{WireGraph, WireIdError};
use fsl_package::CheckedPackage;
use fsl_replay::spine::{ProtocolAnalysisRecord, ProtocolAnalysisSettlement};
use fsl_replay::{
    CauseCodecError, CertificationPolicy, IncompleteCause, InconclusiveCause,
    SeparatingWitnessRecord, SettlementBasis, TerminalRecord, TerminalValue, Truth,
};
use fsl_route::routing::RouteDisposition;
use fsl_route::{
    BackendDescriptor, CandidateOutcome, ProviderOrigin, RegistrationRefusal, Registry,
};
use fsl_semantics::model::observation::DocumentRef;
use ix_trace_rs::implements;

use crate::dispatch::{replay_settlement, BackendResult, Binding, ProtocolClaimKind};
use crate::disposition::{FailureCause, FslBoundary, FslReport, UnsupportedCause};

/// The request the caller states for one claim, in the engine's own request
/// type. The key members and the run budget are the caller's to state; FSL
/// refuses an absent member (FR-572).
pub enum EngineRequest<'p> {
    /// A `local-projection` request.
    Projection(Box<ProjectionRequest>),
    /// A `realizability` request.
    Realizability(Box<RealizabilityRequest<'p>>),
    /// A `finite-replay` request carrying a supplied finite trace (FR-303).
    FiniteReplay(Box<FiniteReplayRequest<'p>>),
}

/// The request for a `finite-replay` claim, in FSL's own types: the members of
/// FSL's `AnalyzeRun` (FSL FR-621, FR-636) and the one item the caller
/// selects, which FSL's `resolve_items` resolves. The selection names the
/// claim, the `finite-replay` kind and the `trace` document, whose bytes are in
/// `binding.snapshots` under that reference. The caller states the item's
/// disposition; FSL reads the trace and replays it.
pub struct FiniteReplayRequest<'p> {
    /// The checked package the item's claim is in.
    pub package: &'p CheckedPackage,
    /// The request's shared subject binding.
    pub binding: SubjectBinding<'p>,
    /// The source bytes under every label the package names.
    pub provision: SourceProvision,
    /// The one item, as the caller states it.
    pub selection: ItemSelection,
    /// The caller's disposition of the item.
    pub disposition: RouteDisposition,
    /// The disposition's catalog diagnostic.
    pub diagnostic: Option<DispositionDiagnostic>,
    /// The invocation identity the caller selects (FSL FR-620-AC-19); never
    /// derived here.
    pub invocation: Option<InvocationDocumentRef>,
    /// The source observation identity the caller selects (FSL FR-620-AC-19);
    /// never derived here.
    pub source_observation: Option<DocumentRef>,
    /// FSL's run limits.
    pub limits: AnalyzeLimits,
}

/// FSL's engine descriptor, to register at the
/// [`ProviderBoundary`](crate::dispatch::ProviderBoundary) beside
/// [`FslEngine`].
///
/// # Errors
///
/// FSL's registry refusal of the engine's own manifest.
pub fn engine_descriptor(origin: ProviderOrigin) -> Result<BackendDescriptor, RegistrationRefusal> {
    descriptor(origin)
}

/// The result of a run of FSL's protocol analysis engine: for
/// `local-projection` and `realizability`, FSL's `analyze` record, unchanged,
/// and the FR-573 settlement read from its artifact; for `finite-replay`,
/// FSL's FR-331 terminal record of the replay, unchanged (FR-303).
#[derive(Debug)]
pub struct EngineResult {
    body: Body,
}

#[derive(Debug)]
enum Body {
    Analysis(Box<Analysis>),
    Replay(Box<TerminalRecord>),
}

#[derive(Debug)]
struct Analysis {
    record: AnalyzeRecord,
    run_record: ProtocolAnalysisRecord,
}

impl EngineResult {
    #[implements("FR-150-AC-20", "NFR-002-AC-2")]
    fn of(record: AnalyzeRecord, context: &EvalContext<'_>) -> Result<Self, EngineResultError> {
        let artifact = record
            .protocol_analysis
            .as_deref()
            .ok_or(EngineResultError::Failure(FailureCause::NoArtifact))?;
        // FSL writes the record for every result it settles; an engine that
        // cannot write it has failed, which is not an absent record.
        let run_record = artifact
            .record(context.bounds(), context.builder())
            .map_err(|error| match error {
                fsl_replay::spine::ProtocolRecordError::Witness(
                    CauseCodecError::Stopped(stop)
                    | CauseCodecError::IdentityComparison(stop)
                    | CauseCodecError::ProofBasisIdentityCopy(stop),
                )
                | fsl_replay::spine::ProtocolRecordError::Witness(CauseCodecError::ValueWire(
                    fsl_foundation::value_wire::ValueWireError::Stopped(stop),
                )) => EngineResultError::Stop(stop),
                other => {
                    EngineResultError::Failure(FailureCause::RunRecordRefused(other.to_string()))
                }
            })?;
        Ok(Self {
            body: Body::Analysis(Box::new(Analysis { record, run_record })),
        })
    }

    /// FSL's `analyze` record of a `local-projection` or `realizability`
    /// result, as the engine returned it; absent for a replay.
    #[must_use]
    pub fn record(&self) -> Option<&AnalyzeRecord> {
        match &self.body {
            Body::Analysis(analysis) => Some(&analysis.record),
            Body::Replay(_) => None,
        }
    }

    /// FSL's result artifact: the key and the outcome; absent for a replay.
    #[must_use]
    pub fn artifact(&self) -> Option<&ProtocolAnalysisArtifact> {
        self.record()?.protocol_analysis.as_deref()
    }

    /// FSL's FR-573 settlement of a `local-projection` or `realizability`
    /// result; absent for a replay.
    #[must_use]
    pub fn settlement(&self) -> Option<&ProtocolAnalysisSettlement> {
        match &self.body {
            Body::Analysis(analysis) => {
                Some(analysis.record.protocol_analysis.as_deref()?.settlement())
            }
            Body::Replay(_) => None,
        }
    }

    /// FSL's FR-331 terminal record of a `finite-replay` result, as the engine
    /// returned it (FR-303); absent for the other kinds.
    #[must_use]
    pub fn replay_record(&self) -> Option<&TerminalRecord> {
        match &self.body {
            Body::Replay(record) => Some(record),
            Body::Analysis(_) => None,
        }
    }
}

enum EngineResultError {
    Stop(Stop),
    Failure(FailureCause),
}

fn stopped_report<R>(context: &EvalContext<'_>, stop: Stop) -> FslReport<R> {
    match context.portable_stop(stop.clone(), None) {
        Ok(record) => FslReport::Stopped { stop, record },
        Err(not_stop) => FslReport::Failed(FailureCause::NotAStop(not_stop.0)),
    }
}

fn terminal_failure<R>(
    value: TerminalValue,
    code: Option<CatalogCode>,
    context: &EvalContext<'_>,
) -> FslReport<R> {
    match value {
        TerminalValue::Incomplete(IncompleteCause::KernelStopped(stop)) => {
            stopped_report(context, stop)
        }
        other => FslReport::Failed(settled_failure(other, code)),
    }
}

impl BackendResult for EngineResult {
    /// A replay's truth and basis are read from FSL's outcome axes of its
    /// terminal record (FR-303).
    fn truth(&self) -> Truth {
        match &self.body {
            Body::Analysis(_) => self.settlement().map_or(Truth::Unavailable, |s| s.truth),
            Body::Replay(record) => replay_settlement(record.value()).0,
        }
    }

    fn basis(&self) -> SettlementBasis {
        match &self.body {
            Body::Analysis(_) => self
                .settlement()
                .map_or(SettlementBasis::Unavailable, |s| s.basis),
            Body::Replay(record) => replay_settlement(record.value()).1,
        }
    }

    fn witness(&self) -> Option<&SeparatingWitnessRecord> {
        self.artifact()?.separating_witness()
    }

    fn run_record(&self) -> Option<&ProtocolAnalysisRecord> {
        match &self.body {
            Body::Analysis(analysis) => Some(&analysis.run_record),
            Body::Replay(_) => None,
        }
    }

    fn terminal_record(&self) -> Option<&TerminalRecord> {
        self.replay_record()
    }

    fn inconclusive(&self) -> Option<&InconclusiveCause> {
        match &self.settlement()?.value {
            TerminalValue::Inconclusive(cause) => Some(cause),
            _ => None,
        }
    }
}

/// FSL's protocol analysis engine as a provider. `supply` states the engine's
/// request for each bound claim; the engine decides it.
pub struct FslEngine<'p, S> {
    engines: Engines,
    package: &'p CheckedPackageV2,
    supply: S,
}

impl<'p, S> FslEngine<'p, S> {
    /// The provider over `package`, running FSL's linked engines.
    ///
    /// # Errors
    ///
    /// FSL's registry refusal of an engine's own manifest.
    pub fn new(package: &'p CheckedPackageV2, supply: S) -> Result<Self, RegistrationRefusal> {
        Ok(Self {
            engines: Engines::fsl()?,
            package,
            supply,
        })
    }
}

/// The cause of a `settle_run` error: FSL's refusal of the request is
/// [`FailureCause::AnalyzeRefused`] with its `Display` text; every other error
/// (an engine fault, an output-budget or codec failure, an allocation failure)
/// stopped the run and is carried as FSL's own error.
fn analyze_failure(error: AnalyzeDocumentError) -> FailureCause {
    match error {
        AnalyzeDocumentError::Refused(refusal) => FailureCause::AnalyzeRefused(refusal.to_string()),
        other => FailureCause::AnalyzeStopped(Box::new(other)),
    }
}

fn analyze_error_report<R>(error: AnalyzeDocumentError) -> FslReport<R> {
    match error {
        AnalyzeDocumentError::Stopped {
            stop: Some(stop),
            record,
        } => FslReport::Stopped { stop, record },
        other => FslReport::Failed(analyze_failure(other)),
    }
}

/// The cause of a failure FSL disposed of with `kind`: its diagnostic code when
/// it wrote one, otherwise the disposition itself.
fn disposed_failure(kind: DispositionKind, code: Option<CatalogCode>) -> FailureCause {
    code.map_or(
        FailureCause::DisposedWithoutDiagnostic(kind),
        FailureCause::Diagnostic,
    )
}

/// The cause of a failure FSL settled with `value`: its diagnostic code when it
/// wrote one, otherwise the settled value itself.
fn settled_failure(value: TerminalValue, code: Option<CatalogCode>) -> FailureCause {
    code.map_or_else(
        || FailureCause::SettledWithoutDiagnostic(Box::new(value)),
        FailureCause::Diagnostic,
    )
}

/// A report FSL gives no result for, with FSL's own diagnostic carried.
#[implements("FR-058-AC-4")]
pub(crate) fn without_result<R>(record: AnalyzeRecord, context: &EvalContext<'_>) -> FslReport<R> {
    match record.settlement {
        // FSL carries the unbound symbolic capacities unchanged (FSpec FR-785).
        AnalysisSettlement::Disposed(Disposed {
            kind: DispositionKind::RequiresBound,
            diagnostic:
                Some(DispositionDiagnostic {
                    payload: Payload::UnboundProtocolCapacities(capacities),
                    ..
                }),
            ..
        }) => FslReport::UnboundCapacity {
            capacities,
            construct: None,
        },
        // A requires-bound refusal, or an unbounded extent FSL refuses as
        // unsupported (FR-272), stays the typed requires-bound disposition
        // with FSL's diagnostic (the code and the kind, candidate and modes
        // of the unbounded extent). The analyze record names no domain, so no
        // outcome is stated.
        AnalysisSettlement::Disposed(Disposed {
            kind: DispositionKind::RequiresBound,
            diagnostic,
            ..
        })
        | AnalysisSettlement::Disposed(Disposed {
            kind: DispositionKind::Unsupported,
            diagnostic:
                diagnostic @ Some(DispositionDiagnostic {
                    payload: Payload::Unbounded { .. },
                    ..
                }),
            ..
        }) => FslReport::RequiresBound {
            outcome: None,
            diagnostic,
            construct: None,
        },
        AnalysisSettlement::Disposed(Disposed {
            kind: DispositionKind::Unsupported,
            diagnostic,
            ..
        }) => FslReport::Unsupported {
            cause: diagnostic
                .as_ref()
                .map_or_else(UnsupportedCause::requested_capability, |found| {
                    UnsupportedCause::RequestedCapability(found.code)
                }),
            construct: None,
        },
        // The request is refused for what the caller stated (an absent key
        // member, FR-572), not a failure of the engine.
        AnalysisSettlement::Disposed(Disposed {
            kind: DispositionKind::InvalidRequest,
            diagnostic: Some(found),
            ..
        }) => FslReport::Refusal(found.code),
        AnalysisSettlement::Disposed(Disposed {
            kind, diagnostic, ..
        }) => FslReport::Failed(disposed_failure(
            kind,
            diagnostic.as_ref().map(|found| found.code),
        )),
        AnalysisSettlement::Terminal(terminal) => {
            let code = terminal.diagnostic();
            if matches!(terminal.value(), TerminalValue::Declined { .. }) {
                code.map_or_else(
                    || terminal_failure(terminal.into_value(), None, context),
                    FslReport::Refusal,
                )
            } else {
                terminal_failure(terminal.into_value(), code, context)
            }
        }
    }
}

/// The caller's negotiation of the one replay item: the disposition and the
/// diagnostic it stated, which FSL settles the item with.
struct Stated(RouteDisposition, Option<DispositionDiagnostic>);

impl Negotiate for Stated {
    fn negotiate(
        &mut self,
        _item: &ClaimItem,
        _candidates: &CandidateOutcome,
        _bounds: &filament_exact::Bounds,
        _storage: &filament_exact::StorageBudget,
        _cancel: &filament_exact::Cancel,
    ) -> Result<(RouteDisposition, Option<DispositionDiagnostic>), Stop> {
        Ok((self.0.clone(), self.1.clone()))
    }
}

/// FSL's refusal of an item whose kind does not apply (FSL FR-507-AC-7). The
/// code is spelled as FSL's spec spells it; its owner is to publish it
/// (IR-1513).
const INAPPLICABLE_KIND: CatalogCode = CatalogCode::new("invalid_capability", "inapplicable-kind");

impl<S> FslEngine<'_, S> {
    /// Whether the replay item's claim is one of the dispatched claim's source
    /// identities, read in the package this engine is bound to.
    #[implements("FR-303-AC-9", "NFR-002-AC-2")]
    fn is_the_bound_claim<A>(
        &self,
        binding: &Binding<A>,
        claim: &NodeKey,
        context: &EvalContext<'_>,
    ) -> Result<bool, Stop> {
        let graph = match WireGraph::new(
            self.package
                .resolved_graph()
                .nodes
                .iter()
                .map(|n| &n.node_id),
            context.bounds(),
            context.builder(),
        ) {
            Ok(graph) => graph,
            Err(WireIdError::Stopped(stop)) => return Err(stop),
            Err(_) => return Ok(false),
        };
        for source in &binding.request.sources {
            match graph.key(source, context.bounds(), context.builder()) {
                Ok(key) if key == *claim => return Ok(true),
                Ok(_) => {}
                Err(WireIdError::Stopped(stop)) => return Err(stop),
                // One malformed source does not prove that a later source is
                // not the dispatched claim. Continue scanning the supplied
                // set; only a completed scan is a mismatch.
                Err(_) => continue,
            }
        }
        Ok(false)
    }

    /// Run FSL's `finite-replay` item (FSL FR-636) and read what it returned:
    /// a `proved` (or `refuted`) record is the result, a `declined` one FSL's
    /// refusal with its record, an `unsupported` one the typed unsupported
    /// path, and any other value a failure carrying FSL's diagnostic.
    fn replay<A>(
        &self,
        binding: &Binding<A>,
        request: FiniteReplayRequest<'_>,
        context: &mut EvalContext<'_>,
        certification: CertificationPolicy,
    ) -> FslReport<EngineResult> {
        let FiniteReplayRequest {
            package,
            binding: subject_binding,
            provision,
            selection,
            disposition,
            diagnostic,
            invocation,
            source_observation,
            limits,
        } = request;
        let mut registry = Registry::new();
        for descriptor in self.engines.registrations() {
            if let Err(refusal) = registry.register(descriptor.clone()) {
                return FslReport::Failed(FailureCause::AnalyzeRefused(refusal.to_string()));
            }
        }
        // FSL resolves the selection: an item it cannot route, or that names
        // no claim, settles without being negotiated.
        let subject = SubjectSelection::default_over(subject_binding.snapshots);
        let selections = [selection];
        let mut items = resolve_items(
            package,
            &subject,
            Some(&selections),
            &registry,
            &[package.checker_record().source().clone()],
            &subject_binding,
            &limits,
            context,
        );
        let [resolved] = items.as_mut_slice() else {
            return FslReport::Refusal(INAPPLICABLE_KIND);
        };
        if let ResolvedItem::Claim(claim) = resolved {
            if claim.item.kind != Capability::FiniteReplay {
                return FslReport::Refusal(INAPPLICABLE_KIND);
            }
            match self.is_the_bound_claim(binding, claim.item.claim.node(), context) {
                Ok(true) => {}
                Ok(false) => return FslReport::Failed(FailureCause::ReplayNotTheBoundClaim),
                Err(stop) => {
                    return match context.portable_stop(stop.clone(), None) {
                        Ok(record) => FslReport::Stopped { stop, record },
                        Err(not_stop) => FslReport::Failed(FailureCause::NotAStop(not_stop.0)),
                    };
                }
            }
        }
        let run = AnalyzeRun {
            package,
            binding: subject_binding,
            provision,
            items,
            engines: &self.engines,
            limits,
            certification,
            invocation,
            source_observation,
            selections: &selections,
        };
        let mut stated = Stated(disposition, diagnostic);
        let settled = match settle_run(run, &mut stated, context) {
            Ok(settled) => settled,
            Err(error) => return analyze_error_report(error),
        };
        let Some(record) = settled.records.into_iter().next() else {
            return FslReport::Failed(FailureCause::NoRecord);
        };
        match record.value() {
            TerminalValue::Proved { .. } | TerminalValue::Refuted => {
                FslReport::Result(EngineResult {
                    body: Body::Replay(Box::new(record)),
                })
            }
            TerminalValue::Declined { .. } => FslReport::Declined(Box::new(record)),
            // A requires-bound disposition reaches here too: a terminal
            // record holds no domain, so none can be rebuilt from it.
            TerminalValue::Unsupported(_) => FslReport::Unsupported {
                cause: record.diagnostic().map_or_else(
                    UnsupportedCause::requested_capability,
                    UnsupportedCause::RequestedCapability,
                ),
                construct: None,
            },
            _ => {
                let code = record.diagnostic();
                terminal_failure(record.into_value(), code, context)
            }
        }
    }
}

impl<'p, A, S> FslBoundary<Binding<A>, EngineResult> for FslEngine<'p, S>
where
    S: FnMut(&Binding<A>) -> EngineRequest<'p>,
{
    fn report(
        &mut self,
        binding: &Binding<A>,
        output_admission: &mut OutputAdmission,
        certification: CertificationPolicy,
        context: &mut EvalContext<'_>,
    ) -> FslReport<EngineResult> {
        let index = RequestIndex::new(0);
        // The request the caller supplies must be the claim's own kind.
        let item = match ((self.supply)(binding), binding.request.kind) {
            (EngineRequest::FiniteReplay(request), ProtocolClaimKind::FiniteReplay) => {
                return self.replay(binding, *request, context, certification);
            }
            (EngineRequest::Projection(request), ProtocolClaimKind::LocalProjection) => {
                projection_item(
                    index,
                    self.package,
                    *request,
                    context.bounds().limits().clone(),
                )
            }
            (EngineRequest::Realizability(request), ProtocolClaimKind::Realizability) => {
                realizability_item(
                    index,
                    self.package,
                    *request,
                    context.bounds().limits().clone(),
                )
            }
            // The supplied request is another kind than the claim's.
            _ => return FslReport::Refusal(INAPPLICABLE_KIND),
        };
        let mut records = match analyze_items(
            &self.engines,
            vec![item],
            context.bounds().cancel(),
            context,
            certification,
            output_admission,
        ) {
            Ok(records) => records,
            Err(refusal) => {
                return FslReport::Failed(FailureCause::AnalyzeRefused(refusal.to_string()));
            }
        };
        let Some(record) = records.pop() else {
            return FslReport::Failed(FailureCause::NoRecord);
        };
        if record.protocol_analysis.is_none() {
            return without_result(record, context);
        }
        match EngineResult::of(record, context) {
            Ok(result) => FslReport::Result(result),
            Err(EngineResultError::Stop(stop)) => stopped_report(context, stop),
            Err(EngineResultError::Failure(cause)) => FslReport::Failed(cause),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filament_eval::StorageLimits;
    use filament_exact::{Bounds, Cancel, CancelCause, ValueLimits};
    use fsl_eval::context::StorageSettings;
    use ix_trace_rs::trace;

    const CODE: CatalogCode = CatalogCode::new("invalid_runtime_input", "invalid-value");

    #[trace("TC-178", "FR-150-AC-20", "NFR-002-AC-2")]
    #[test]
    fn kernel_stopped_terminal_keeps_the_typed_stop_ahead_of_diagnostic() {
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
        let context = EvalContext::route_root(
            &bounds,
            StorageLimits::default(),
            StorageSettings {
                builder: "storage.builder_bytes",
                pending: "storage.pending_bytes",
            },
        );
        cancel.cancel(CancelCause::Deadline);
        let stop = bounds.poll().expect_err("the owner records the deadline");
        assert!(matches!(
            terminal_failure::<()>(
                TerminalValue::Incomplete(IncompleteCause::KernelStopped(stop.clone())),
                Some(CODE),
                &context,
            ),
            FslReport::Stopped { stop: returned, .. } if returned == stop
        ));
    }

    #[trace("TC-178", "FR-303-AC-10", "NFR-002-AC-2")]
    #[test]
    fn analyze_stopped_error_preserves_its_raw_stop_and_record() {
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
        let context = EvalContext::route_root(
            &bounds,
            StorageLimits::default(),
            StorageSettings {
                builder: "storage.builder_bytes",
                pending: "storage.pending_bytes",
            },
        );
        let stop = filament_exact::Stop::Cancelled {
            cause: CancelCause::Requested,
        };
        let record = context
            .portable_stop(stop.clone(), None)
            .expect("the requested cancellation is portable");
        let report = analyze_error_report::<()>(AnalyzeDocumentError::Stopped {
            stop: Some(stop.clone()),
            record: record.clone(),
        });
        assert!(matches!(
            report,
            FslReport::Stopped {
                stop: returned,
                record: returned_record,
            } if returned == stop && format!("{returned_record:?}") == format!("{record:?}")
        ));
    }

    #[trace("TC-164", "FR-150-AC-20")]
    #[test]
    fn a_disposition_with_no_diagnostic_fails_with_the_disposition_as_its_cause() {
        assert!(matches!(
            disposed_failure(DispositionKind::RequiresBound, None),
            FailureCause::DisposedWithoutDiagnostic(DispositionKind::RequiresBound)
        ));
        assert!(matches!(
            disposed_failure(DispositionKind::RequiresBound, Some(CODE)),
            FailureCause::Diagnostic(code) if code == CODE
        ));
    }

    #[trace("TC-178", "FR-303-AC-10")]
    #[test]
    fn only_fsls_refusal_of_the_request_is_the_refused_cause() {
        use fsl_analyze::analyze::AnalyzeRefusal;
        assert!(matches!(
            analyze_failure(AnalyzeDocumentError::from(
                AnalyzeRefusal::InvocationRequired
            )),
            FailureCause::AnalyzeRefused(_)
        ));
        assert!(matches!(
            analyze_failure(AnalyzeDocumentError::Fault),
            FailureCause::AnalyzeStopped(stopped)
                if matches!(*stopped, AnalyzeDocumentError::Fault)
        ));
    }

    #[trace("TC-164", "FR-150-AC-20")]
    #[test]
    fn a_refuted_record_with_no_diagnostic_fails_with_the_settled_value_as_its_cause() {
        assert!(matches!(
            settled_failure(TerminalValue::Refuted, None),
            FailureCause::SettledWithoutDiagnostic(value)
                if matches!(*value, TerminalValue::Refuted)
        ));
        assert!(matches!(
            settled_failure(TerminalValue::Refuted, Some(CODE)),
            FailureCause::Diagnostic(code) if code == CODE
        ));
    }
}
