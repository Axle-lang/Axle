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

impl ArithOp {
    /// `true` for `/` and `%`: the operators a zero divisor traps, and whose
    /// quotient of the smallest integer by `-1` does not exist.
    pub fn is_division(self) -> bool {
        match self {
            ArithOp::Div | ArithOp::Mod => true,
            ArithOp::Add | ArithOp::Sub | ArithOp::Mul => false,
        }
    }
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

impl CmpOp {
    /// `true` for `<`, `<=`, `>` and `>=` — the comparisons that sort data.
    /// Equality tests are skewed too often (a sentinel, a miss) to be called
    /// unpredictable from their shape.
    pub fn orders(self) -> bool {
        match self {
            CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => true,
            CmpOp::Eq | CmpOp::NotEq => false,
        }
    }

    /// The comparison that holds of `(b, a)` exactly when this one holds of
    /// `(a, b)`: `<` and `>` trade places, as do `<=` and `>=`, and the two
    /// equality tests read the same either way.
    #[must_use]
    pub fn mirrored(self) -> CmpOp {
        match self {
            CmpOp::Less => CmpOp::Greater,
            CmpOp::LessEq => CmpOp::GreaterEq,
            CmpOp::Greater => CmpOp::Less,
            CmpOp::GreaterEq => CmpOp::LessEq,
            CmpOp::Eq => CmpOp::Eq,
            CmpOp::NotEq => CmpOp::NotEq,
        }
    }

    /// The comparison that holds of `(a, b)` exactly when this one does not,
    /// over integers: the ordering operators trade with their `>=` / `<=`
    /// mirror, and the two equality tests swap. A float comparison is not its
    /// own complement when a `NaN` is involved, so callers restrict this to
    /// integer operands.
    #[must_use]
    pub fn negated(self) -> CmpOp {
        match self {
            CmpOp::Less => CmpOp::GreaterEq,
            CmpOp::LessEq => CmpOp::Greater,
            CmpOp::Greater => CmpOp::LessEq,
            CmpOp::GreaterEq => CmpOp::Less,
            CmpOp::Eq => CmpOp::NotEq,
            CmpOp::NotEq => CmpOp::Eq,
        }
    }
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
    /// `i8::from(x)` — an integer narrowed into the target's own range, or
    /// `null` when the target cannot hold it. The cast's type is `T | null`
    /// and its operand an integer; codegen tests the operand against the
    /// target window and builds the nullable pair, with no trap.
    ///
    /// Always typed nullable, whether or not a proof shows the test cannot
    /// fail: the type of a conversion never depends on what the compiler
    /// happened to prove. A proven fit only drops the test.
    FallibleIntNarrowing,
    /// `i8::clamp(x)` — an integer saturated to the target's own range:
    /// below the floor reads as the floor, above the ceiling as the ceiling.
    /// Never traps and never wraps.
    SaturatingIntNarrowing,
    /// `i32::from(f)` — a float converted when it names an integer the target
    /// holds, `null` for a NaN, an infinity, a fraction or a value past the
    /// range. The cast's type is `T | null` and its operand a float.
    FallibleFloatToInt,
    /// `char::from(n)` — an integer read as a Unicode scalar value, or `null`
    /// for a number that is no code point: negative, past `0x10FFFF`, or one of
    /// the surrogates. The cast's type is `char | null` and its operand an
    /// integer.
    FallibleCodepoint,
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
    /// otherwise) — see `axle_codegen_lowering::types::nullable::lift_into_slot`.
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
    /// `true` for a cast that reads a `Shared<T>` handle as its payload.
    pub fn is_shared_payload(self) -> bool {
        matches!(self, CastKind::SharedPayload | CastKind::SharedArrayPayload)
    }

    /// `true` for a cast that can abort the program.
    ///
    /// A cast is otherwise a pure value conversion, which is what lets
    /// `HirExpr::is_read_only_expr` read through one and what the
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
            | CastKind::FallibleIntNarrowing
            | CastKind::SaturatingIntNarrowing
            | CastKind::FallibleFloatToInt
            | CastKind::FallibleCodepoint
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

    /// `true` for a narrowing cast whose fit the interval proof can stamp: when
    /// the operand's range is shown to sit inside the target's window, the
    /// runtime test the kind carries (a compare and a branch, a clamp, a trap
    /// guard — a plain truncation carries none) has nothing to catch, and
    /// codegen emits the plain conversion.
    ///
    /// The one place the set is named, read by the stamping pass and by codegen,
    /// so a kind joins the proof by being listed here.
    pub fn is_range_tested(self) -> bool {
        match self {
            CastKind::IntTruncation
            | CastKind::CheckedIntNarrowing
            | CastKind::FallibleIntNarrowing
            | CastKind::SaturatingIntNarrowing => true,
            CastKind::IntWidening
            | CastKind::FallibleFloatToInt
            | CastKind::FallibleCodepoint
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
            | CastKind::FallibleIntNarrowing
            | CastKind::SaturatingIntNarrowing
            | CastKind::FallibleFloatToInt
            | CastKind::FallibleCodepoint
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

    /// Whether the cast converts a number to another number, with no check,
    /// no pointer and no object behind it.
    pub fn is_scalar_conversion(self) -> bool {
        match self {
            CastKind::IntWidening
            | CastKind::IntTruncation
            | CastKind::IntToFloat
            | CastKind::FloatToInt
            | CastKind::FloatWidening
            | CastKind::FloatTruncation => true,
            CastKind::FallibleIntNarrowing
            | CastKind::SaturatingIntNarrowing
            | CastKind::FallibleFloatToInt
            | CastKind::FallibleCodepoint
            | CastKind::CheckedIntNarrowing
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mirrored_swaps_the_ordering_operators_and_is_its_own_inverse() {
        assert_eq!(CmpOp::Less.mirrored(), CmpOp::Greater);
        assert_eq!(CmpOp::Greater.mirrored(), CmpOp::Less);
        assert_eq!(CmpOp::LessEq.mirrored(), CmpOp::GreaterEq);
        assert_eq!(CmpOp::GreaterEq.mirrored(), CmpOp::LessEq);
        // (in)equality is symmetric — unchanged.
        assert_eq!(CmpOp::Eq.mirrored(), CmpOp::Eq);
        assert_eq!(CmpOp::NotEq.mirrored(), CmpOp::NotEq);
        // Involutive: mirroring twice is the identity for every operator.
        for op in [
            CmpOp::Less,
            CmpOp::LessEq,
            CmpOp::Greater,
            CmpOp::GreaterEq,
            CmpOp::Eq,
            CmpOp::NotEq,
        ] {
            assert_eq!(op.mirrored().mirrored(), op);
        }
    }

    #[test]
    fn test_negated_swaps_each_operator_with_its_complement_and_is_its_own_inverse() {
        assert_eq!(CmpOp::Less.negated(), CmpOp::GreaterEq);
        assert_eq!(CmpOp::LessEq.negated(), CmpOp::Greater);
        assert_eq!(CmpOp::Greater.negated(), CmpOp::LessEq);
        assert_eq!(CmpOp::GreaterEq.negated(), CmpOp::Less);
        assert_eq!(CmpOp::Eq.negated(), CmpOp::NotEq);
        assert_eq!(CmpOp::NotEq.negated(), CmpOp::Eq);
        for op in [
            CmpOp::Less,
            CmpOp::LessEq,
            CmpOp::Greater,
            CmpOp::GreaterEq,
            CmpOp::Eq,
            CmpOp::NotEq,
        ] {
            assert_eq!(op.negated().negated(), op, "{op:?}");
        }
    }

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

    #[test]
    fn test_is_division_holds_of_the_two_operators_a_zero_divisor_traps() {
        assert!(ArithOp::Div.is_division());
        assert!(ArithOp::Mod.is_division());
        for op in [ArithOp::Add, ArithOp::Sub, ArithOp::Mul] {
            assert!(!op.is_division(), "{op:?}");
        }
    }
}
