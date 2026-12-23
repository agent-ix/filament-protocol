// SPDX-License-Identifier: AGPL-3.0-or-later
//! Finite value bounds and a fresh execution context for slot tests.

use filament_eval::StorageLimits;
use filament_exact::{Bounds, Cancel, StorageBudget, StorageClass, ValueLimits};
use fsl_eval::context::{EvalContext, StorageSettings};

/// The finite owner for one fixture request. It keeps the cancellation-bearing
/// bounds and retained storage budget together so all subcalls can share them.
#[allow(dead_code)]
pub struct Owner {
    bounds: Bounds,
    storage: StorageBudget,
}

#[allow(dead_code)]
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

    /// Create an evaluator context over this request's owner.
    pub fn context(&self) -> EvalContext<'_> {
        context_for(&self.bounds)
    }
}

/// Replay one counterexample under one finite request owner.
pub fn replay_counterexample(
    counterexample: &filament_protocol::refinement::Counterexample,
    request: &filament_protocol::refinement::RefinementRequest,
) -> bool {
    let owner = Owner::new(Cancel::new());
    let context = owner.context();
    counterexample
        .replay(request, &context)
        .expect("the replay request remains within its finite owner")
}

/// Create finite value bounds over the supplied cancellation handle.
pub fn bounds_with_cancel(cancel: Cancel) -> Bounds {
    Bounds::new(value_limits(), cancel)
}

/// Finite value limits shared by each request owner.
pub fn value_limits() -> ValueLimits {
    ValueLimits {
        integer_bits: 1 << 20,
        decimal_digits: 1 << 20,
        scale_expansion: 1 << 20,
        text_input_bytes: 1 << 20,
        text_scalars: 1 << 20,
        normalized_scalars: 1 << 20,
        unit_edges: 1 << 20,
        value_occurrences: 1 << 20,
    }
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
    StorageBudget::new(StorageClass::Builder, 16 << 20)
}
