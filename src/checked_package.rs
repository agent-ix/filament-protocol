// SPDX-License-Identifier: AGPL-3.0-or-later
//! FR-043: admission of the checked-package handoff.
//!
//! The handoff directory that `fsl_command::checked_handoff` writes
//! (FSL FR-517) holds `checked-package.json`, `selection.json`, `identities.json`
//! and `equality.json`. [`admit`] reads the package with Contract IR's
//! [`read_checked_package`], compares the admitted package with the selection
//! sidecar, and reads the two bytes-only files against it. It returns an
//! [`AdmittedHandoff`] only when every step succeeded.
//!
//! This module reads no checked-package bytes of its own and declares no
//! refusal code, format string or axis: every refusal is the owner's value,
//! carried unchanged in [`Refusal`].

use std::fmt;

use filament_contract_model::{
    CatalogReadError, CheckedPackageDispatchResult, CheckedPackageEvidence,
    CheckedPackageIncomplete, CheckedPackageReadLimits, CheckedPackageRefusal, CheckedPackageV2,
};
use filament_exact::Stop;
use fsl_command::checked_handoff::{CheckedHandoffSelection, SelectionReadError, SelectionRefusal};
use fsl_eval::context::EvalContext;
use fsl_foundation::stop_record::StopRecord;
use fsl_package::{EqualityFileRefusal, IdentityFileRefusal, ReadEqualityRows, ReadIdentityRows};
use ix_trace_rs::implements;

/// The bytes of the four handoff files [`admit`] reads.
#[derive(Clone, Copy, Debug)]
pub struct HandoffFiles<'a> {
    /// `checked-package.json`.
    pub checked_package: &'a [u8],
    /// `selection.json`, the sidecar derived from the source before any bytes
    /// were emitted.
    pub selection: &'a [u8],
    /// `identities.json`.
    pub identities: &'a [u8],
    /// `equality.json`.
    pub equality: &'a [u8],
}

/// A checked package that Contract IR's reader admitted and the handoff's
/// selection accepted, with the two files that join it.
#[derive(Debug)]
pub struct AdmittedHandoff {
    package: Box<CheckedPackageV2>,
    canonical_bytes: Box<[u8]>,
    identities: ReadIdentityRows,
    equality: ReadEqualityRows,
}

impl AdmittedHandoff {
    /// The package, the value `read_checked_package` returned.
    #[must_use]
    pub fn package(&self) -> &CheckedPackageV2 {
        &self.package
    }

    /// The exact checked-package bytes admitted by the reader.
    #[must_use]
    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical_bytes
    }

    /// The selected model identity rows of `identities.json`.
    #[must_use]
    pub const fn identities(&self) -> &ReadIdentityRows {
        &self.identities
    }

    /// The equality rows of `equality.json`.
    #[must_use]
    pub const fn equality(&self) -> &ReadEqualityRows {
        &self.equality
    }
}

/// Why no [`AdmittedHandoff`] exists. Every variant carries its owner's value
/// as that owner returned it.
#[derive(Debug)]
pub enum Refusal {
    /// The reader could not read its operation catalog. This is not a judgment
    /// about the offered package; the owner's path and message are unchanged.
    CatalogUnavailable(CatalogReadError),
    /// Bounded execution stopped before the reader reached a conclusion.
    Stopped {
        /// The exact stop returned by the reader.
        stop: Stop,
        /// The portable record produced from the same request context.
        record: Box<StopRecord>,
    },
    /// The kernel returned a semantic or physical outcome that is not a
    /// portable bounded stop.
    NotAStop(Stop),
    /// `read_checked_package` refused the package.
    Reader(Box<CheckedPackageRefusal>),
    /// `read_checked_package` reached a read limit before a conclusion. This
    /// is neither an admitted package nor a refusal.
    Incomplete(CheckedPackageIncomplete),
    /// `selection.json` is not a selection sidecar.
    SelectionFile(SelectionReadError),
    /// The admitted package departs from the selection along one axis.
    Selection(SelectionRefusal),
    /// `identities.json` was refused.
    Identities(IdentityFileRefusal),
    /// `equality.json` was refused.
    Equality(EqualityFileRefusal),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CatalogUnavailable(error) => write!(f, "{error}"),
            Self::Stopped { stop, .. } => {
                write!(f, "the package reader stopped: {stop:?}")
            }
            Self::NotAStop(stop) => write!(f, "the package reader returned a non-stop: {stop:?}"),
            Self::Reader(refusal) => write!(f, "the reader refused the package: {refusal:?}"),
            Self::Incomplete(incomplete) => {
                write!(f, "the reader reached a limit: {incomplete:?}")
            }
            Self::SelectionFile(error) => write!(f, "{error}"),
            Self::Selection(refusal) => write!(f, "{refusal}"),
            Self::Identities(refusal) => write!(f, "{refusal}"),
            Self::Equality(refusal) => write!(f, "{refusal}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// Admit one handoff.
///
/// The package is read first and only then compared with the selection, so a
/// defect the reader refuses is a [`Refusal::Reader`] and a defect only the
/// selection can see is a [`Refusal::Selection`]. `evidence` is the evidence
/// assembled from the handoff's own files (FSL FR-517) and `limits` the read
/// limits of the caller. `context` is the caller's one execution owner for
/// this pass; this function creates no owner.
///
/// # Errors
///
/// The first [`Refusal`] in the order package, selection, identities, equality.
/// If the package reader cannot read its operation catalog,
/// [`Refusal::CatalogUnavailable`] carries that owner's error unchanged before
/// any selection, identity-row or equality-row check.
#[implements("FR-043-AC-1")]
pub fn admit(
    files: &HandoffFiles<'_>,
    evidence: &CheckedPackageEvidence,
    limits: CheckedPackageReadLimits,
    context: &EvalContext<'_>,
) -> Result<AdmittedHandoff, Refusal> {
    let package = match filament_contract_model::read_checked_package_bounded(
        files.checked_package,
        limits,
        evidence,
        context.bounds(),
        context.builder(),
    ) {
        CheckedPackageDispatchResult::AdmittedV2(package) => package,
        CheckedPackageDispatchResult::Refused(refusal) => {
            return Err(Refusal::Reader(Box::new(refusal)));
        }
        CheckedPackageDispatchResult::Incomplete(incomplete) => {
            return Err(Refusal::Incomplete(incomplete));
        }
        CheckedPackageDispatchResult::CatalogUnavailable(error) => {
            return Err(Refusal::CatalogUnavailable(error));
        }
        CheckedPackageDispatchResult::Stopped(stop) => {
            return Err(match context.portable_stop(stop.clone(), None) {
                Ok(record) => Refusal::Stopped { stop, record },
                Err(not_stop) => Refusal::NotAStop(not_stop.0),
            });
        }
    };
    CheckedHandoffSelection::read(files.selection)
        .map_err(Refusal::SelectionFile)?
        .check(&package)
        .map_err(Refusal::Selection)?;
    let identities = ReadIdentityRows::read(
        files.identities,
        &package,
        context.bounds(),
        context.builder(),
    )
    .map_err(Refusal::Identities)?;
    let equality = ReadEqualityRows::read(
        files.equality,
        &package,
        context.bounds(),
        context.builder(),
    )
    .map_err(Refusal::Equality)?;
    Ok(AdmittedHandoff {
        package,
        canonical_bytes: files.checked_package.into(),
        identities,
        equality,
    })
}
