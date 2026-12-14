//! The name an operation is written with after a vector receiver, and the
//! operation a written name selects.
//!
//! Entry: an operation, or a method name. Exit: the one spelling both
//! directions share, or `None` for a name that selects no operation.

use super::op::{VectorOp, METHOD_SELECTABLE};

impl VectorOp {
    /// User-facing method name — the spelling that appears after
    /// the receiver dot (`f32x8.<name>(…)`). Centralises the
    /// `"splat"` / `"fma"` / `"load"` / … literals that sema's
    /// dispatcher and diagnostics would otherwise duplicate.
    ///
    /// `LiteralConstruct` returns `"literal"` — there's no method
    /// for it (it's the bare `f32x8(…)` constructor) but the name
    /// keeps diagnostics readable.
    pub fn method_name(self) -> &'static str {
        match self {
            VectorOp::Splat => "splat",
            VectorOp::Load => "load",
            VectorOp::Store => "store",
            VectorOp::Fma => "fma",
            VectorOp::Sum => "sum",
            VectorOp::Max => "max",
            VectorOp::Min => "min",
            VectorOp::Select => "select",
            VectorOp::Shuffle => "shuffle",
            VectorOp::LiteralConstruct => "literal",
            VectorOp::Eq => "eq",
            VectorOp::Movemask => "movemask",
            // Never parsed from source — the pass builds it. The name is
            // the composition it stands for, so a diagnostic or an
            // `--emit=hir` dump reads as the code the user wrote.
            VectorOp::EqMovemask => "eq.movemask",
            VectorOp::Extract => "lane",
            VectorOp::Insert => "withLane",
            VectorOp::Lt => "lt",
            VectorOp::Gt => "gt",
            VectorOp::Convert { .. } => "convert",
            VectorOp::Saturate { .. } => "saturate",
            VectorOp::Reinterpret { .. } => "reinterpret",
            VectorOp::Permute { .. } => "shuffle",
            VectorOp::LaneMin => "laneMin",
            VectorOp::LaneMax => "laneMax",
            VectorOp::Abs => "abs",
            VectorOp::AddSaturating => "addSaturating",
            VectorOp::SubSaturating => "subSaturating",
            VectorOp::MulHigh => "mulHigh",
            VectorOp::DotPairs => "dotPairs",
            VectorOp::LeadingZeros => "leadingZeros",
            VectorOp::PopCount => "popcount",
            VectorOp::StoreCompressed => "storeCompressed",
            VectorOp::Sqrt => "sqrt",
            VectorOp::Floor => "floor",
            VectorOp::Ceil => "ceil",
            VectorOp::Trunc => "trunc",
            VectorOp::Round => "round",
            VectorOp::Gather => "gather",
            VectorOp::GatherAddresses => "gatherAddresses",
            VectorOp::LoadInterleaved { .. } => "loadInterleaved",
        }
    }

    /// The operation a method name written after a vector receiver selects
    /// (`v.<name>(…)`, `f32x8.<name>(…)`), or `None` for a name that selects
    /// none.
    ///
    /// Derived from [`Self::method_name`] over [`METHOD_SELECTABLE`], so the two
    /// directions cannot disagree on a spelling: a name is written once.
    pub fn from_method_name(name: &str) -> Option<VectorOp> {
        METHOD_SELECTABLE
            .iter()
            .copied()
            .find(|op| op.method_name() == name)
    }
}
