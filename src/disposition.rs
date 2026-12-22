// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-057, FR-058, FR-059: FSL's `Unsupported` causes and requires-bound
//! outcomes carried as typed non-success dispositions.
//!
//! FSL decides what a protocol construct can do; when it reports that it
//! cannot step a construct (`Unsupported`) or that a request names a domain
//! it has no bound for (`RequiresBound`), this module carries that report
//! unchanged, bound to the construct and to the exact premises of the request.
//! Nothing here approximates, truncates, defaults or completes the analysis:
//! neither disposition is a success, and the only calls a claim's settlement
//! makes into FSL carry the claim itself, never a bound.
//!
//! The premises are generic: the dispatcher of FR-005, FR-029 and FR-030 owns
//! the premise record and supplies it; this module retains it byte for byte.

use filament_checked::model::capability::Capability;
use filament_contract_model::{CheckedNodeId, CheckedPackageV2, CheckedSourceMapEntry};
use filament_exact::Stop;
use filament_semantic_value::bound::DomainKey;
use filament_semantic_value::catalog::CatalogCode;
use fsl_analyze::analyze::{DispositionDiagnostic, DispositionKind};
use fsl_eval::context::EvalContext;
use fsl_eval::simulation::RequiresBound;
use fsl_eval::simulation::protocol::{UnboundCapacity, Unsupported};
use fsl_foundation::BackendId;
use fsl_foundation::bound::DomainKind;
use fsl_foundation::budget::OutputAdmission;
use fsl_foundation::stop_record::StopRecord;
use fsl_replay::{CertificationPolicy, SettlementBasis, TerminalRecord, TerminalValue, Truth};

use crate::closure::AssessmentExecution;
use crate::declarations::LoopDeclaration;
use crate::link::source_locus;
use crate::refusal::catalog::RetainedBytes;

/// The checked node of a construct and the source-map entries available for
/// it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Construct {
    /// The checked node id.
    pub node: CheckedNodeId,
    /// The source locus, empty when the package records none.
    pub locus: Vec<CheckedSourceMapEntry>,
}

impl Construct {
    /// The construct at `node` of `package`.
    #[must_use]
    pub fn of(package: &CheckedPackageV2, node: &CheckedNodeId) -> Self {
        Self {
            node: node.clone(),
            locus: source_locus(package, node),
        }
    }
}

/// The cause of an `unsupported` disposition, as FSL reports it.
///
/// FSL's `Unsupported` publishes no name accessor, only the variant itself, so
/// the cause is carried as that typed value and compared as that value; its
/// name is the variant's, which is what a debug rendering of the carried
/// value shows.
#[derive(Clone, Debug)]
pub enum UnsupportedCause {
    /// A construct FSL's protocol system does not step, as FSL reported it.
    Construct(Unsupported),
    /// A construct FSL steps but this library's own assessment of an observed
    /// history does not (ADR-010: FSL owns the engines). No FSL `Unsupported`
    /// variant stands behind it.
    Assessment(AssessmentUnsupported),
    /// A claim or discharge no FSL engine serves, with FSL's own catalog code
    /// for it.
    RequestedCapability(CatalogCode),
    /// A cause the caller received from outside and could not type as either
    /// of the above, retained byte for byte and mapped to no known cause
    /// (FR-008).
    Unrecognised(RetainedBytes),
}

/// A construct this library's assessment of an observed history does not
/// assess, although FSL steps it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssessmentUnsupported {
    /// A `join predicate(..)`: the predicate is FSL's to evaluate.
    JoinPredicate,
    /// An unordered channel whose overflow loses its head or tail: FSL steps
    /// it over a send-ordered queue this library does not reconstruct.
    UnorderedLossSelector,
}

impl PartialEq for UnsupportedCause {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Construct(left), Self::Construct(right)) => left == right,
            (Self::Assessment(left), Self::Assessment(right)) => left == right,
            (Self::RequestedCapability(left), Self::RequestedCapability(right)) => left == right,
            (Self::Unrecognised(left), Self::Unrecognised(right)) => left == right,
            (
                Self::Construct(_)
                | Self::Assessment(_)
                | Self::RequestedCapability(_)
                | Self::Unrecognised(_),
                _,
            ) => false,
        }
    }
}

impl Eq for UnsupportedCause {}

impl UnsupportedCause {
    /// FSL's cause for a request no engine serves:
    /// `unsupported_projection`/`unsupported-requested-capability`, spelled
    /// as FSL spells it wherever it settles such an item. FSL exports no
    /// constant for it.
    #[must_use]
    pub const fn requested_capability() -> Self {
        Self::RequestedCapability(CatalogCode::new(
            "unsupported_projection",
            "unsupported-requested-capability",
        ))
    }

    /// A cause received as bytes this library cannot type, retained unchanged.
    #[must_use]
    pub fn unrecognised(name: &[u8]) -> Self {
        Self::Unrecognised(RetainedBytes::new(name))
    }
}

/// A warning a disposition carries beside its cause.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Warning {
    /// No accepted backend serves the capability kind the claim requires
    /// (FSL FR-290, this library's FR-153): the kind, and the backend the
    /// request named when it named one.
    UnservedCapability {
        /// The required capability kind.
        kind: Capability,
        /// The backend the request named, when it named one.
        backend: Option<BackendId>,
    },
    /// The backend that served a decisive result returned no
    /// `native-run-result/2` protocol-analysis record, so the witness the
    /// claim needs cannot be imported (FR-302): the required capability
    /// kind and the backend.
    NoRunRecord {
        /// The capability kind the claim required.
        kind: Capability,
        /// The backend that served it.
        backend: BackendId,
    },
}

/// An `unsupported` disposition (FR-241 `unsupported`): never false,
/// satisfied, conformant or successful, and the source of no derived result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnsupportedDisposition<P> {
    /// FSL's cause, by name.
    pub cause: UnsupportedCause,
    /// The construct, by checked node and locus; absent when the cause
    /// concerns the whole claim and no one construct.
    pub construct: Option<Construct>,
    /// The exact premises the request carried, unchanged.
    pub premises: P,
    /// The warnings the disposition carries.
    pub warnings: Vec<Warning>,
}

impl<P> UnsupportedDisposition<P> {
    /// The execution state: always `unsupported`.
    #[must_use]
    pub const fn execution(&self) -> AssessmentExecution {
        AssessmentExecution::Unsupported
    }

    /// The truth (FR-242): always `unavailable`.
    #[must_use]
    pub const fn truth(&self) -> Truth {
        Truth::Unavailable
    }

    /// The settlement basis (FR-243): always `unavailable`.
    #[must_use]
    pub const fn basis(&self) -> SettlementBasis {
        SettlementBasis::Unavailable
    }
}

/// A requires-bound disposition: FSL's outcome unchanged, with its unbounded
/// domains, when FSL names them, and FSL's diagnostic of the record. It is
/// non-success on its own axis, folded into no conformance,
/// progress or closure value, and carries no partial result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequiresBoundDisposition<P> {
    /// FSL's outcome, unchanged; absent when FSL's analyze record names none
    /// (an unbounded extent FSL refuses as unsupported), which is never
    /// rebuilt here.
    pub outcome: Option<RequiresBound>,
    /// FSL's diagnostic of the record (its code and payload), unchanged;
    /// absent when FSL wrote none.
    pub diagnostic: Option<DispositionDiagnostic>,
    /// The construct the bound is missing for; absent when the report names
    /// none.
    pub construct: Option<Construct>,
    /// The exact premises the request carried, unchanged.
    pub premises: P,
}

impl<P> RequiresBoundDisposition<P> {
    /// Each unbounded domain with the key and kind FSL names.
    pub fn domains(&self) -> impl Iterator<Item = (&DomainKey, DomainKind)> {
        self.outcome
            .as_ref()
            .and_then(|outcome| outcome.domains.as_ref())
            .into_iter()
            .flat_map(|domains| domains.iter())
    }
}

/// A requires-bound disposition for a protocol subject whose capacity binding
/// leaves `symbolic(<name>)` capacities unbound and nothing else unbounded
/// (FSpec FR-785): FSL's list unchanged, each name with the channels whose
/// queue uses it. When another root is unbounded too, FSL reports one
/// [`RequiresBoundDisposition`] whose outcome names the capacities with the
/// domains. Like it, this is non-success on its own axis and carries no
/// partial result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnboundCapacityDisposition<P> {
    /// FSL's unbound capacity names, unchanged.
    pub capacities: Vec<UnboundCapacity>,
    /// The construct the bound is missing for; absent when the report names
    /// none.
    pub construct: Option<Construct>,
    /// The exact premises the request carried, unchanged.
    pub premises: P,
}

/// A typed non-success disposition. It has no success variant.
#[derive(Debug)]
pub enum Disposition<P> {
    /// FSL reported an `Unsupported` cause, or no engine serves the request.
    Unsupported(UnsupportedDisposition<P>),
    /// FSL reported unbounded domains.
    RequiresBound(RequiresBoundDisposition<P>),
    /// FSL reported only unbound symbolic capacities (FSpec FR-785).
    UnboundCapacity(UnboundCapacityDisposition<P>),
    /// FSL's backend returned a refusal, by its catalog code.
    Refused(RefusedDisposition<P>),
    /// The selected backend failed for exactly this claim.
    Failed(FailedDisposition<P>),
}

/// A refusal the backend returned, carried by its catalog code. It holds no
/// truth `satisfied` or `violated`.
#[derive(Debug)]
pub struct RefusedDisposition<P> {
    /// The backend's code, in its own vocabulary.
    pub code: CatalogCode,
    /// FSL's declined terminal record when the refusal is a decline of a
    /// supplied trace (FR-303): its diagnostic detail (the step position, the
    /// document path) is FSL's, unchanged.
    pub record: Option<Box<TerminalRecord>>,
    /// The exact premises the request carried, unchanged.
    pub premises: P,
}

/// Why a selected backend failed for one claim, in FSL's own vocabulary where
/// FSL publishes one. No failure is reported without a cause.
#[derive(Debug)]
pub enum FailureCause {
    /// The kernel returned a semantic or physical outcome that is not a
    /// portable bounded stop. The exact owner value is retained.
    NotAStop(Stop),
    /// The backend reported this diagnostic code.
    Diagnostic(CatalogCode),
    /// FSL settled the item with this terminal value and wrote no diagnostic
    /// for it.
    SettledWithoutDiagnostic(Box<TerminalValue>),
    /// FSL disposed of the item with this disposition and wrote no
    /// diagnostic for it.
    DisposedWithoutDiagnostic(DispositionKind),
    /// FSL returned no record for the item it was asked to run.
    NoRecord,
    /// FSL returned a record for the item with no protocol-analysis artifact.
    NoArtifact,
    /// FSL's artifact could not be written as its `native-run-result/2`
    /// record (FSpec FR-352), which no settled result is meant to do. FSL's
    /// error text.
    RunRecordRefused(String),
    /// FSL's `analyze` entry refused the request before running its item (an
    /// unadmitted subject binding or an unprovisioned source): the `Display`
    /// text of FSL's refusal (FR-303).
    AnalyzeRefused(String),
    /// FSL's `settle_run` stopped without refusing the request: an engine
    /// fault, an output-budget or codec failure or a failed allocation, as
    /// FSL's own error. The run is incomplete (FR-303).
    AnalyzeStopped(Box<fsl_analyze::analyze::document::AnalyzeDocumentError>),
    /// The replay request is not for the claim the engine was asked to settle:
    /// its item's claim is none of the dispatched claim's source identities in
    /// the engine's bound package (FR-303).
    ReplayNotTheBoundClaim,
    /// FSL refused to compare the result witness with its run record.
    WitnessComparison(String),
}

/// A selected backend's failure for one claim, with its cause.
#[derive(Debug)]
pub struct FailedDisposition<P> {
    /// Why the backend failed.
    pub cause: FailureCause,
    /// The exact premises the request carried, unchanged.
    pub premises: P,
}

/// What FSL reported for one claim.
#[derive(Debug)]
pub enum FslReport<R> {
    /// Bounded execution stopped; the owner's Stop and its portable record.
    Stopped {
        /// The exact stop returned by the owner.
        stop: Stop,
        /// The stop record produced from that same owner and context.
        record: Box<StopRecord>,
    },
    /// FSL's result, carried unchanged by the caller's own result type.
    Result(R),
    /// FSL reported an `Unsupported` cause for a construct.
    Unsupported {
        /// The cause.
        cause: UnsupportedCause,
        /// The construct, when the report names one.
        construct: Option<Construct>,
    },
    /// FSL reported a requires-bound outcome for a construct.
    RequiresBound {
        /// The outcome, unchanged; absent when FSL names none.
        outcome: Option<RequiresBound>,
        /// FSL's diagnostic of the record, unchanged.
        diagnostic: Option<DispositionDiagnostic>,
        /// The construct, when the report names one.
        construct: Option<Construct>,
    },
    /// FSL reported only unbound symbolic capacities (FSpec FR-785), unchanged.
    UnboundCapacity {
        /// FSL's unbound capacity names.
        capacities: Vec<UnboundCapacity>,
        /// The construct, when the report names one.
        construct: Option<Construct>,
    },
    /// FSL's backend returned a refusal, by its catalog code.
    Refusal(CatalogCode),
    /// FSL declined a supplied trace (FR-303): its `declined` terminal record,
    /// unchanged, whose diagnostic code is the refusal's code.
    Declined(Box<TerminalRecord>),
    /// The selected backend failed.
    Failed(FailureCause),
}

impl<R> FslReport<R> {
    /// The same report with its result, when it has one, passed through `f`.
    pub fn map<S>(self, f: impl FnOnce(R) -> S) -> FslReport<S> {
        match self {
            Self::Result(result) => FslReport::Result(f(result)),
            Self::Stopped { stop, record } => FslReport::Stopped { stop, record },
            Self::Unsupported { cause, construct } => FslReport::Unsupported { cause, construct },
            Self::RequiresBound {
                outcome,
                diagnostic,
                construct,
            } => FslReport::RequiresBound {
                outcome,
                diagnostic,
                construct,
            },
            Self::UnboundCapacity {
                capacities,
                construct,
            } => FslReport::UnboundCapacity {
                capacities,
                construct,
            },
            Self::Refusal(code) => FslReport::Refusal(code),
            Self::Declined(record) => FslReport::Declined(record),
            Self::Failed(cause) => FslReport::Failed(cause),
        }
    }
}

/// The call boundary into FSL's protocol analysis.
///
/// The caller passes the request's one execution context through this seam,
/// so providers share its limits, cancellation handle and live-storage owner.
/// A report is a result, a refusal FSL's backend returned, an
/// `Unsupported` cause or requires-bound outcome with an optional construct,
/// or a failure of the backend; a disposition carries its own warnings.
pub trait FslBoundary<C, R> {
    /// Ask FSL about `claim`.
    fn report(
        &mut self,
        claim: &C,
        output_admission: &mut OutputAdmission,
        certification: CertificationPolicy,
        context: &mut EvalContext<'_>,
    ) -> FslReport<R>;
}

/// One claim's settlement, independent of every other claim's.
// A settlement is built once per claim and matched by the caller; boxing the
// disposition would only hide the variant callers match on.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum ClaimSettlement<R, P> {
    /// Bounded execution stopped before a claim verdict.
    Stopped {
        /// The exact stop returned by the owner.
        stop: Stop,
        /// The stop record produced from that same owner and context.
        record: Box<StopRecord>,
        /// The premises of the request.
        premises: P,
    },
    /// FSL answered; the result is carried with the request's premises.
    Result {
        /// FSL's result, unchanged.
        result: R,
        /// The premises of the request.
        premises: P,
    },
    /// FSL reported no result for the claim.
    Disposition(Disposition<P>),
}

/// Settle one claim against `boundary`, binding the report to `premises`.
pub fn settle_claim<C, R, P>(
    boundary: &mut (impl FslBoundary<C, R> + ?Sized),
    claim: &C,
    premises: P,
    output_admission: &mut OutputAdmission,
    certification: CertificationPolicy,
    context: &mut EvalContext<'_>,
) -> ClaimSettlement<R, P> {
    match boundary.report(claim, output_admission, certification, context) {
        FslReport::Stopped { stop, record } => ClaimSettlement::Stopped {
            stop,
            record,
            premises,
        },
        FslReport::Result(result) => ClaimSettlement::Result { result, premises },
        FslReport::Unsupported { cause, construct } => {
            ClaimSettlement::Disposition(Disposition::Unsupported(UnsupportedDisposition {
                cause,
                construct,
                premises,
                warnings: Vec::new(),
            }))
        }
        FslReport::Refusal(code) => {
            ClaimSettlement::Disposition(Disposition::Refused(RefusedDisposition {
                code,
                record: None,
                premises,
            }))
        }
        FslReport::Declined(record) => match record.diagnostic() {
            Some(code) => ClaimSettlement::Disposition(Disposition::Refused(RefusedDisposition {
                code,
                record: Some(record),
                premises,
            })),
            None => ClaimSettlement::Disposition(Disposition::Failed(FailedDisposition {
                cause: FailureCause::SettledWithoutDiagnostic(Box::new((*record).into_value())),
                premises,
            })),
        },
        FslReport::Failed(cause) => {
            ClaimSettlement::Disposition(Disposition::Failed(FailedDisposition { cause, premises }))
        }
        FslReport::RequiresBound {
            outcome,
            diagnostic,
            construct,
        } => ClaimSettlement::Disposition(Disposition::RequiresBound(RequiresBoundDisposition {
            outcome,
            diagnostic,
            construct,
            premises,
        })),
        FslReport::UnboundCapacity {
            capacities,
            construct,
        } => {
            ClaimSettlement::Disposition(Disposition::UnboundCapacity(UnboundCapacityDisposition {
                capacities,
                construct,
                premises,
            }))
        }
    }
}

/// Settle each of `claims` against `boundary`: exactly one settlement per
/// claim, in order, none derived from another claim's.
pub fn settle_claims<C, R, P: Clone>(
    boundary: &mut (impl FslBoundary<C, R> + ?Sized),
    claims: &[(C, P)],
    output_admission: &mut OutputAdmission,
    certification: CertificationPolicy,
    context: &mut EvalContext<'_>,
) -> Vec<ClaimSettlement<R, P>> {
    claims
        .iter()
        .map(|(claim, premises)| {
            settle_claim(
                boundary,
                claim,
                premises.clone(),
                output_admission,
                certification,
                context,
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// FR-059: loop invariant and variant stay undischarged
// ---------------------------------------------------------------------------

/// A loop proof's discharge status. FSL serves no engine that discharges a
/// `repeat`'s invariant or variant, so this library produces exactly one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DischargeStatus {
    /// Declared, and not discharged.
    Undischarged,
}

/// A loop's declared invariant and variant, referenced by checked node and
/// carried as undischarged. No invariant check, variant rank or termination
/// verdict appears here or in any result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoopProof {
    /// The `repeat` control.
    pub control: CheckedNodeId,
    /// The invariant node, when declared.
    pub invariant: Option<CheckedNodeId>,
    /// The variant node, when declared.
    pub variant: Option<CheckedNodeId>,
    /// Always [`DischargeStatus::Undischarged`].
    pub status: DischargeStatus,
}

impl LoopProof {
    /// The proof the loop declares.
    #[must_use]
    pub fn of(declaration: &LoopDeclaration) -> Self {
        Self {
            control: declaration.control.clone(),
            invariant: declaration.invariant.clone(),
            variant: declaration.variant.clone(),
            status: DischargeStatus::Undischarged,
        }
    }
}

/// The disposition of a request to discharge `declaration`'s invariant or
/// variant: `unsupported`, carrying FSL's requested-capability cause, bound to
/// the request's premises. The construct and its locus are the loop's own
/// control's, read from `package`.
#[must_use]
pub fn request_discharge<P>(
    package: &CheckedPackageV2,
    declaration: &LoopDeclaration,
    premises: P,
) -> UnsupportedDisposition<P> {
    let construct = Construct::of(package, &declaration.control);
    UnsupportedDisposition {
        cause: UnsupportedCause::requested_capability(),
        construct: Some(construct),
        premises,
        warnings: Vec::new(),
    }
}
