//! The values a program computes, named for what they are rather than for the
//! enum LLVM sorts them into.
//!
//! Each wraps one inkwell value and holds it private, so the back end reaches
//! LLVM's surface through a door here or not at all. That is the whole of the
//! type: none of them claims anything beyond the kind, which is why none of
//! them has an `assume` door. A value is obtained from an operation that
//! produced one, or from a fallible read that checked the kind.
//!
//! `Cond` is the exception that proves the shape — it wraps an `Int` and *does*
//! claim something (the bit came from an operation producing a truth), which is
//! why it lives in its own module with its assumption written out.
//!
//! # Widening is free, narrowing is not
//!
//! A member converts into [`Value`] through `From`, so every kernel door takes
//! `impl Into<Value>` and a call site never writes the widening. The other
//! direction asks a question LLVM can answer no to, so it is
//! [`Value::as_int`] and its siblings, or [`expect_int`](crate::downcast) when
//! the caller wants the refusal as a diagnostic rather than a `None`.
//!
//! [`FromValue`] is that same narrowing where the kind is a type parameter —
//! what a door annotated with the type it will answer at needs, and the only
//! reason the two directions are traits at all.

use inkwell::values::{
    ArrayValue, BasicValueEnum, FloatMathValue, FloatValue, InstructionOpcode, IntMathValue,
    IntValue, PointerValue, StructValue, VectorValue,
};

use super::{
    sealed, sealed::Wraps, Cond, FloatRepr, Instruction, IntRepr, Repr, StructRepr, VectorRepr,
};

/// A value the program computes, of a kind not yet narrowed.
///
/// What a lowerer hands back and what a store takes: the one type that can name
/// the result of any expression.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Value<'ctx>(BasicValueEnum<'ctx>);

/// A machine integer — and, LLVM making no distinction, a boolean.
///
/// A predicate that a branch may test is a [`Cond`] instead, which says where
/// its bit came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Int<'ctx>(IntValue<'ctx>);

/// An address whose pointee type is not stated.
///
/// The contrast with [`Addr`](crate::ir::Addr) is the point: an `Addr` knows
/// what it holds and can therefore load and store, while a `Pointer` is the raw
/// machine word. Opaque pointers erased the distinction in the IR, so it is
/// carried here or nowhere.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Pointer<'ctx>(PointerValue<'ctx>);

/// A floating-point value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Float<'ctx>(FloatValue<'ctx>);

/// Several values of one kind, computed together — one lane each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Vector<'ctx>(VectorValue<'ctx>);

/// An aggregate held in registers: a tagged union's payload, a fat pointer, a
/// tuple returned by value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Struct<'ctx>(StructValue<'ctx>);

/// A fixed run of values of one type, as a single value.
///
/// Distinct from [`Vector`]: an array is storage the program indexes, a vector
/// is lanes an instruction operates on together.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Array<'ctx>(ArrayValue<'ctx>);

/// A kind a [`Value`] narrows back to.
///
/// The generic half of [`Value::as_int`] and its siblings, for a door that
/// answers at the type it was given: `load(int_repr)` comes back an [`Int`]
/// because the representation said so. Sealed to the kinds LLVM has, which is
/// a fact about LLVM and not an extension point.
pub trait FromValue<'ctx>: Sized + sealed::Sealed {
    /// `value` at this kind, or `None` when it is another.
    fn from_value(value: Value<'ctx>) -> Option<Self>;
}

/// An operand LLVM's integer instructions take: a machine integer, or a
/// vector of them, one lane each.
///
/// The pair is why the arithmetic doors are generic at all. A source-level
/// `a + b` lowers through the same opcode table whether sema vectorised the
/// loop around it or not, and writing that table twice is how the two paths
/// come to disagree about which of `sdiv` and `udiv` a division gets.
pub trait IntOperand<'ctx>: Wraps<'ctx, Llvm: IntMathValue<'ctx>> + Into<Value<'ctx>> {
    /// The representation an operand of this kind has: [`IntRepr`] for a
    /// machine integer, [`VectorRepr`] for lanes of them.
    ///
    /// What a width cast names as its destination. Without it the destination
    /// would be a [`Repr`], and `zext` on lanes could be handed a scalar type —
    /// which LLVM refuses at assembly time, several frames from the caller that
    /// wrote it.
    type Repr: Wraps<'ctx, Llvm = <Self::Llvm as IntMathValue<'ctx>>::BaseType> + Copy;
}

/// The same for the floating-point instructions: a float, or lanes of them.
pub trait FloatOperand<'ctx>: Wraps<'ctx, Llvm: FloatMathValue<'ctx>> + Into<Value<'ctx>> {}

impl<'ctx> IntOperand<'ctx> for Int<'ctx> {
    type Repr = IntRepr<'ctx>;
}

impl<'ctx> IntOperand<'ctx> for Vector<'ctx> {
    type Repr = VectorRepr<'ctx>;
}
impl<'ctx> FloatOperand<'ctx> for Float<'ctx> {}
impl<'ctx> FloatOperand<'ctx> for Vector<'ctx> {}

/// Wire one kind into the vocabulary: the crossing to LLVM, the widening into
/// [`Value`], and the narrowing back.
macro_rules! value_kind {
    ($($name:ident wrapping $inner:ident, narrowed by $as:ident),* $(,)?) => {$(
        impl<'ctx> Wraps<'ctx> for $name<'ctx> {
            type Llvm = $inner<'ctx>;

            fn wrap(value: $inner<'ctx>) -> Self {
                Self(value)
            }

            fn llvm(self) -> $inner<'ctx> {
                self.0
            }
        }

        impl<'ctx> From<$name<'ctx>> for Value<'ctx> {
            fn from(v: $name<'ctx>) -> Self {
                Value(v.0.into())
            }
        }

        impl sealed::Sealed for $name<'_> {}

        impl<'ctx> FromValue<'ctx> for $name<'ctx> {
            fn from_value(value: Value<'ctx>) -> Option<Self> {
                match value.0 {
                    BasicValueEnum::$inner(v) => Some($name(v)),
                    _ => None,
                }
            }
        }

        impl<'ctx> Value<'ctx> {
            #[doc = concat!("This value as a `", stringify!($name), "`, when it is one.")]
            #[must_use]
            pub fn $as(self) -> Option<$name<'ctx>> {
                <$name as FromValue>::from_value(self)
            }
        }

        impl<'ctx> $name<'ctx> {
            /// The instruction that produced this, or `None` when none did.
            /// See [`Value::instruction`].
            #[must_use]
            pub fn instruction(self) -> Option<Instruction<'ctx>> {
                Value::from(self).instruction()
            }
        }
    )*};
}

value_kind! {
    Int wrapping IntValue, narrowed by as_int,
    Pointer wrapping PointerValue, narrowed by as_pointer,
    Float wrapping FloatValue, narrowed by as_float,
    Vector wrapping VectorValue, narrowed by as_vector,
    Struct wrapping StructValue, narrowed by as_struct,
    Array wrapping ArrayValue, narrowed by as_array,
}

impl sealed::Sealed for Value<'_> {}

impl<'ctx> Wraps<'ctx> for Value<'ctx> {
    type Llvm = BasicValueEnum<'ctx>;

    fn wrap(value: BasicValueEnum<'ctx>) -> Self {
        Self(value)
    }

    fn llvm(self) -> BasicValueEnum<'ctx> {
        self.0
    }
}

// A caller holding an un-narrowed value asks for it back as itself; the door
// that is generic over the kind has to accept that case, or every site holding
// a `Value` would need a second spelling.
impl<'ctx> FromValue<'ctx> for Value<'ctx> {
    fn from_value(value: Value<'ctx>) -> Option<Self> {
        Some(value)
    }
}

impl<'ctx> Value<'ctx> {
    /// The machine representation this value has.
    #[must_use]
    pub fn repr(self) -> Repr<'ctx> {
        Repr::wrap(self.0.get_type())
    }

    /// The instruction that produced this value, or `None` when none did — a
    /// constant, a parameter, a global.
    ///
    /// The question every annotation asks first: an alignment, a `!range`, a
    /// fast-math flag live on the instruction and never on the value.
    #[must_use]
    pub fn instruction(self) -> Option<Instruction<'ctx>> {
        super::instruction_of(self)
    }

    /// The `load` that produced this value, when one did.
    ///
    /// What `!nonnull`, `!range` and `!dereferenceable` are each stamped on:
    /// the fact is about the memory that was read, so a value no load produced
    /// carries nothing. Answering the whole question here is what keeps the
    /// opcode out of the back end — a site asking it itself would name LLVM's
    /// enum to compare against one member of it.
    #[must_use]
    pub fn defining_load(self) -> Option<Instruction<'ctx>> {
        self.instruction()
            .filter(|i| i.llvm().get_opcode() == InstructionOpcode::Load)
    }
}

impl<'ctx> Int<'ctx> {
    /// How wide this integer is.
    #[must_use]
    pub fn bits(self) -> u32 {
        self.0.get_type().get_bit_width()
    }

    /// The machine representation this integer has, width included.
    #[must_use]
    pub fn repr(self) -> IntRepr<'ctx> {
        IntRepr::wrap(self.0.get_type())
    }

    /// `true` when this integer is known at build time.
    ///
    /// The question a fold asks before it folds. Distinct from
    /// [`Self::zero_extended`], which also answers the *value* and so cannot
    /// be asked of a constant wider than 64 bits.
    #[must_use]
    pub fn is_const(self) -> bool {
        self.0.is_const()
    }

    /// This constant as LLVM's `u64`, high bits zero-filled — `None` when it
    /// is not a constant.
    ///
    /// The two readings are two doors rather than one with a flag, because a
    /// caller asking for a tag, a mask or a length knows which one it wrote,
    /// and a flag is the place that knowledge gets lost.
    #[must_use]
    pub fn zero_extended(self) -> Option<u64> {
        self.0.get_zero_extended_constant()
    }

    /// This constant as LLVM's `i64`, high bits sign-filled. See
    /// [`Self::zero_extended`].
    #[must_use]
    pub fn sign_extended(self) -> Option<i64> {
        self.0.get_sign_extended_constant()
    }

    /// The wider integer this one was truncated from, when it was.
    ///
    /// The shape a boolean peephole looks for: `trunc i8 %b to i1` marks a
    /// value that was a byte-wide boolean, and rewriting the byte beats
    /// widening the bit back. Asked here rather than at the site, because the
    /// site would name LLVM's opcode enum to compare against one member.
    #[must_use]
    pub fn defining_truncation(self) -> Option<Int<'ctx>> {
        let inst = self.0.as_instruction()?;
        if inst.get_opcode() != InstructionOpcode::Trunc {
            return None;
        }
        let operand = super::operand_value(inst.get_operand(0)?)?;
        match operand {
            BasicValueEnum::IntValue(v) => Some(Int(v)),
            _ => None,
        }
    }
}

impl<'ctx> Float<'ctx> {
    /// `true` when this value is known at build time. See
    /// [`Int::is_const`].
    #[must_use]
    pub fn is_const(self) -> bool {
        self.0.is_const()
    }

    /// The machine representation this float has, width included.
    #[must_use]
    pub fn repr(self) -> FloatRepr<'ctx> {
        FloatRepr::wrap(self.0.get_type())
    }

    /// This constant's value, or `None` when it is not a constant.
    ///
    /// LLVM also reports whether reading the constant back as an `f64` lost
    /// precision; that is discarded here, because every caller asks this to
    /// compare against a value it wrote (a zero divisor, a one) and a
    /// comparison that a lossy read could change is one no caller makes.
    #[must_use]
    pub fn constant(self) -> Option<f64> {
        self.0.get_constant().map(|(v, _lossy)| v)
    }
}

impl<'ctx> Pointer<'ctx> {
    /// `true` when this is the constant null address.
    ///
    /// A question about the value, not an emitted compare: what
    /// [`FnBuilder::is_null`](super::FnBuilder::is_null) answers is a runtime
    /// predicate, and this is whether the address is known null at build time.
    #[must_use]
    pub fn is_const_null(self) -> bool {
        self.0.is_null()
    }
}

impl<'ctx> Struct<'ctx> {
    /// The machine representation this aggregate has, field list included.
    #[must_use]
    pub fn repr(self) -> StructRepr<'ctx> {
        StructRepr::wrap(self.0.get_type())
    }

    /// `true` when every field is known at build time. See [`Int::is_const`].
    #[must_use]
    pub fn is_const(self) -> bool {
        self.0.is_const()
    }
}

impl<'ctx> Vector<'ctx> {
    /// The machine representation this bundle has, lane count included.
    #[must_use]
    pub fn repr(self) -> VectorRepr<'ctx> {
        VectorRepr::wrap(self.0.get_type())
    }
}

impl<'ctx> From<Cond<'ctx>> for Value<'ctx> {
    fn from(c: Cond<'ctx>) -> Self {
        Value(c.as_int().0.into())
    }
}

impl<'ctx> From<Cond<'ctx>> for Int<'ctx> {
    fn from(c: Cond<'ctx>) -> Self {
        c.as_int()
    }
}

/// A test fabricates its own inputs with LLVM, which is the one adoption that
/// is not an emission and still legitimate: the test *is* the producer. Under
/// `cfg(test)` so a production site cannot reach it, which would put back the
/// laundering the vocabulary exists to stop.
#[cfg(test)]
mod adopt_for_tests {
    use inkwell::values::{
        ArrayValue, BasicValueEnum, FloatValue, IntValue, PointerValue, StructValue, VectorValue,
    };

    use super::{Array, Float, Int, Pointer, Struct, Value, Vector};

    macro_rules! adopt {
        ($($name:ident from $inner:ident),* $(,)?) => {$(
            impl<'ctx> From<$inner<'ctx>> for $name<'ctx> {
                fn from(v: $inner<'ctx>) -> Self {
                    Self(v)
                }
            }
        )*};
    }

    adopt! {
        Value from BasicValueEnum,
        Int from IntValue,
        Pointer from PointerValue,
        Float from FloatValue,
        Vector from VectorValue,
        Struct from StructValue,
        Array from ArrayValue,
    }

    macro_rules! adopt_into_value {
        ($($inner:ident),* $(,)?) => {$(
            impl<'ctx> From<$inner<'ctx>> for Value<'ctx> {
                fn from(v: $inner<'ctx>) -> Self {
                    Value(v.into())
                }
            }
        )*};
    }

    adopt_into_value!(
        IntValue,
        PointerValue,
        FloatValue,
        VectorValue,
        StructValue,
        ArrayValue
    );
}
