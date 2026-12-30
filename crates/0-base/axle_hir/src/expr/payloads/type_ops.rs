//! Type-directed payloads: casts, runtime type checks and layout queries.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ops::CastKind;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::NarrowingFit;

use crate::expr::HirExpr;

/// `sizeof<T>()` / `offsetof(T, field)` — one payload for both, because
/// they are one question asked with and without a field.
///
/// `field` is a **declaration** index, the same one `HirFieldExpr.index`
/// carries. Codegen translates it to the physical slot through
/// `phys_field_index` like every other field access, so a measurement and
/// a read of the same field can never disagree about where it went.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HirLayoutQuery {
    /// The type being measured.
    pub ty: HirType,
    /// `None` asks for the type's size; `Some(i)` asks for the byte
    /// offset of the field declared at index `i`.
    pub field: Option<FieldIndex>,
}

/// `expr as T` — type cast payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCastExpr {
    pub expr: Box<HirExpr>,
    pub to: HirType,
    pub kind: CastKind,
    /// Whether a narrowing keeps its operand's value — stamped by sema's
    /// `hir_analyses::range` from the operand's proven interval and read by
    /// codegen's `expr::casts` to emit the truncation with `nsw`.
    ///
    /// The fact is not about the cast, it is about the **round trip**: an API
    /// narrower than its callers' values produces `x as i32 as i64`, and the
    /// pair is the identity on `x` exactly when this witness holds. Sema's
    /// `narrowing_roundtrip` rewrites it that way, since LLVM does not fold
    /// `sext (trunc nsw x)` from the flag. Defaults to [`NarrowingFit::Unknown`]
    /// (`#[serde(default)]` keeps pre-field `stdlib_meta.bin` blobs
    /// deserialisable), which emits
    /// the plain truncation every cast carried before the stamp existed.
    ///
    /// It carries its provenance because two passes prove it from **different
    /// premises**, and one of them must not overwrite the other. `range` proves
    /// a *value* premise (the operand's interval fits the target window) and
    /// rewrites its verdict every round, negative answers included. A width
    /// premise — a length, or a value the relational engine bounded by one —
    /// is invisible to an interval domain, which routes every memory read to ⊤;
    /// its silence is ignorance, not a counter-example. See
    /// [`axle_hir_core::stamp::Stamped`] and `range::carry::narrowing_fit` for the
    /// resulting who-wins rule.
    #[serde(default)]
    pub narrowing_fit: Stamped<NarrowingFit>,
    /// Which signed/unsigned instruction this cast lowers to — `sext` vs
    /// `zext` on an `IntWidening`, `sitofp` vs `uitofp` on an `IntToFloat`,
    /// `fptosi` vs `fptoui` on a `FloatToInt`.
    ///
    /// Stamped by sema's `hir_analyses::scalar_signedness` from whichever end
    /// of the conversion is the integer one: the **source** for the first two,
    /// the **target** for `FloatToInt`. It names the instruction rather than an
    /// operand, because on a float→int cast the source has no signedness to
    /// read and the answer is still needed. Defaults to `Signed`. See
    /// [`HirArithBinary::signedness`].
    #[serde(default)]
    pub signedness: ScalarSignedness,
}

impl HirCastExpr {
    /// Record the interval pass's verdict on [`Self::narrowing_fit`]: a fit when
    /// the operand's interval lies inside the target window, the conservative
    /// default otherwise. Rewritten every round, positive and negative.
    ///
    /// Declines when the relational pass owns the stamp. Its width premise is
    /// invisible to the interval domain, which routes every field read and call
    /// result to top, so silence from this pass carries no information, and
    /// clearing on it would make the answer depend on which pass ran last.
    pub fn settle_value_fit(&mut self, fits: bool) {
        let owned_by_value_premise =
            matches!(self.narrowing_fit.by, PassId::Lowering | PassId::Range);
        if !owned_by_value_premise {
            return;
        }
        let verdict = match fits {
            true => Stamped::new(
                NarrowingFit::SignedValue,
                PassId::Range,
                Reason::OperandIntervalFitsTarget,
            ),
            false => Stamped::default(),
        };
        self.set_narrowing_fit(verdict);
    }

    /// Record the relational pass's verdict: the receiver's size width bounds the
    /// operand. Only ever raises the fit, never clears it, because the interval
    /// pass is the one that owns refutation.
    pub fn refine_width_fit(&mut self) {
        let verdict = Stamped::new(
            NarrowingFit::SignedValue,
            PassId::Relational,
            Reason::ContainerWidthBound,
        );
        self.set_narrowing_fit(verdict);
    }

    /// Record the signedness of the instruction the cast lowers to.
    ///
    /// The last writer wins, and the order is the schedule's: a transform that
    /// rebuilds a cast states what it knows, and `hir_analyses::scalar_signedness`
    /// runs after every transform and restates the answer for every cast, so no
    /// provisional value reaches codegen.
    pub fn set_signedness(&mut self, signedness: ScalarSignedness) {
        self.signedness = signedness;
    }

    /// The fact's write primitive (CONV-040), reached only through
    /// [`Self::settle_value_fit`] and [`Self::refine_width_fit`], which carry the
    /// ownership rule between the two passes that conclude it.
    fn set_narrowing_fit(&mut self, narrowing_fit: Stamped<NarrowingFit>) {
        self.narrowing_fit = narrowing_fit;
    }
}

/// `expr is T` — runtime type check payload.
///
/// Only the positive form is a node: the parser desugars `expr !is T`
/// to `Unary(LogicalNot, TypeCheck(expr, T))`, so a negation is the
/// logical-not of a positive check, never a distinct shape here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirTypeCheck {
    pub expr: Box<HirExpr>,
    pub against: TypeId,
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;

    use super::*;
    use crate::expr::HirExprKind;

    fn truncation() -> HirCastExpr {
        let operand = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        );
        HirCastExpr {
            expr: Box::new(operand),
            to: HirType::I32,
            kind: CastKind::IntTruncation,
            narrowing_fit: Stamped::default(),
            signedness: ScalarSignedness::default(),
        }
    }

    /// The interval pass states its positive and negative verdict every round
    /// over a stamp it owns.
    #[test]
    fn test_settle_value_fit_rewrites_its_own_verdict_both_ways() {
        let mut cast = truncation();
        cast.settle_value_fit(true);
        assert_eq!(*cast.narrowing_fit, NarrowingFit::SignedValue);
        assert_eq!(cast.narrowing_fit.by, PassId::Range);
        cast.settle_value_fit(false);
        assert_eq!(cast.narrowing_fit, Stamped::default());
    }

    /// Reddens when the interval pass's silence clears, or re-attributes, the
    /// relational pass's verdict.
    #[test]
    fn test_settle_value_fit_leaves_the_relational_verdict_alone() {
        let mut cast = truncation();
        cast.refine_width_fit();
        cast.settle_value_fit(false);
        cast.settle_value_fit(true);
        assert_eq!(*cast.narrowing_fit, NarrowingFit::SignedValue);
        assert_eq!(cast.narrowing_fit.by, PassId::Relational);
        assert_eq!(cast.narrowing_fit.why, Reason::ContainerWidthBound);
    }

    /// The relational verdict lands over the interval pass's and takes the
    /// provenance with it.
    #[test]
    fn test_refine_width_fit_takes_the_provenance_over_an_interval_verdict() {
        let mut cast = truncation();
        cast.settle_value_fit(true);
        cast.refine_width_fit();
        assert_eq!(cast.narrowing_fit.by, PassId::Relational);
    }

    #[test]
    fn test_set_signedness_last_writer_wins() {
        let mut cast = truncation();
        cast.set_signedness(ScalarSignedness::Unsigned);
        cast.set_signedness(ScalarSignedness::Signed);
        assert_eq!(cast.signedness, ScalarSignedness::Signed);
    }
}
