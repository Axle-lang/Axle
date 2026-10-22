//! Type-directed payloads: casts, runtime type checks and layout queries.

use crate::expr::{signedness, HirExpr};
use crate::ids::TypeId;
use crate::ops::CastKind;
use crate::stamp::Stamped;
use crate::ty::HirType;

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
    pub field: Option<u32>,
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
    /// [`crate::stamp::Stamped`] and `range::carry::narrowing_fit` for the
    /// resulting who-wins rule.
    #[serde(default)]
    pub narrowing_fit: Stamped<signedness::NarrowingFit>,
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
    pub signedness: signedness::ScalarSignedness,
}

impl HirCastExpr {
    /// Stamp [`Self::narrowing_fit`] — the fact's one write door (CONV-040).
    ///
    /// Two passes conclude it from premises that cannot see each other, so
    /// `git grep set_narrowing_fit` is what states both writers:
    /// `range::carry::narrowing_fit` proves a *value* premise and rewrites its
    /// verdict every round, positive and negative; the relational
    /// `dataflow::width_stamp` proves a *width* premise the interval domain
    /// cannot see and refines without ever clearing. The who-wins rule that keeps
    /// the two apart reads the stamp's provenance at each write site, not here —
    /// this door replaces the write, not the protocol.
    pub fn set_narrowing_fit(&mut self, narrowing_fit: Stamped<signedness::NarrowingFit>) {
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
