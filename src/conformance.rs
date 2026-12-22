// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-205: finite global conformance, decided by FSL's explicit-state protocol
//! checker (EN-1) behind the dispatch boundary.
//!
//! FSL owns the decision procedure and its settlement (FSL FR-215, FR-217,
//! FR-636 "Agreement"): `check_protocol` explores every behaviour of the
//! protocol subject, and `settle_protocol_check` settles the outcome by FSL's
//! one map, checking a proof's certificate and replaying a counterexample. This
//! module adds no search, no temporal evaluation and no refinement; it makes
//! the two calls, carries FSL's record unchanged, and reads its truth and
//! basis for the dispatcher.
//!
//! The subject, the item, the certificate request and the replay are the
//! caller's to state, as FSL's own [`ProtocolItem`] states them: FSL's replay of
//! a counterexample recompiles from the caller's source, so the caller owns it.
//! A counterexample whose replay the caller cannot supply is settled by FSL as
//! a refused replay, never as `refuted`.

use filament_checked::model::capability::Capability;
use filament_exact::Stop;
use fsl_analyze::analyze::{
    analyze_items, derived_protocol_item, Engines, ProtocolDiagnosticSource, ProtocolItem,
};
use fsl_analyze::model_check::manifest::descriptor;
use fsl_analyze::zone_check::manifest as zone_manifest;
use fsl_eval::context::EvalContext;
use fsl_eval::simulation::protocol::ProtocolTransition;
use fsl_foundation::budget::OutputAdmission;
use fsl_replay::spine::ProtocolAnalysisRecord;
use fsl_replay::{
    CertificationPolicy, InconclusiveCause, ModelCheckRecord, SeparatingWitnessRecord,
    SettlementBasis, TerminalValue, Truth,
};
use fsl_route::deadlock::ProtocolTemporalItem;
use fsl_route::model_request::ModelRequest;
use fsl_route::request::{DerivedLimits, ItemKind};
use fsl_route::{BackendDescriptor, ProviderOrigin, RegistrationRefusal, Registry};
use fsl_semantics::family::{ClaimExtent, Requirements};
use ix_trace_rs::implements;

use crate::dispatch::{BackendResult, Binding};
use crate::disposition::{FailureCause, FslBoundary, FslReport};

/// FSL's settled record of one protocol check, unchanged.
#[derive(Debug)]
pub struct ConformanceResult {
    record: ModelCheckRecord<ProtocolTransition, ProtocolDiagnosticSource>,
}

impl ConformanceResult {
    /// FSL's record: terminal value, label, basis, truth, the limits the run
    /// used, and the counterexample FSL's replay reproduced.
    #[must_use]
    pub const fn record(&self) -> &ModelCheckRecord<ProtocolTransition, ProtocolDiagnosticSource> {
        &self.record
    }
}

impl BackendResult for ConformanceResult {
    fn truth(&self) -> Truth {
        self.record.truth()
    }

    fn basis(&self) -> SettlementBasis {
        self.record.basis()
    }

    /// EN-1's counterexample is its own protocol trace (FSpec FR-433), not a
    /// separating witness (FSpec FR-351), so the result carries none; the trace
    /// stays on [`ConformanceResult::record`].
    fn witness(&self) -> Option<&SeparatingWitnessRecord> {
        None
    }

    /// EN-1 writes no `native-run-result/2` protocol-analysis record.
    fn run_record(&self) -> Option<&ProtocolAnalysisRecord> {
        None
    }

    fn inconclusive(&self) -> Option<&InconclusiveCause> {
        match self.record.value() {
            TerminalValue::Inconclusive(cause) => Some(cause),
            _ => None,
        }
    }
}

/// EN-1's descriptor, to register at the
/// [`ProviderBoundary`](crate::dispatch::ProviderBoundary) beside
/// [`FslProtocolCheck`]. It advertises `temporal-satisfaction`; this library
/// adds no capability to it.
///
/// # Errors
///
/// FSL's registry refusal of the engine's own manifest.
pub fn engine_descriptor(origin: ProviderOrigin) -> Result<BackendDescriptor, RegistrationRefusal> {
    descriptor(origin)
}

/// What the caller states for one bound claim: FSL's protocol subject as the
/// request writer reads it, the EN-1 run over that subject, and the settings of
/// the derived items the request writes.
///
/// Deadlock freedom is a derived item of the protocol subject (FSpec FR-368):
/// its identity and the models its obligation resolves come from a written
/// request, never from the caller's statement of the run. The provider writes
/// that request from `temporal` and `limits`, and runs `run` as the item the
/// request writes.
pub struct ProtocolConformanceItem<'p, 'g, T> {
    /// The protocol subject as FSL's request writer reads it.
    pub temporal: ProtocolTemporalItem<'p, 'g, T>,
    /// The EN-1 run, certificate request and replay over the same subject.
    pub run: ProtocolItem<'p>,
    /// The caller's settings of the derived items; FSL's own default when the
    /// caller sets none.
    pub limits: DerivedLimits,
}

/// FSL's protocol checker as a provider. `supply` states the
/// [`ProtocolConformanceItem`] for each bound claim; EN-1 decides it.
pub struct FslProtocolCheck<S> {
    engines: Engines,
    registry: Registry,
    supply: S,
}

fn stopped<R>(context: &EvalContext<'_>, stop: Stop) -> FslReport<R> {
    match context.portable_stop(stop.clone(), None) {
        Ok(record) => FslReport::Stopped { stop, record },
        Err(not_stop) => FslReport::Failed(FailureCause::NotAStop(not_stop.0)),
    }
}

impl<S> FslProtocolCheck<S> {
    /// The provider that asks `supply` for the item of each claim.
    pub fn new(supply: S) -> Result<Self, RegistrationRefusal> {
        let mut registry = Registry::new();
        registry.register(descriptor(ProviderOrigin::Linked)?)?;
        registry.register(zone_manifest::descriptor(ProviderOrigin::Linked)?)?;
        Ok(Self {
            engines: Engines::fsl()?,
            registry,
            supply,
        })
    }
}

impl<'p, 'g, A, T, S> FslBoundary<Binding<A>, ConformanceResult> for FslProtocolCheck<S>
where
    T: Clone + Eq + 'p,
    S: FnMut(&Binding<A>) -> ProtocolConformanceItem<'p, 'g, T>,
{
    #[implements("FR-205-AC-1")]
    fn report(
        &mut self,
        binding: &Binding<A>,
        output_admission: &mut OutputAdmission,
        certification: CertificationPolicy,
        context: &mut EvalContext<'_>,
    ) -> FslReport<ConformanceResult> {
        let ProtocolConformanceItem {
            temporal,
            run,
            limits,
        } = (self.supply)(binding);
        let mut request = ModelRequest::new();
        request.protocol(
            &temporal,
            &Requirements::new(Capability::TemporalSatisfaction, ClaimExtent::Bounded),
        );
        let written = match request.derived(
            &self.registry,
            None,
            &limits,
            (context.bounds(), context.builder()),
        ) {
            Ok(written) => written,
            Err(stop) => return stopped(context, stop),
        };
        let Some(derived) = written
            .items()
            .iter()
            .find(|item| item.item_kind() == Some(ItemKind::DeadlockFreedom))
        else {
            return FslReport::Failed(FailureCause::AnalyzeRefused(
                "the protocol subject's request writes no deadlock-freedom item".to_owned(),
            ));
        };
        let Some(obligation) = written.obligation(derived.index()) else {
            return FslReport::Failed(FailureCause::NoRecord);
        };
        let item = match derived_protocol_item(derived, obligation, run) {
            Ok(item) => item,
            Err(refusal) => {
                return FslReport::Failed(FailureCause::AnalyzeRefused(refusal.to_string()));
            }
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
        match record.protocol_check {
            Some(record) => FslReport::Result(ConformanceResult { record: *record }),
            None => crate::engine::without_result(record, context),
        }
    }
}
