// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finite value bounds and a fresh execution context for slot tests.

use std::sync::OnceLock;

use filament_eval::StorageLimits;
use filament_exact::{Bounds, Cancel, ValueLimits};
use fsl_eval::context::{EvalContext, StorageSettings};

static BOUNDS: OnceLock<Bounds> = OnceLock::new();

/// Shared finite semantic value limits for fixture evaluations.
pub fn bounds() -> &'static Bounds {
    BOUNDS.get_or_init(|| {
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
            Cancel::new(),
        )
    })
}

/// Create one evaluator context for a fixture route.
pub fn context() -> EvalContext<'static> {
    EvalContext::route_root(
        bounds(),
        StorageLimits::default(),
        StorageSettings {
            builder: "storage.builder_bytes",
            pending: "storage.pending_bytes",
        },
    )
}
