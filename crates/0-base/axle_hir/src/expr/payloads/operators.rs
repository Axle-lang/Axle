//! Operator and mutation payloads: binary and unary operators, assignment, compound assignment and increment.
//!
//! Each carries the signedness and exactness verdicts sema stamps for instruction selection.

use crate::expr::call_target::HirLValue;
use crate::expr::{signedness, HirExpr};
use crate::ops::{ArithOp, BitOp, CmpOp, LogicOp, UnaryOp};
use crate::ty::HirType;
use crate::verdict::{ArithExactness, DivFacts};

/// Eager arithmetic binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArithBinary {
    pub op: ArithOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Unified type the two operands must be coerced to before the
    /// operation. Computed by sema (using
    /// `axle_sema::assignability::promote_numeric`) at lowering time;
    /// codegen reads the field instead of re-running the promotion
    /// rule. Defaults to `Unit` when sema couldn't promote — codegen
    /// then falls back to `lhs.ty`.
    pub unified_ty: HirType,
    /// Signedness witness for the integer `sdiv`/`udiv`, `srem`/`urem`
    /// selection, stamped by sema's `hir_analyses::scalar_signedness`
    /// from [`Self::unified_ty`] and read by codegen's `ops::arith`.
    /// Defaults to `Signed` (`#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs deserialisable), the witness every current
    /// scalar carries.
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
    /// What must be emitted around an integer `Div` / `Mod`, and what the
    /// interval analysis proved about each operand — see [`crate::DivFacts`].
    /// Inert for every other [`ArithOp`].
    ///
    /// Grouped on the node rather than held in program-level node-id sets: a
    /// side table loses its entries when a subtree is cloned and renumbered,
    /// and a division whose guard is dropped on the strength of a transplanted
    /// entry is undefined behaviour with no diagnostic.
    ///
    /// Not persisted, matching the sets it supersedes: the proof is rebuilt
    /// every compilation, and the default keeps every guard.
    ///
    /// Boxed and absent by default: only `Div` and `Mod` ever carry it, while
    /// this payload sits on every `+`, `-` and `*` in the program. `None` and
    /// "every guard kept, nothing proved" are the same statement, so the
    /// overwhelmingly common case costs a pointer and no allocation.
    #[serde(skip)]
    pub div: Option<Box<DivFacts>>,
    /// What is proven about this operation's overflow — see
    /// [`ArithExactness`]. Not persisted: the claim is made against one
    /// body's hoisted precheck.
    #[serde(skip)]
    pub exactness: ArithExactness,
}

impl HirArithBinary {
    /// The division plan for this operation — the all-conservative default for
    /// an operation no pass stamped, which is every non-`Div`/`Mod` node.
    pub fn div_facts(&self) -> DivFacts {
        self.div.as_deref().copied().unwrap_or_default()
    }

    /// The division plan, allocating the conservative default on first write.
    /// The only way a pass stamps a division.
    pub fn div_mut(&mut self) -> &mut DivFacts {
        self.div.get_or_insert_with(Box::default)
    }

    /// `true` when this division or remainder cannot trap, whatever the
    /// dividend.
    ///
    /// A float one never does: IEEE-754 answers a zero divisor with `±Inf` or
    /// `NaN`. An integer one traps on `0` and on `-1` (paired with `INT_MIN` the
    /// quotient overflows), so only a literal divisor other than those two makes
    /// it total. A divisor that is not a literal stays on the trapping side,
    /// which keeps a pass that moves or widens the division from hoisting a trap.
    pub fn division_cannot_trap(&self) -> bool {
        if self.unified_ty.is_float() {
            return true;
        }
        match self.rhs.as_int_literal() {
            Some(divisor) => divisor != 0 && divisor != -1,
            None => false,
        }
    }
}

/// Comparison binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCmpBinary {
    pub op: CmpOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Common operand type for the comparison. See
    /// [`HirArithBinary::unified_ty`].
    pub unified_ty: HirType,
    /// Signedness witness picking the `S*` vs `U*` integer order
    /// predicate. Stamped by sema from [`Self::unified_ty`], read by
    /// codegen's `ops::cmp`. See [`HirArithBinary::signedness`].
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
}

impl HirCmpBinary {
    /// The common type an identity comparison (`===`, `!==`) is stamped with:
    /// a raw address, so codegen compares the two operands as pointers, as it
    /// does for any two handles.
    pub fn identity_type() -> HirType {
        HirType::Ptr(None)
    }

    /// Whether the operands are compared as addresses, whatever their types:
    /// the stamp [`Self::identity_type`] leaves, and the one thing telling
    /// `===` from `==` on two objects.
    pub fn compares_addresses(&self) -> bool {
        matches!(self.unified_ty, HirType::Ptr(_))
    }
}

/// Short-circuit logical binary operator payload (`&&` / `||`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirLogicBinary {
    pub op: LogicOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Bit-wise binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirBitBinary {
    pub op: BitOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Signedness of the shifted / masked value, stamped by sema's
    /// `hir_analyses::scalar_signedness` from the **left** operand's type and
    /// read by codegen's `ops::bit` to pick `ashr` vs `lshr` on `>>` and
    /// `sext` vs `zext` when reconciling the widths of `& | ^`.
    ///
    /// The left operand rather than a promoted join, because a shift does not
    /// promote: `u32 << i64_count` is a `u32`. For `& | ^` the two operands
    /// already agree — a disagreement is E0037 — so the left one answers for
    /// both.
    ///
    /// Without it `>>` picked its instruction from the *operator*: `Shr` meant
    /// `ashr` and `Ushr` meant `lshr`, so `u32(4000000000) >> 1` answered
    /// 4147483648. `#[serde(default)]` keeps a pre-field `stdlib_meta.bin`
    /// deserialisable, and `Signed` is what every such blob meant.
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
}

/// Range expression payload — `lo..hi` or `lo..=hi`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirRangeBinary {
    pub inclusive: bool,
    pub lo: Box<HirExpr>,
    pub hi: Box<HirExpr>,
    /// Signedness witness stamped by sema's
    /// `hir_analyses::index_signedness`. Codegen reads this to pick
    /// `ULE`/`ULT` (both ≥ 0) vs `SLE`/`SLT` (mixed). Default
    /// `MixedSigned` so a HIR constructed before the analysis ran
    /// produces correct (if pessimistic) IR. `#[serde(default)]` keeps
    /// pre-field `stdlib_meta.bin` blobs deserialisable, matching the sibling
    /// witnesses on [`HirArithBinary`] / [`HirCmpBinary`] / [`HirCastExpr`].
    #[serde(default)]
    pub signedness: signedness::RangeSignedness,
}

/// Unary operator payload — `-x`, `!x`, `~x`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirUnaryExpr {
    pub op: UnaryOp,
    pub operand: Box<HirExpr>,
}

/// Assignment payload — `target = value`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAssignExpr {
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Compound assignment payload — `target <op>= value`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCompoundExpr {
    pub op: CompoundOp,
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Operator family carried by [`HirCompoundExpr`] — either an
/// arithmetic op (`+=`, `-=`, `*=`, `/=`, `%=`) or a bitwise op
/// (`|=`, `&=`, `^=`, `<<=`, `>>=`). Unifying both under one HIR
/// variant lets codegen reuse the single read-modify-write path
/// (one `lvalue_ptr` evaluation, one load, one store) for both
/// families. A separate `Assign(BitBinary(target_read, rhs))`
/// desugaring would re-evaluate any side effects in the target's
/// index / field path twice; the unified variant evaluates the
/// lvalue once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompoundOp {
    Arith(ArithOp),
    Bit(BitOp),
}

/// Increment / decrement payload — `x++`, `x--`, `++x`, `--x`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirIncDecExpr {
    pub target: HirLValue,
    pub op: IncDecOp,
}

/// Kind of pre/post increment or decrement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum IncDecOp {
    PreInc,
    PreDec,
    PostInc,
    PostDec,
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::HirExprKind;
    use crate::ids::HirNodeId;

    fn operand(ty: HirType, kind: HirExprKind) -> Box<HirExpr> {
        Box::new(HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind))
    }

    fn division(ty: HirType, divisor: HirExprKind) -> HirArithBinary {
        HirArithBinary {
            op: ArithOp::Div,
            lhs: operand(ty.clone(), HirExprKind::IntLiteral(7)),
            rhs: operand(ty.clone(), divisor),
            unified_ty: ty,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }
    }

    #[test]
    fn test_division_cannot_trap_float_runtime_divisor_is_total() {
        let divisor = HirExprKind::Local(crate::ids::LocalId::new(0));
        assert!(division(HirType::F64, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_literal_zero_can_trap() {
        let divisor = HirExprKind::IntLiteral(0);
        assert!(!division(HirType::I32, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_literal_minus_one_can_trap() {
        let divisor = HirExprKind::IntLiteral(-1);
        assert!(!division(HirType::I32, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_literal_two_is_total() {
        let divisor = HirExprKind::IntLiteral(2);
        assert!(division(HirType::I32, divisor).division_cannot_trap());
    }

    #[test]
    fn test_division_cannot_trap_integer_runtime_divisor_can_trap() {
        let divisor = HirExprKind::Local(crate::ids::LocalId::new(0));
        assert!(!division(HirType::I32, divisor).division_cannot_trap());
    }
}
