//! HIR operator enums — sub-partitioning of the AST's single
//! `BinaryOp` / `UnaryOp` into typed groups.
//!
//! The AST emits a single `BinaryOp::Add`; in HIR, sema has already
//! classified whether the operation is arithmetic, string concat,
//! comparison, etc. Each operator family gets its own enum so that
//! HIR consumers (codegen, memory) match on a narrowed set without
//! re-deriving the classification.

/// Arithmetic operators: `+ - * / %`.
///
/// `Add` here is strictly numeric addition; string concatenation has
/// its own HIR variant (`HirExprKind::StringConcat`) so codegen
/// doesn't need to re-classify the operands.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

/// Comparison operators: `== != < <= > >=`. Always produce a bool.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum CmpOp {
    Eq,
    NotEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
}

/// Short-circuit logical operators: `&& ||`. Operands and result
/// must be bool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum LogicOp {
    And,
    Or,
}

/// Bitwise / shift operators on integers: `& | ^ << >> >>>`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum BitOp {
    And,
    Or,
    Xor,
    Shl,
    /// `>>` — arithmetic (sign-replicating) right shift → LLVM `ashr`.
    Shr,
    /// `>>>` — logical (zero-fill) right shift → LLVM `lshr`. Distinct
    /// from `Shr` so a bit-pattern rotate `(x << n) | (x >>> (w-n))` is
    /// expressible without a defensive sign-bit mask — the masked form
    /// blocks LLVM's funnel-shift idiom recognizer.
    Ushr,
}

impl BitOp {
    /// Is this a shift? A shift's right operand is a **count**: it is not
    /// joined with the left one, takes neither the promotion nor a declared
    /// slot's type, and is confined to the shifted width
    /// (`axle_sema`'s `shift_count`). `& | ^` combine two values of one type
    /// and none of that applies.
    pub fn is_shift(self) -> bool {
        match self {
            BitOp::Shl | BitOp::Shr | BitOp::Ushr => true,
            BitOp::And | BitOp::Or | BitOp::Xor => false,
        }
    }
}

/// Unary prefix operators: `-`, `!`, `~`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum UnaryOp {
    /// `-x` — arithmetic negation.
    Neg,
    /// `!x` — logical not (bool operand).
    LogicalNot,
    /// `~x` — bitwise complement (integer operand).
    BitNot,
}

/// Kind of cast, as decided by sema. Codegen emits different LLVM
/// instructions per variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CastKind {
    /// `i32 → i64` etc. — widens an integer without changing sign.
    IntWidening,
    /// `i64 → i32` etc. — truncates to a smaller integer.
    IntTruncation,
    /// `narrowChecked<i8>(x)` — the same conversion as [`Self::IntTruncation`],
    /// with the claim it carries checked: codegen compares the operand
    /// against the target type's own range and traps
    /// (`axle_panic_narrow`) on a value the target cannot hold.
    ///
    /// Distinct from `IntTruncation` because the two say opposite things
    /// about an operand that does not fit — one wraps it deliberately, the
    /// other refuses it — and because a transform that folds a truncation
    /// away must not fold a trap away with it. Sema emits this only where
    /// a check can fail: a narrowing whose operand range it proved always
    /// fits lowers as a plain `IntTruncation`.
    CheckedIntNarrowing,
    /// `i32 → f64` — integer to floating-point.
    IntToFloat,
    /// `f64 → i32` — floating-point to integer (truncating).
    FloatToInt,
    /// `f32 → f64` — widens a float.
    FloatWidening,
    /// `f64 → f32` — narrows a float (`fptrunc`).
    FloatTruncation,
    /// Bitcast-style reinterpretation of identical-width types.
    Reinterpret,
    /// Class → parent-class pointer (always safe).
    Upcast,
    /// Class → child-class pointer (runtime check required).
    Downcast,
    /// `enum → integer` — unwrap the enum to its discriminant tag, then
    /// match the target integer width. Lets a pure-Axle facade hand the
    /// raw discriminant to an `extern "C" fn` that takes the backing int.
    EnumToInt,
    /// `T → T | null` — widen a non-null value (or the bare `null`
    /// literal) into a nullable slot at a call boundary, where the
    /// argument's own type can't carry the parameter's nullability.
    /// Codegen materialises the nullable representation (the tagged
    /// `{ i1, T }` struct for a value primitive, the null-or-pointer form
    /// otherwise) — see `hir_codegen::nullable::lift_into_slot`.
    NullableWrap,
    /// `ptr → extern "C" (A, B) => R` — reinterpret a runtime address as a
    /// C function pointer. Both sides are one machine word, so codegen
    /// emits nothing: the value already *is* the pointer. The cast exists
    /// so the type changes at a place the reader can see, and so the
    /// `unsafe` gate has something to sit on.
    PtrToFn,
    /// `T | null → T` — peel a binding the flow proved non-null
    /// (`if (v != null) { … v … }`, the nullable smart-cast). Codegen
    /// extracts the payload from the tagged `{ i1, T }` struct (a no-op
    /// for a pointer-shaped inner, whose value is already the payload).
    NullableUnwrap,
    /// `Shared<T[]> → T[]` — the array a shared handle holds, lent for one
    /// access. The handle addresses the array's `[capacity | length]`
    /// header, with the refcount header in front of it, so the array's own
    /// pointer is the handle advanced past the array header. Sema inserts it
    /// at an index and at `.length` and never binds it: a view, not an owner.
    SharedArrayPayload,
    /// `Shared<T> → T` — the object a shared handle holds, lent as the
    /// receiver of one method call. The refcount header sits in front of the
    /// object, so the handle already is the object's address: codegen emits
    /// nothing. Sema inserts it at a method receiver and never binds it, so
    /// the handle's own node keeps its `Shared<T>` type and its count.
    SharedPayload,
}

impl CastKind {
    /// `true` for a cast that can abort the program.
    ///
    /// A cast is otherwise a pure value conversion, which is what lets
    /// [`crate::HirExpr::is_read_only_expr`] read through one and what the
    /// `memory(read)` / `willreturn` attributes on the enclosing function
    /// then claim to LLVM. A checked narrowing breaks that: it calls
    /// `axle_panic_narrow`, which writes and exits. Claiming purity over it
    /// lets LLVM delete the call whose result is unused — the assertion
    /// silently removed at `-O1`, with nothing red.
    ///
    /// Enumerated, so a later trapping kind must answer here rather than
    /// inherit `false`.
    pub fn is_trapping(self) -> bool {
        match self {
            CastKind::CheckedIntNarrowing => true,
            CastKind::IntWidening
            | CastKind::IntTruncation
            | CastKind::IntToFloat
            | CastKind::FloatToInt
            | CastKind::FloatWidening
            | CastKind::FloatTruncation
            | CastKind::Reinterpret
            | CastKind::Upcast
            | CastKind::Downcast
            | CastKind::EnumToInt
            | CastKind::NullableWrap
            | CastKind::PtrToFn
            | CastKind::NullableUnwrap
            | CastKind::SharedArrayPayload
            | CastKind::SharedPayload => false,
        }
    }

    /// `true` for a cast whose result is the operand's own object reference,
    /// seen through another type: the class chain moved, or the nullability.
    ///
    /// A value handed over through such a cast hands over the operand itself,
    /// so a question about *who gives the object up* reads through it. A payload
    /// projection is not one: it lends the object a `Shared<T>` handle keeps,
    /// and the handle, not the object, is what its binding owns.
    pub fn keeps_the_object(self) -> bool {
        match self {
            CastKind::Upcast
            | CastKind::Downcast
            | CastKind::NullableWrap
            | CastKind::NullableUnwrap => true,
            CastKind::IntWidening
            | CastKind::IntTruncation
            | CastKind::CheckedIntNarrowing
            | CastKind::IntToFloat
            | CastKind::FloatToInt
            | CastKind::FloatWidening
            | CastKind::FloatTruncation
            | CastKind::Reinterpret
            | CastKind::EnumToInt
            | CastKind::PtrToFn
            | CastKind::SharedArrayPayload
            | CastKind::SharedPayload => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_enums_are_copy() {
        let a = ArithOp::Add;
        let b = a;
        assert_eq!(a, b);
    }

    /// A payload projection lends the object a handle keeps: reading through it
    /// would charge the handle's binding for an object it never gave up.
    #[test]
    fn test_keeps_the_object_holds_class_and_nullability_casts_not_payloads() {
        for kind in [
            CastKind::Upcast,
            CastKind::Downcast,
            CastKind::NullableWrap,
            CastKind::NullableUnwrap,
        ] {
            assert!(kind.keeps_the_object(), "{kind:?}");
        }
        for kind in [
            CastKind::SharedPayload,
            CastKind::SharedArrayPayload,
            CastKind::Reinterpret,
            CastKind::IntWidening,
        ] {
            assert!(!kind.keeps_the_object(), "{kind:?}");
        }
    }

    #[test]
    fn cast_kinds_distinct() {
        assert_ne!(CastKind::IntWidening, CastKind::IntTruncation);
        assert_ne!(CastKind::Upcast, CastKind::Downcast);
    }
}
