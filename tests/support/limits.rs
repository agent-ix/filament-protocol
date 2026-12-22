// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finite value bounds and a fresh execution context for slot tests.

use filament_eval::StorageLimits;
use filament_exact::{Bounds, Cancel, StorageBudget, StorageClass, ValueLimits};
use fsl_eval::context::{EvalContext, StorageSettings};

/// The finite owner for one fixture request. It keeps the cancellation-bearing
/// bounds and retained storage budget together so all subcalls can share them.
pub struct Owner {
    bounds: Bounds,
    storage: StorageBudget,
}

impl Owner {
    /// Create one finite request owner with the supplied cancellation handle.
    pub fn new(cancel: Cancel) -> Self {
        Self {
            bounds: bounds_with_cancel(cancel),
            storage: storage(),
        }
    }

    /// Borrow this request's value and cancellation limits.
    pub fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    /// Borrow this request's retained storage budget.
    pub fn storage(&self) -> &StorageBudget {
        &self.storage
    }

    /// Borrow the mutable retained storage budget for an operation that admits input.
    pub fn storage_mut(&mut self) -> &mut StorageBudget {
        &mut self.storage
    }

    /// Create an evaluator context over this request's owner.
    pub fn context(&self) -> EvalContext<'_> {
        context_for(&self.bounds)
    }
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
