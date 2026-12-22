// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-100: settlement of an inclusive deadline branch.
//!
//! A waiting instance (an `await` control of one workflow instance, with its
//! repeat ordinals) is judged against one admitted history. The response
//! branch is selected by a matching observation inside the authored window
//! `within [lower, upper]`, both bounds inside, counted from the anchor of the
//! admitted `after` observation of that wait: the window does not exist until
//! that observation is admitted. That observation is the one the record links
//! to the wait's anchor node (FSL's checked await accessor) and workflow
//! instance (FSpec FR-260-AC-5, FR-260-AC-6, FR-260-AC-9); a caller attributes nothing. The timeout branch is selected only
//! when the awaited scope's progress is `closed` through the deadline and the
//! input completeness is `complete`, two separate owner facts that never stand
//! in for each other (FR-028).
//!
//! Nothing here evaluates a constraint, a clock or an expression: the
//! constraint outcome is FSL's slot outcome, progress and completeness are the
//! FObs owner views, and the window is the one FSL publishes on the checked
//! `await` node, which the progress view's FR-289 boundary and clock must name. A
//! settlement is keyed by the waiting instance, never by the static branch.
//! Results are immutable; a settled timeout that a later observation, progress
//! or completeness fact contradicts is reported as an FR-033 supersession that
//! names the earlier result and leaves it unaltered.

use core::ops::RangeInclusive;

use filament_contract_model::CheckedNodeId;
use filament_exact::{
    Bounds, Integer, Needed, PhysicalStop, Stop, StorageBox, StorageBudget, StorageLease,
};
use filament_observation::authority::{
    completeness, observation, progress, BoundaryRef, OpenClosed,
};
use filament_observation::Anchor;
use fsl_eval::context::EvalContext;

use crate::closure::{AssessmentExecution, TruthDisposition};
use crate::compensation::purity::PureAssessment;
use crate::declarations::{AwaitDeclaration, Declarations};
use crate::dynamics::{bind_occurrence, HistoryRefusal, ObservationRef};
use crate::ids::WorkflowInstanceId;
use crate::observation_link::{Basis, Link, Unlinked};
use crate::slot::SlotOutcome;
use ix_trace_rs::implements;

/// Why a wait cannot be settled. Nothing is guessed or repaired.
#[derive(Debug, Eq, PartialEq)]
pub enum WaitRefusal {
    /// The bounded integer renderer stopped while matching an owner window.
    Stopped(Stop),
    /// FSL's occurrence schema does not key this wait: the workflow identity,
    /// the control or the repeat ordinals are refused.
    Key(HistoryRefusal),
    /// The control is not an `await` the linked protocol declares.
    UndeclaredAwait {
        /// The offered control.
        control: CheckedNodeId,
    },
    /// The progress view's boundary is not the wait's window, or it is on
    /// another clock.
    ProgressNotThroughDeadline,
    /// The `after` observation's anchor is not of the clock family the wait is
    /// judged through.
    AnchorNotOnClockFamily,
    /// The `after` observation is on another clock than the wait's.
    AnchorNotOnClock,
    /// The owner's anchor text is not an integer of its clock family. A
    /// validated owner view never reports this.
    AnchorMalformed,
    /// The observation is not linked to the checked anchor node and the
    /// workflow instance of the wait, so it is unavailable as the wait's
    /// `after` observation (FSpec FR-260-AC-5, FR-260-AC-6).
    ObservationUnlinked(Unlinked),
    /// The subject key offered for the wait does not carry the waiting
    /// workflow instance's identity.
    SubjectNotInstance,
    /// A second observation was offered as the `after` event of one waiting
    /// instance.
    AmbiguousAnchor {
        /// The `after` observation already admitted.
        first: ObservationRef,
        /// The refused observation.
        offered: ObservationRef,
    },
    /// The window counted from the anchor does not fit the integer range of
    /// the clock family.
    WindowOutOfRange,
    /// A fact is not after the last admitted one in the history's order.
    OutOfOrder {
        /// The last admitted fact.
        last: ObservationRef,
        /// The offered fact.
        offered: ObservationRef,
    },
}

/// The identity of one waiting instance: the `await` control, the workflow
/// instance and the repeat ordinals of its enclosing loops.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitKey<'a> {
    branch: CheckedNodeId,
    workflow: WorkflowInstanceId,
    repeat_ordinals: &'a [Integer],
}

impl<'a> WaitKey<'a> {
    /// The waiting instance of the `await` at `control` in `workflow`, keyed
    /// through FSL's occurrence schema (FSL FR-384): this library's identities
    /// are exact bytes, FSL's workflow identity is non-empty UTF-8 of at most
    /// 4096 bytes, and there is one repeat ordinal for each enclosing `repeat`.
    ///
    /// # Errors
    ///
    /// [`WaitRefusal::UndeclaredAwait`] for a control that is not a declared
    /// `await`; [`WaitRefusal::Key`] when FSL's schema refuses the key.
    pub fn new(
        declarations: &Declarations,
        control: &CheckedNodeId,
        workflow: WorkflowInstanceId,
        repeat_ordinals: &'a [Integer],
        context: &EvalContext<'_>,
    ) -> Result<Self, WaitRefusal> {
        let declaration =
            declarations
                .await_at(control)
                .ok_or_else(|| WaitRefusal::UndeclaredAwait {
                    control: control.clone(),
                })?;
        bind_occurrence(
            declarations,
            &declaration.key,
            &workflow,
            repeat_ordinals,
            context,
        )
        .map_err(WaitRefusal::Key)?;
        Ok(Self {
            branch: control.clone(),
            workflow,
            repeat_ordinals,
        })
    }

    /// The `await` control.
    #[must_use]
    pub fn branch(&self) -> &CheckedNodeId {
        &self.branch
    }

    /// The workflow instance.
    #[must_use]
    pub fn workflow(&self) -> &WorkflowInstanceId {
        &self.workflow
    }

    /// The repeat ordinals.
    #[must_use]
    pub fn repeat_ordinals(&self) -> &[Integer] {
        &self.repeat_ordinals
    }
}

/// The window of a wait: the authored `within [lower, upper]` counted from the
/// anchor instant, closed at both ends, on one clock. Observations and the
/// progress boundary are in the unit of that clock.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Deadline {
    lower: i128,
    upper: i128,
    authored_clock: Box<str>,
    clock_identity: Box<str>,
}

impl Deadline {
    /// The window `declaration` authors, counted from the anchor of the
    /// admitted `after` observation, on the FObs clock `clock_identity` that
    /// the caller's clock selection binds to the authored clock, in `family`.
    ///
    /// # Errors
    ///
    /// [`WaitRefusal::AnchorNotOnClockFamily`] when the anchor is of another
    /// family; [`WaitRefusal::AnchorNotOnClock`] when it is on another
    /// clock; [`WaitRefusal::WindowOutOfRange`] when a bound overflows or lies
    /// outside the integer range of the family.
    pub fn of(
        declaration: &AwaitDeclaration,
        after: &AfterAnchor,
        clock_identity: &str,
        family: ClockFamily,
    ) -> Result<Self, WaitRefusal> {
        if after.family() != family {
            return Err(WaitRefusal::AnchorNotOnClockFamily);
        }
        if &*after.clock != clock_identity {
            return Err(WaitRefusal::AnchorNotOnClock);
        }
        let admitted = family.admitted_range();
        let bound = |offset: u64| {
            after
                .instant()
                .checked_add(i128::from(offset))
                .filter(|instant| admitted.contains(instant))
                .ok_or(WaitRefusal::WindowOutOfRange)
        };
        Ok(Self {
            lower: bound(declaration.lower)?,
            upper: bound(declaration.upper)?,
            authored_clock: declaration.clock.clone(),
            clock_identity: clock_identity.into(),
        })
    }

    /// The authored clock name.
    #[must_use]
    pub fn authored_clock(&self) -> &str {
        &self.authored_clock
    }

    /// Whether an observation at `observed` is inside the wait. Both bounds
    /// are inside.
    #[must_use]
    pub const fn admits(&self, observed: i128) -> bool {
        self.lower <= observed && observed <= self.upper
    }

    fn names(&self, window: &ProgressWindow, bounds: &Bounds) -> Result<bool, Stop> {
        bounds.poll()?;
        Ok(window.clock == self.clock_identity
            && self.lower.to_string() == *window.lower
            && self.upper.to_string() == *window.upper)
    }
}

/// The clock family a wait is judged through, which fixes the integer range of
/// its instants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockFamily {
    /// Event positions: unsigned 64-bit.
    EventPosition,
    /// Fixed samples, counted by sample index: unsigned 64-bit.
    FixedSample,
    /// Timestamped events: signed 128-bit nanoseconds.
    Timestamped,
}

impl ClockFamily {
    const fn admitted_range(self) -> RangeInclusive<i128> {
        match self {
            Self::EventPosition | Self::FixedSample => 0..=u64::MAX as i128,
            Self::Timestamped => i128::MIN..=i128::MAX,
        }
    }
}

/// The instant of an admitted `after` observation, read from the owner's
/// observation view: the position of an event position, the sample index of a
/// fixed sample, the signed nanosecond instant of a timestamped event, on the
/// clock the view names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AfterAnchor {
    anchor: Anchor,
    clock: Box<str>,
}

impl AfterAnchor {
    /// The anchor of `view`.
    ///
    /// # Errors
    ///
    /// [`WaitRefusal::AnchorMalformed`] when the owner's anchor text is not
    /// an integer of its clock family.
    pub fn of(view: &observation::View) -> Result<Self, WaitRefusal> {
        let malformed = |_| WaitRefusal::AnchorMalformed;
        let anchor = match view.payload().anchor() {
            observation::AnchorRef::EventPosition { position } => {
                Anchor::EventPosition(position.parse().map_err(malformed)?)
            }
            observation::AnchorRef::FixedSample {
                index,
                epoch_nanos,
                period_nanos,
            } => Anchor::FixedSample {
                index: index.parse().map_err(malformed)?,
                epoch_nanos: epoch_nanos.parse().map_err(malformed)?,
                period_nanos: period_nanos.parse().map_err(malformed)?,
            },
            observation::AnchorRef::Timestamp { instant_nanos } => {
                Anchor::TimestampNanos(instant_nanos.parse().map_err(malformed)?)
            }
        };
        Ok(Self {
            anchor,
            clock: view.payload().clock().identity.into(),
        })
    }

    /// The anchor instant in the unit of its clock: a position, a sample
    /// index or nanoseconds.
    #[must_use]
    pub const fn instant(&self) -> i128 {
        match self.anchor {
            Anchor::EventPosition(position) => position as i128,
            Anchor::FixedSample { index, .. } => index as i128,
            Anchor::TimestampNanos(instant) => instant,
        }
    }

    /// The clock family of the anchor.
    #[must_use]
    pub const fn family(&self) -> ClockFamily {
        match self.anchor {
            Anchor::EventPosition(_) => ClockFamily::EventPosition,
            Anchor::FixedSample { .. } => ClockFamily::FixedSample,
            Anchor::TimestampNanos(_) => ClockFamily::Timestamped,
        }
    }
}

/// The boundary and clock a progress view is read through, as text.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ProgressWindow {
    lower: Box<str>,
    upper: Box<str>,
    clock: Box<str>,
}

impl ProgressWindow {
    fn of(view: &progress::View) -> Self {
        let (lower, upper) = match view.payload().boundary() {
            BoundaryRef::EventPosition {
                lower,
                upper_inclusive,
                ..
            }
            | BoundaryRef::FixedSample {
                lower,
                upper_inclusive,
                ..
            } => (lower, upper_inclusive),
            BoundaryRef::TimestampedEvent {
                lower_nanos,
                upper_inclusive_nanos,
                ..
            } => (lower_nanos, upper_inclusive_nanos),
        };
        Self {
            lower: lower.into(),
            upper: upper.into(),
            clock: view.payload().clock_identity().into(),
        }
    }
}

/// How a response's bound constraint stands, read from FSL's slot outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Constraint {
    /// The awaited message binds no constraint.
    Unconstrained,
    /// The constraint evaluated to true.
    Holds,
    /// The constraint evaluated to false.
    DoesNotHold,
    /// The constraint has no value (unavailable, undefined, refused, stopped,
    /// unsupported or not Boolean); it is never read as a Boolean.
    Unestablished,
}

impl Constraint {
    /// The constraint outcome `outcome` reports.
    #[must_use]
    pub fn of(outcome: &SlotOutcome) -> Self {
        match outcome {
            SlotOutcome::Holds => Self::Holds,
            SlotOutcome::DoesNotHold => Self::DoesNotHold,
            SlotOutcome::NotBoolean(_)
            | SlotOutcome::Unavailable { .. }
            | SlotOutcome::Stopped(_)
            | SlotOutcome::Family(_) => Self::Unestablished,
        }
    }

    const fn matches(self) -> bool {
        matches!(self, Self::Unconstrained | Self::Holds)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum WaitEvent {
    Observation {
        observed: i128,
        constraint: Constraint,
    },
    Authority {
        window: ProgressWindow,
        progress: OpenClosed,
        completeness: completeness::State,
    },
    After {
        anchor: AfterAnchor,
        basis: Basis,
    },
}

/// One fact of the wait's admitted history, at its position.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitFact {
    at: ObservationRef,
    event: WaitEvent,
}

impl WaitFact {
    /// A response observation at `observed` (in the deadline's unit).
    #[must_use]
    pub const fn observation(at: ObservationRef, observed: i128, constraint: Constraint) -> Self {
        Self {
            at,
            event: WaitEvent::Observation {
                observed,
                constraint,
            },
        }
    }

    /// An admitted observation offered as the awaited `after` event of this
    /// wait, whose anchor opens the window. The caller attributes nothing:
    /// the wait derives the observation's checked node and workflow instance
    /// from the record and admits it only when they are the wait's anchor
    /// node and instance (see [`Basis::verify`]).
    ///
    /// # Errors
    ///
    /// As [`AfterAnchor::of`].
    pub fn after(at: ObservationRef, view: &observation::View) -> Result<Self, WaitRefusal> {
        Ok(Self {
            at,
            event: WaitEvent::After {
                anchor: AfterAnchor::of(view)?,
                basis: Basis::of(view),
            },
        })
    }

    /// The awaited scope's progress and the input completeness, read from the
    /// owner's views. Whether the progress view is the wait's window is
    /// checked when the fact is admitted to the wait.
    #[must_use]
    pub fn authority(
        at: ObservationRef,
        progress: &progress::View,
        completeness: &completeness::View,
    ) -> Self {
        Self {
            at,
            event: WaitEvent::Authority {
                window: ProgressWindow::of(progress),
                progress: progress.payload().state(),
                completeness: completeness.payload().state(),
            },
        }
    }

    /// The fact's place in the admitted history.
    #[must_use]
    pub const fn at(&self) -> &ObservationRef {
        &self.at
    }
}

/// A selected branch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Branch {
    /// The response branch, by the matching observation.
    Response {
        /// The first matching observation in the admitted history.
        observation: ObservationRef,
    },
    /// The timeout branch.
    Timeout,
}

/// What a settlement decides. A branch and a truth disposition cannot both be
/// present: a selected branch carries its execution disposition only, and
/// which truth, if any, a selection carries is an open question for the
/// owner of FR-242 (see FR-100).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// A branch is selected.
    Selected(Branch),
    /// No branch is selected, with the truth FR-100 assigns, if any.
    NotSelected(Option<TruthDisposition>),
}

/// One settlement. The progress and completeness axes are carried unchanged
/// and are absent until observed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settlement {
    verdict: Verdict,
    progress: Option<OpenClosed>,
    completeness: Option<completeness::State>,
}

impl Settlement {
    /// What the settlement decides.
    #[must_use]
    pub const fn verdict(&self) -> &Verdict {
        &self.verdict
    }

    /// The selected branch, if any.
    #[must_use]
    pub const fn branch(&self) -> Option<&Branch> {
        match &self.verdict {
            Verdict::Selected(branch) => Some(branch),
            Verdict::NotSelected(_) => None,
        }
    }

    /// The truth disposition, when one is assigned.
    #[must_use]
    pub const fn truth(&self) -> Option<TruthDisposition> {
        match &self.verdict {
            Verdict::Selected(_) => None,
            Verdict::NotSelected(truth) => *truth,
        }
    }

    /// The assessment execution disposition: every settlement here completed.
    #[must_use]
    pub const fn execution(&self) -> AssessmentExecution {
        AssessmentExecution::Completed
    }

    /// Progress through the deadline, as the owner reported it.
    #[must_use]
    pub const fn progress(&self) -> Option<OpenClosed> {
        self.progress
    }

    /// Input completeness, as the owner reported it.
    #[must_use]
    pub const fn completeness(&self) -> Option<completeness::State> {
        self.completeness
    }
}

/// The identity of one result: the waiting instance and the fact that
/// produced it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResultId<'a> {
    wait: WaitKey<'a>,
    produced_at: ObservationRef,
}

impl ResultId<'_> {
    /// The waiting instance.
    #[must_use]
    pub const fn wait(&self) -> &WaitKey<'_> {
        &self.wait
    }

    /// The fact that produced the result.
    #[must_use]
    pub const fn produced_at(&self) -> &ObservationRef {
        &self.produced_at
    }
}

/// One immutable result of a wait.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettledResult<'a> {
    id: ResultId<'a>,
    settlement: Settlement,
}

impl SettledResult<'_> {
    /// The result's identity.
    #[must_use]
    pub const fn id(&self) -> &ResultId<'_> {
        &self.id
    }

    /// The settlement.
    #[must_use]
    pub const fn settlement(&self) -> &Settlement {
        &self.settlement
    }
}

/// What contradicted an earlier result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Contradiction {
    /// An observation inside the window, admitted late.
    Observation,
    /// The `after` observation, admitted after a result that rested on its
    /// absence.
    AfterObservation,
    /// A progress and completeness fact that no longer supports timeout.
    Authority,
}

/// The FR-033 result for an earlier result that a later fact contradicts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Supersession<'a> {
    earlier: ResultId<'a>,
    contradicted_premise: ObservationRef,
    corrected_input: ObservationRef,
    contradiction: Contradiction,
    superseding: SettledResult<'a>,
}

impl Supersession<'_> {
    /// The earlier result, unaltered.
    #[must_use]
    pub const fn earlier(&self) -> &ResultId<'_> {
        &self.earlier
    }

    /// The contradicted premise: the fact that produced the earlier result,
    /// the authority fact that closed the wait for a timeout or the first
    /// fact of a result that lacked the `after` observation.
    #[must_use]
    pub const fn contradicted_premise(&self) -> &ObservationRef {
        &self.contradicted_premise
    }

    /// The corrected input: the fact that contradicted it.
    #[must_use]
    pub const fn corrected_input(&self) -> &ObservationRef {
        &self.corrected_input
    }

    /// What kind of fact contradicted it.
    #[must_use]
    pub const fn contradiction(&self) -> Contradiction {
        self.contradiction
    }

    /// The new result.
    #[must_use]
    pub const fn superseding(&self) -> &SettledResult<'_> {
        &self.superseding
    }
}

/// Every result and supersession of one wait, in history order.
#[derive(Clone, Debug)]
pub struct WaitAssessment<'a> {
    key: WaitKey<'a>,
    results: Vec<SettledResult<'a>>,
    supersessions: Vec<Supersession<'a>>,
    _storage: Vec<StorageBox<StorageLease>>,
}

impl PartialEq for WaitAssessment<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
            && self.results == other.results
            && self.supersessions == other.supersessions
    }
}

impl Eq for WaitAssessment<'_> {}

impl WaitAssessment<'_> {
    /// The waiting instance.
    #[must_use]
    pub const fn key(&self) -> &WaitKey<'_> {
        &self.key
    }

    /// Each result, earliest first; the last is current.
    #[must_use]
    pub fn results(&self) -> &[SettledResult<'_>] {
        &self.results
    }

    /// Each supersession, earliest first.
    #[must_use]
    pub fn supersessions(&self) -> &[Supersession<'_>] {
        &self.supersessions
    }
}

#[derive(Clone, Debug)]
struct Anchoring {
    declaration: AwaitDeclaration,
    link: Link,
    clock_identity: Box<str>,
    family: ClockFamily,
}

#[derive(Clone, Debug)]
struct Seen {
    observed: i128,
    constraint: Constraint,
    at: ObservationRef,
}

/// One waiting instance, settled fact by fact.
#[derive(Clone, Debug)]
pub struct Wait<'a> {
    key: WaitKey<'a>,
    anchoring: Anchoring,
    deadline: Option<Deadline>,
    anchored_by: Option<ObservationRef>,
    unanchored: Vec<ProgressWindow>,
    last: Option<ObservationRef>,
    seen: Vec<Seen>,
    progress: Option<OpenClosed>,
    completeness: Option<completeness::State>,
    results: Vec<SettledResult<'a>>,
    supersessions: Vec<Supersession<'a>>,
    storage: Vec<StorageBox<StorageLease>>,
}

impl<'a> Wait<'a> {
    /// A wait on the `await` that `declaration` authors, keyed by `key`, assessed under the
    /// pure-assessment witness: no business operation is reachable from any
    /// settlement path. The window opens when the `after` observation is
    /// admitted, on the FObs clock `clock_identity` in `family`; an
    /// observation is that of `declaration`'s anchor when the link's role mapping resolves
    /// its binding to the anchor node FSL publishes on the checked `await`.
    ///
    /// # Errors
    ///
    /// [`WaitRefusal::UndeclaredAwait`] when `key` is not the wait of
    /// `declaration`; [`WaitRefusal::SubjectNotInstance`] when the link's
    /// subject does not carry the workflow instance's identity.
    #[implements("FR-100-AC-12", "FR-100-AC-24", "NFR-002-AC-1", "NFR-002-AC-2")]
    pub fn new(
        _pure: PureAssessment,
        key: WaitKey<'a>,
        declaration: &AwaitDeclaration,
        link: &Link,
        clock_identity: &str,
        family: ClockFamily,
        bounds: &Bounds,
        storage: &StorageBudget,
    ) -> Result<Self, WaitRefusal> {
        if link.subject().identity().as_bytes() != key.workflow.identity_bytes() {
            return Err(WaitRefusal::SubjectNotInstance);
        }
        if declaration.control != key.branch {
            return Err(WaitRefusal::UndeclaredAwait {
                control: key.branch,
            });
        }
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        let retained = std::mem::size_of::<Anchoring>()
            .checked_add(std::mem::size_of::<AwaitDeclaration>())
            .and_then(|bytes| bytes.checked_add(std::mem::size_of::<Link>()))
            .and_then(|bytes| bytes.checked_add(declaration.clock.len()))
            .and_then(|bytes| bytes.checked_add(clock_identity.len()))
            .and_then(|bytes| bytes.checked_add(key.workflow.identity_bytes().len()))
            .and_then(|bytes| bytes.checked_add(link.retained_bytes()?))
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or_else(capacity_stop)
            .map_err(WaitRefusal::Stopped)?;
        let lease = storage.reserve(retained).map_err(WaitRefusal::Stopped)?;
        let lease = StorageBox::admitted(lease, bounds, storage).map_err(WaitRefusal::Stopped)?;
        let mut leases = Vec::new();
        leases
            .try_reserve(1)
            .map_err(|_| WaitRefusal::Stopped(capacity_stop()))?;
        leases.push(lease);
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        let anchoring = Anchoring {
            declaration: declaration.clone(),
            link: link.clone(),
            clock_identity: clock_identity.into(),
            family,
        };
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        Ok(Self {
            key,
            anchoring,
            deadline: None,
            anchored_by: None,
            unanchored: Vec::new(),
            last: None,
            seen: Vec::new(),
            progress: None,
            completeness: None,
            results: Vec::new(),
            supersessions: Vec::new(),
            storage: leases,
        })
    }

    /// The current result, absent until a fact decides one.
    #[must_use]
    pub fn current(&self) -> Option<&SettledResult<'_>> {
        self.results.last()
    }

    /// Admit the next fact of the history. A fact that changes a settled
    /// timeout returns the FR-033 supersession it produced. A refused fact
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// [`WaitRefusal::OutOfOrder`] when the fact is not after the last one;
    /// [`WaitRefusal::ObservationUnlinked`] for an `after` observation that is
    /// not linked to the wait's anchor node and workflow instance;
    /// [`WaitRefusal::AmbiguousAnchor`] for a second `after` observation;
    /// [`WaitRefusal::AnchorNotOnClockFamily`] and
    /// [`WaitRefusal::WindowOutOfRange`] for an `after` observation the clock
    /// family cannot window; [`WaitRefusal::ProgressNotThroughDeadline`] for a
    /// progress view that is not the window.
    #[implements(
        "FR-100-AC-1",
        "FR-100-AC-4",
        "FR-100-AC-24",
        "NFR-002-AC-1",
        "NFR-002-AC-2"
    )]
    pub fn admit(
        &mut self,
        fact: WaitFact,
        bounds: &Bounds,
        storage: &StorageBudget,
    ) -> Result<Option<&Supersession<'_>>, WaitRefusal> {
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        if let Some(last) = &self.last {
            if fact.at <= *last {
                return Err(WaitRefusal::OutOfOrder {
                    last: last.clone(),
                    offered: fact.at,
                });
            }
        }
        let previous_result_identity = self
            .results
            .last()
            .map_or(0, |result| result.id.produced_at.identity.len());
        let mut previous_seen_identity = 0;
        for seen in &self.seen {
            bounds.poll().map_err(WaitRefusal::Stopped)?;
            previous_seen_identity = previous_seen_identity.max(seen.at.identity.len());
        }
        let retained = retained_fact_bytes(&fact, previous_result_identity, previous_seen_identity)
            .ok_or_else(capacity_stop)
            .map_err(WaitRefusal::Stopped)?;
        let lease = storage.reserve(retained).map_err(WaitRefusal::Stopped)?;
        self.storage
            .try_reserve(1)
            .map_err(|_| WaitRefusal::Stopped(capacity_stop()))?;
        let lease = StorageBox::admitted(lease, bounds, storage).map_err(WaitRefusal::Stopped)?;
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        let (contradiction, candidate_deadline, candidate_progress, candidate_completeness) =
            match &fact.event {
                WaitEvent::After { anchor, basis } => {
                    basis
                        .verify(&self.anchoring.link, &self.anchoring.declaration.anchor)
                        .map_err(WaitRefusal::ObservationUnlinked)?;
                    if let Some(first) = &self.anchored_by {
                        return Err(WaitRefusal::AmbiguousAnchor {
                            first: first.clone(),
                            offered: fact.at,
                        });
                    }
                    let deadline = Deadline::of(
                        &self.anchoring.declaration,
                        anchor,
                        &self.anchoring.clock_identity,
                        self.anchoring.family,
                    )?;
                    let names_all = self
                        .unanchored
                        .iter()
                        .try_fold(true, |all, window| {
                            deadline.names(window, bounds).map(|names| all && names)
                        })
                        .map_err(WaitRefusal::Stopped)?;
                    if !names_all {
                        return Err(WaitRefusal::ProgressNotThroughDeadline);
                    }
                    (
                        Contradiction::AfterObservation,
                        Some(deadline),
                        self.progress,
                        self.completeness,
                    )
                }
                WaitEvent::Observation { .. } => (
                    Contradiction::Observation,
                    self.deadline.clone(),
                    self.progress,
                    self.completeness,
                ),
                WaitEvent::Authority {
                    window,
                    progress,
                    completeness,
                } => {
                    match &self.deadline {
                        Some(deadline) => {
                            if !deadline
                                .names(window, bounds)
                                .map_err(WaitRefusal::Stopped)?
                            {
                                return Err(WaitRefusal::ProgressNotThroughDeadline);
                            }
                        }
                        None => {}
                    }
                    (
                        Contradiction::Authority,
                        self.deadline.clone(),
                        Some(*progress),
                        Some(*completeness),
                    )
                }
            };
        let additional_observation = match &fact.event {
            WaitEvent::Observation {
                observed,
                constraint,
            } => Some((*observed, *constraint, &fact.at)),
            _ => None,
        };
        let settlement = self
            .judge_candidate(
                candidate_deadline.as_ref(),
                candidate_progress,
                candidate_completeness,
                additional_observation,
                bounds,
            )
            .map_err(WaitRefusal::Stopped)?;
        let before = self.results.last().cloned();
        let publish = settlement.as_ref().is_some_and(|settlement| {
            contradiction == Contradiction::AfterObservation
                || before.as_ref().map(|result| &result.settlement) != Some(settlement)
        });
        if publish {
            self.results
                .try_reserve(1)
                .map_err(|_| WaitRefusal::Stopped(capacity_stop()))?;
            if before.as_ref().is_some_and(|earlier| {
                contradiction == Contradiction::AfterObservation
                    || earlier.settlement.branch() == Some(&Branch::Timeout)
            }) {
                self.supersessions
                    .try_reserve(1)
                    .map_err(|_| WaitRefusal::Stopped(capacity_stop()))?;
            }
        }
        match &fact.event {
            WaitEvent::Observation { .. } => self
                .seen
                .try_reserve(1)
                .map_err(|_| WaitRefusal::Stopped(capacity_stop()))?,
            WaitEvent::Authority { .. } if self.deadline.is_none() => self
                .unanchored
                .try_reserve(1)
                .map_err(|_| WaitRefusal::Stopped(capacity_stop()))?,
            _ => {}
        }
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        match fact.event {
            WaitEvent::After { .. } => {
                self.deadline = candidate_deadline;
                self.anchored_by = Some(fact.at.clone());
                self.unanchored.clear();
            }
            WaitEvent::Observation {
                observed,
                constraint,
            } => self.seen.push(Seen {
                observed,
                constraint,
                at: fact.at.clone(),
            }),
            WaitEvent::Authority {
                window,
                progress,
                completeness,
            } => {
                if self.deadline.is_none() {
                    self.unanchored.push(window);
                }
                self.progress = Some(progress);
                self.completeness = Some(completeness);
            }
        }
        self.storage.push(lease);
        self.last = Some(fact.at.clone());
        let Some(settlement) = settlement else {
            return Ok(None);
        };
        // The `after` observation contradicts the premise of every earlier
        // result, so a new result follows it even when the settlement is equal.
        if contradiction != Contradiction::AfterObservation
            && before.as_ref().map(|result| &result.settlement) == Some(&settlement)
        {
            return Ok(None);
        }
        let result = SettledResult {
            id: ResultId {
                wait: self.key.clone(),
                produced_at: fact.at.clone(),
            },
            settlement,
        };
        self.results.push(result.clone());
        let Some(earlier) = before.filter(|earlier| {
            contradiction == Contradiction::AfterObservation
                || earlier.settlement.branch() == Some(&Branch::Timeout)
        }) else {
            return Ok(None);
        };
        self.supersessions.push(Supersession {
            contradicted_premise: earlier.id.produced_at.clone(),
            earlier: earlier.id,
            corrected_input: fact.at,
            contradiction,
            superseding: result,
        });
        Ok(self.supersessions.last())
    }

    fn judge_candidate(
        &self,
        deadline: Option<&Deadline>,
        progress: Option<OpenClosed>,
        completeness: Option<completeness::State>,
        additional: Option<(i128, Constraint, &ObservationRef)>,
        bounds: &Bounds,
    ) -> Result<Option<Settlement>, Stop> {
        let settlement = |verdict| Settlement {
            verdict,
            progress,
            completeness,
        };
        let unselected = |truth| settlement(Verdict::NotSelected(truth));
        // Without the `after` observation the wait is not triggered, and
        // `pending` requires activation `triggered` (FSpec FR-242, FR-061).
        let Some(deadline) = deadline else {
            return Ok(Some(unselected(Some(TruthDisposition::Unavailable))));
        };
        for seen in &self.seen {
            bounds.poll()?;
            if deadline.admits(seen.observed) && seen.constraint.matches() {
                return Ok(Some(settlement(Verdict::Selected(Branch::Response {
                    observation: seen.at.clone(),
                }))));
            }
        }
        if let Some((observed, constraint, at)) = additional {
            bounds.poll()?;
            if deadline.admits(observed) && constraint.matches() {
                return Ok(Some(settlement(Verdict::Selected(Branch::Response {
                    observation: at.clone(),
                }))));
            }
        }
        let (Some(progress), Some(completeness)) = (progress, completeness) else {
            return Ok(None);
        };
        let verdict = match (completeness, progress) {
            (completeness::State::Incomplete | completeness::State::Contradicted, _) => {
                unselected(Some(TruthDisposition::Unavailable))
            }
            (completeness::State::Complete, OpenClosed::Open) => {
                unselected(Some(TruthDisposition::Pending))
            }
            (completeness::State::Complete, OpenClosed::Closed) => {
                let mut has_unestablished = false;
                let mut has_not_holding = false;
                for seen in &self.seen {
                    bounds.poll()?;
                    if deadline.admits(seen.observed) {
                        has_unestablished |= seen.constraint == Constraint::Unestablished;
                        has_not_holding |= seen.constraint == Constraint::DoesNotHold;
                    }
                }
                if let Some((observed, constraint, _)) = additional {
                    bounds.poll()?;
                    if deadline.admits(observed) {
                        has_unestablished |= constraint == Constraint::Unestablished;
                        has_not_holding |= constraint == Constraint::DoesNotHold;
                    }
                }
                if has_unestablished {
                    unselected(Some(TruthDisposition::Unavailable))
                } else if has_not_holding {
                    unselected(None)
                } else {
                    settlement(Verdict::Selected(Branch::Timeout))
                }
            }
        };
        Ok(Some(verdict))
    }

    /// The wait's results and supersessions so far.
    #[must_use]
    pub fn finish(self) -> WaitAssessment<'a> {
        WaitAssessment {
            key: self.key,
            results: self.results,
            supersessions: self.supersessions,
            _storage: self.storage,
        }
    }
}

/// Settle a whole admitted history at once. The facts are ordered by their
/// place in the history before they are read, so the order they are presented
/// in changes no value (FR-026), and the outcome equals admitting them one by
/// one in that order (FR-041).
///
/// # Errors
///
/// As [`Wait::new`] and [`Wait::admit`]; a repeated position is [`WaitRefusal::OutOfOrder`].
pub fn assess<'a>(
    pure: PureAssessment,
    key: WaitKey<'a>,
    declaration: &AwaitDeclaration,
    link: &Link,
    clock_identity: &str,
    family: ClockFamily,
    facts: &[WaitFact],
    bounds: &Bounds,
    storage: &StorageBudget,
) -> Result<WaitAssessment<'a>, WaitRefusal> {
    bounds.poll().map_err(WaitRefusal::Stopped)?;
    let bytes = facts
        .len()
        .checked_mul(std::mem::size_of::<&WaitFact>())
        .and_then(|bytes| u64::try_from(bytes).ok())
        .ok_or_else(|| WaitRefusal::Stopped(capacity_stop()))?;
    let _scratch = storage.reserve(bytes).map_err(WaitRefusal::Stopped)?;
    let mut ordered = Vec::new();
    ordered
        .try_reserve_exact(facts.len())
        .map_err(|_| WaitRefusal::Stopped(capacity_stop()))?;
    ordered.extend(facts.iter());
    ordered.sort_unstable_by(|left, right| left.at.cmp(&right.at));
    bounds.poll().map_err(WaitRefusal::Stopped)?;
    let mut wait = Wait::new(
        pure,
        key,
        declaration,
        link,
        clock_identity,
        family,
        bounds,
        storage,
    )?;
    for fact in ordered {
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        let _clone_storage = storage
            .reserve(
                retained_fact_bytes(fact, 0, 0)
                    .ok_or_else(capacity_stop)
                    .map_err(WaitRefusal::Stopped)?,
            )
            .map_err(WaitRefusal::Stopped)?;
        bounds.poll().map_err(WaitRefusal::Stopped)?;
        wait.admit(fact.clone(), bounds, storage)?;
    }
    Ok(wait.finish())
}

fn retained_fact_bytes(
    fact: &WaitFact,
    previous_result_identity: usize,
    previous_seen_identity: usize,
) -> Option<u64> {
    // One admitted observation identity may be retained by `seen` or
    // `anchored_by`, `last`, a result id and a supersession's corrected input
    // and result. Reserve for all of those copies before `admit` clones it.
    let identity_copies = fact.at.identity.len().checked_mul(6)?;
    let mut bytes = std::mem::size_of::<WaitFact>()
        .checked_add(std::mem::size_of::<Seen>())?
        .checked_add(std::mem::size_of::<SettledResult<'static>>())?
        .checked_add(std::mem::size_of::<Supersession<'static>>())?
        .checked_add(identity_copies)?
        // `admit` compares the candidate settlement with a cloned earlier
        // result before it commits the candidate.
        // `admit` clones the previous result for comparison, retains its
        // produced-at identity as the contradicted premise when superseding,
        // and can clone the largest prior response identity into a new result.
        .checked_add(previous_result_identity.checked_mul(2)?)?
        .checked_add(previous_seen_identity.checked_mul(3)?)?;
    match &fact.event {
        WaitEvent::Observation { .. } => {}
        WaitEvent::After { anchor, .. } => {
            bytes = bytes.checked_add(anchor.clock.len())?;
        }
        WaitEvent::Authority { window, .. } => {
            bytes = bytes
                .checked_add(window.lower.len())?
                .checked_add(window.upper.len())?
                .checked_add(window.clock.len())?;
        }
    }
    u64::try_from(bytes).ok()
}

fn capacity_stop() -> Stop {
    Stop::Physical(PhysicalStop::Capacity {
        requested: Needed::Unrepresentable,
    })
}
