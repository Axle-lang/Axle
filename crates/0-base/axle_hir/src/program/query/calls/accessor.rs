//! [`HirAccessor`] — the fault-guarded accessor shape a function implements,
//! stamped on [`crate::program::query::HirFunction`] by one sema pass and read wherever the
//! relational engine needs it.
//!
//! **Why this is a field and not a query.** A container's `get` / `set` / `size`
//! are recognised *by shape*: a leading guard clause whose then-block does
//! nothing but fault, and a tail that does nothing but read or store. Three
//! separate consumers needed that recognition, each walking every body in the
//! program and two of them recomputing the same fault summaries. Recognising it
//! once and stamping it makes the shape a fact on the node — the reader asks
//! *what this function is*, not *what its statements look like* — which is the
//! same reason `visibility` is a field rather than a name re-parse.
//!
//! **Freshness.** The payloads below are clones of body subtrees, taken when the
//! shape is recognised. A pass that rewrote a body would leave them stale, so
//! the stamp is written immediately before its consumer in the schedule and
//! `AnalysesRun::accessor_shape` records that it ran. Nothing may read it
//! without that bit set.

use axle_hir_core::ids::ParamId;
use axle_hir_core::positions::FieldIndex;

use crate::expr::HirExpr;

/// The fault-guarded accessor shape a function implements, if any.
///
/// Each variant names *what the function is*, in terms general enough that a
/// user's `RingBuffer` qualifies exactly as `ArrayList` does — the recognition
/// keys on the guard and tail shapes, never on a type or method name.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirAccessor {
    /// `return self.<field>` and nothing else — the term a bounds guard written
    /// `i < recv.len()` actually names, so a proof about `self.<field>` and a
    /// guard about `recv.len()` are known to be about the same quantity.
    Length {
        /// Index of the field the accessor returns.
        field: FieldIndex,
    },
    /// Faults when `index < 0 || index >= self.<bound_field>`, and otherwise
    /// evaluates `happy_path` with no other effect.
    ///
    /// Discharging the fault at a call site lets the call be replaced by
    /// `happy_path` with the actuals substituted — no call, no nullable box.
    BoundedRead {
        /// Parameter position of the index argument.
        index_param: ParamId,
        /// Field the guard bounds the index against.
        bound_field: FieldIndex,
        /// The non-fault result, referencing only `self` and parameters.
        happy_path: Box<HirExpr>,
    },
    /// Faults on the same out-of-range condition, and otherwise performs exactly
    /// `store` — one `self.<data>[index] = <param>` — and nothing else.
    ///
    /// The tail may bind locals and return a value on the way there; both are
    /// resolved away when the shape is recognised, so `store` stands alone.
    BoundedWrite {
        /// Parameter position of the index argument.
        index_param: ParamId,
        /// Parameter position of the stored value.
        value_param: ParamId,
        /// Field the guard bounds the index against.
        bound_field: FieldIndex,
        /// The store, referencing only `self` and parameters.
        store: Box<HirExpr>,
    },
}

impl HirAccessor {
    /// The field a bounds guard on this accessor names — the length field for
    /// every variant, which is what makes a `Length` accessor and a
    /// `BoundedRead` on the same field known to speak about one quantity.
    pub fn bound_field(&self) -> FieldIndex {
        match self {
            HirAccessor::Length { field } => *field,
            HirAccessor::BoundedRead { bound_field, .. }
            | HirAccessor::BoundedWrite { bound_field, .. } => *bound_field,
        }
    }
}
