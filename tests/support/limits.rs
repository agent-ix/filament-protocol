// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finite value bounds and a fresh execution context for slot tests.

use std::sync::OnceLock;

use filament_eval::StorageLimits;
use filament_exact::{Bounds, Cancel, StorageBudget, StorageClass, ValueLimits};
use fsl_eval::context::{EvalContext, StorageSettings};

static BOUNDS: OnceLock<Bounds> = OnceLock::new();

/// Shared finite semantic value limits for fixture evaluations.
pub fn bounds() -> &'static Bounds {
    BOUNDS.get_or_init(|| bounds_with_cancel(Cancel::new()))
}

/// Create one evaluator context for a fixture route.
pub fn context() -> EvalContext<'static> {
    context_for(bounds())
}

/// Create finite value bounds over the supplied cancellation handle.
pub fn bounds_with_cancel(cancel: Cancel) -> Bounds {
    Bounds::new(
        ValueLimits {
            integer_bits: 1 << 20,
            decimal_digits: 1 << 20,
            scale_expansion: 1 << 20,
            text_input_bytes: 1 << 20,
            text_scalars: 1 << 20,
            normalized_scalars: 1 << 20,
            unit_edges: 1 << 20,
            value_occurrences: 1 << 20,
        },
        cancel,
    )
}

/// Create an evaluator context borrowing caller-owned bounds.
pub fn context_for(bounds: &Bounds) -> EvalContext<'_> {
    EvalContext::route_root(
        bounds,
        StorageLimits::default(),
        StorageSettings {
            builder: "storage.builder_bytes",
            pending: "storage.pending_bytes",
        },
    )
}

/// One caller-owned budget for temporary fixture construction.
pub fn storage() -> StorageBudget {
    StorageBudget::new(StorageClass::Builder, 1 << 20)
}
