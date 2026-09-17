//! The constants a lowering mints, and which door each one goes through.
//!
//! Two doors for an integer constant, and the call site chooses. A **value** —
//! a length, an offset, a limit — goes through [`FnBuilder::const_exact`] or
//! [`FnBuilder::const_int`], which refuse a width that would change it. A
//! **bit pattern** — `1 << sign_pos`, an `int_min` mask, a tag — goes through
//! [`FnBuilder::const_bits`] or [`FnBuilder::const_of_kind`], where LLVM
//! truncates, which is what the hardware does and what the pattern was written
//! for. Only the site knows which one it wrote.
//!
//! The checked door takes the window admitting **either reading** of the width
//! — `0xFF` and `-1` are both eight-bit values — because an LLVM integer type
//! carries no signedness for a caller to state. Refusing is the conservative
//! direction: a rejected constant is a typed error at the site that asked, an
//! accepted wrong one is a literal no later pass has reason to question.
//!
//! The `_like` family takes its width from a value already in hand. That is
//! the question a site asks when it writes "a one, as wide as this" — and
//! reading the width off the operand is what keeps a mask and the value it
//! masks from drifting apart.

use inkwell::types::BasicTypeEnum;

use axle_common::{IntBits, IntKind};

use super::sealed::Wraps;
use super::{
    Array, Cond, Float, FloatBits, FnBuilder, FromValue, Int, IntRepr, IntWindow, IrError,
    IrResult, Pointer, Repr, Struct, Value,
};

/// The value is not one the type's width holds under either reading.
const VALUE_OUTSIDE_WIDTH: &str = "the type's width holds no such value";

/// The width has no representable window — over 64 bits, which LLVM's
/// `u64`-taking constant door could not carry regardless.
const WIDTH_HAS_NO_WINDOW: &str = "no window for a width past 64 bits";

/// A scalable vector's element count is not known until the program runs, so
/// no undefined value of one can be named here. Its *zero* can: LLVM spells
/// that `zeroinitializer` whatever the count turns out to be.
const NO_SCALABLE_VECTOR: &str = "a scalable vector has no statically sized undefined value";

/// What fills the bits above a pattern's own width.
///
/// The pattern door takes a `u64`, and a type wider than the pattern has bits
/// left over. Which value they take is not a property of the number — `0xFF` at
/// `i32` is `255` zero-filled and `-1` sign-extended — so the site that wrote
/// the pattern is the only one that can say.
///
/// An enum and not a `bool`, because `const_bits(ty, mask, SignFill::Zeroed)` names the
/// question nowhere: a reader has to find the signature to learn what `false`
/// refused (CONV-015). It is also the direction that goes wrong silently — a
/// mask filled with ones where zeroes were meant is a valid constant, and the
/// `and` that keeps those bits reports nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignFill {
    /// The pattern's high bit fills the width above it — what a negative
    /// literal and an all-ones mask need.
    SignExtended,
    /// Zeroes fill it — the reading of an unsigned count, an offset, a shift
    /// amount or a tag.
    Zeroed,
}

impl SignFill {
    /// The fill a value's own sign asks for: sign-extended when it is
    /// negative, zeroed otherwise.
    ///
    /// The bridge for the sites that compute the answer rather than write it —
    /// [`FnBuilder::const_exact`] and the window guard's bounds, where the
    /// pattern comes from an `i128` whose sign is the whole of the question.
    pub fn of_signed(value: i128) -> Self {
        if value < 0 {
            Self::SignExtended
        } else {
            Self::Zeroed
        }
    }

    /// The fill a reading asks for, where the caller already holds the
    /// signedness as a flag — `IntKind::is_signed`, a sema stamp.
    pub fn from_signed(signed: bool) -> Self {
        if signed {
            Self::SignExtended
        } else {
            Self::Zeroed
        }
    }

    /// Whether the high bits take the pattern's sign — the shape LLVM's own
    /// constant door asks for.
    pub(crate) fn sign_extends(self) -> bool {
        matches!(self, Self::SignExtended)
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `value` as a constant of `repr`, refused when the width does not hold
    /// it.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when `repr`'s width holds
    /// no such value under either reading, or when that width is past 64 bits.
    /// The detail names the value and the window, in the order a reader needs
    /// them.
    pub fn const_exact(&self, repr: IntRepr<'ctx>, value: i128) -> IrResult<Int<'ctx>> {
        let bits = repr.bits();
        let window = IntWindow::either_reading(bits)
            .ok_or_else(|| IrError::shape_detail(WIDTH_HAS_NO_WINDOW, format!("i{bits}")))?;
        if !window.holds(value) {
            return Err(IrError::shape_detail(
                VALUE_OUTSIDE_WIDTH,
                format!(
                    "{value} is not an i{bits}: {}..={} read signed or unsigned",
                    window.min, window.max
                ),
            ));
        }
        // `value as u64` is the full two's-complement pattern, so LLVM
        // truncates it to `bits` and the extension flag has nothing left to
        // decide — see the module doc, and the test that pins it.
        Ok(self.const_bits(repr, value as u64, SignFill::of_signed(value)))
    }

    /// `value` as a constant `bits` wide. [`Self::const_exact`] at a width the
    /// site states rather than one it holds a representation for.
    ///
    /// # Errors
    /// See [`Self::const_exact`].
    pub fn const_int(&self, bits: IntBits, value: i128) -> IrResult<Int<'ctx>> {
        self.const_exact(self.int_type(bits), value)
    }

    /// `value` as a constant as wide as `of`.
    ///
    /// # Errors
    /// See [`Self::const_exact`].
    pub fn const_like(&self, of: Int<'ctx>, value: i128) -> IrResult<Int<'ctx>> {
        self.const_exact(of.repr(), value)
    }

    /// Zero, as wide as `of`.
    pub fn zero_like(&self, of: Int<'ctx>) -> Int<'ctx> {
        self.const_bits(of.repr(), 0, SignFill::Zeroed)
    }

    /// Every bit set, as wide as `of` — the mask a caller ANDs or XORs
    /// against.
    pub fn ones_like(&self, of: Int<'ctx>) -> Int<'ctx> {
        // Sign-extending `-1` fills the width whatever it is, which is what
        // `const_all_ones` does and spares naming a second door for it.
        self.const_bits(of.repr(), u64::MAX, SignFill::SignExtended)
    }

    /// An integer constant of width `repr` holding the bits of `v`, with
    /// `fill` deciding what the width above `v` takes.
    ///
    /// The pattern door — see the module doc. It is the primitive the two
    /// below delegate to.
    pub fn const_bits(&self, repr: IntRepr<'ctx>, v: u64, fill: SignFill) -> Int<'ctx> {
        repr.const_bits(v, fill)
    }

    /// The constant of `kind` denoting `value` — where a source literal stops
    /// being a mathematical integer and becomes machine bits.
    ///
    /// A literal is carried at the width it may *denote* (no 64-bit integer
    /// holds both `i64::MIN` and `u64::MAX`), and LLVM wants a constant of the
    /// operand's own width. [`IntKind::wrap`] bridges them by two's-complement
    /// reduction, so a literal that fits produces itself and one that does not
    /// produces the value the program would compute. Sema range-checks before
    /// this point, and the `as u64` is exact: `wrap` has already reduced into a
    /// window at most 64 bits wide.
    pub fn const_of_kind(&self, kind: IntKind, value: i128) -> Int<'ctx> {
        self.const_bits(
            self.int_type_of(kind),
            kind.wrap(value) as u64,
            SignFill::from_signed(kind.is_signed()),
        )
    }

    // `const_of_kind` is the door for a width the language names. The three
    // below stay because their width is not the language's: an `i64` byte
    // offset, an `i64` unsigned count and an `i8` buffer byte are the
    // machine's, and naming a machine width through `IntKind` at every offset
    // site would read as a claim about a type that has none.

    /// An `i64` constant equal to `v`.
    pub fn const_i64(&self, v: i64) -> Int<'ctx> {
        self.const_bits(
            self.int_type(IntBits::B64),
            v as u64,
            SignFill::SignExtended,
        )
    }

    /// An `i64` constant equal to the unsigned `v`.
    pub fn const_u64(&self, v: u64) -> Int<'ctx> {
        self.const_bits(self.int_type(IntBits::B64), v, SignFill::Zeroed)
    }

    /// An `i8` constant — one byte of a buffer.
    pub fn const_byte(&self, v: u8) -> Int<'ctx> {
        self.const_bits(self.int_type(IntBits::B8), u64::from(v), SignFill::Zeroed)
    }

    /// An `i1` constant.
    pub fn const_bool(&self, value: bool) -> Cond<'ctx> {
        Cond::wrap(
            self.const_bits(self.bool_type(), u64::from(value), SignFill::Zeroed)
                .llvm(),
        )
    }

    /// A floating-point constant of width `bits`.
    pub fn const_float(&self, bits: FloatBits, value: f64) -> Float<'ctx> {
        Float::wrap(self.float_type(bits).llvm().const_float(value))
    }

    /// A null address (`ptr null` in textual IR).
    pub fn const_null(&self) -> Pointer<'ctx> {
        Pointer::wrap(self.pointer_type().llvm().const_null())
    }

    /// The zero value of `repr` — a zero integer, a zero float, a null
    /// address, an all-zero aggregate.
    pub fn zero_of(&self, repr: impl Into<Repr<'ctx>>) -> Value<'ctx> {
        Value::wrap(match repr.into().llvm() {
            BasicTypeEnum::IntType(t) => t.const_zero().into(),
            BasicTypeEnum::FloatType(t) => t.const_zero().into(),
            BasicTypeEnum::PointerType(t) => t.const_null().into(),
            BasicTypeEnum::ArrayType(t) => t.const_zero().into(),
            BasicTypeEnum::StructType(t) => t.const_zero().into(),
            BasicTypeEnum::VectorType(t) => t.const_zero().into(),
            BasicTypeEnum::ScalableVectorType(t) => t.const_zero().into(),
        })
    }

    /// The undefined value of `repr` — what an aggregate is built from, one
    /// `insertvalue` at a time.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) for a scalable vector,
    /// whose element count is not known until the program runs.
    pub fn undef_of(&self, repr: impl Into<Repr<'ctx>>) -> IrResult<Value<'ctx>> {
        Ok(Value::wrap(match repr.into().llvm() {
            BasicTypeEnum::IntType(t) => t.get_undef().into(),
            BasicTypeEnum::FloatType(t) => t.get_undef().into(),
            BasicTypeEnum::PointerType(t) => t.get_undef().into(),
            BasicTypeEnum::ArrayType(t) => t.get_undef().into(),
            BasicTypeEnum::StructType(t) => t.get_undef().into(),
            BasicTypeEnum::VectorType(t) => t.get_undef().into(),
            BasicTypeEnum::ScalableVectorType(_) => return Err(IrError::shape(NO_SCALABLE_VECTOR)),
        }))
    }

    /// `values` as one constant run of `element`, or `None` when any of them
    /// is not a constant of that kind.
    ///
    /// The kind test is here rather than at the call site because LLVM hangs
    /// `const_array` off the *element* type: folding a literal means
    /// recovering the element kind and narrowing every value to it, which is a
    /// match over LLVM's enum and the one thing a back end has no way to
    /// write. Refusing is always safe — the caller that gets `None` builds the
    /// run in memory, the fold being an optimisation rather than a
    /// correctness gate.
    pub fn const_array(&self, element: Repr<'ctx>, values: &[Value<'ctx>]) -> Option<Array<'ctx>> {
        const_array_of(element, values)
    }
}

/// The fold itself, shared with [`Types::const_array`](super::Types::const_array)
/// — a constant has no position, so a caller holding no builder reaches it
/// through the type family instead.
pub(super) fn const_array_of<'ctx>(
    element: Repr<'ctx>,
    values: &[Value<'ctx>],
) -> Option<Array<'ctx>> {
    match element.llvm() {
        BasicTypeEnum::IntType(t) => Some(Array::wrap(
            t.const_array(&constants::<Int>(values, |v| v.is_const())?),
        )),
        BasicTypeEnum::FloatType(t) => Some(Array::wrap(
            t.const_array(&constants::<Float>(values, |v| v.is_const())?),
        )),
        // A run of records, which is what a descriptor a runtime walks is: a
        // table of fixed-shape entries, folded into one initialiser rather
        // than stored field by field at startup.
        BasicTypeEnum::StructType(t) => Some(Array::wrap(
            t.const_array(&constants::<Struct>(values, |v| v.is_const())?),
        )),
        // The kinds no caller folds yet. Named rather than defaulted so
        // adding one is a decision, and refusing costs only the fold.
        BasicTypeEnum::PointerType(_)
        | BasicTypeEnum::ArrayType(_)
        | BasicTypeEnum::VectorType(_)
        | BasicTypeEnum::ScalableVectorType(_) => None,
    }
}

/// The values as LLVM holds them, or `None` unless every one of them is a
/// constant of `T`'s kind. Both halves matter to a fold: a non-constant has no
/// place in an initialiser, and a value of another kind is a literal whose
/// elements did not all widen to the storage type.
fn constants<'ctx, T: FromValue<'ctx> + Wraps<'ctx>>(
    values: &[Value<'ctx>],
    is_const: impl Fn(&T::Llvm) -> bool,
) -> Option<Vec<T::Llvm>> {
    values
        .iter()
        .map(|v| T::from_value(*v).map(Wraps::llvm).filter(&is_const))
        .collect()
}
