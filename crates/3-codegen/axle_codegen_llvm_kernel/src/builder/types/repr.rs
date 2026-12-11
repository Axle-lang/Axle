//! The machine representation a value has — LLVM's types, under names that do
//! not collide with the front end's.
//!
//! [`Repr`] rather than `Type` because a lowering signature routinely holds
//! both a source type and its machine shape, and two things called `Type` in
//! one line answer nothing. Here the pair reads `fn map(&self, ty: &SourceType)
//! -> IrResult<Repr<'ctx>>`, which says which side is which.
//!
//! # One name per kind LLVM narrows to
//!
//! The table is closed and complete on purpose: a hole in it is the place the
//! next caller reaches around by open-coding the `match` these exist to hold —
//! the argument [`expect_ptr_type`](crate::downcast::expect_ptr_type) already
//! makes about the door with no call site.
//!
//! # A width comes from a fact, never from a spelling
//!
//! Every constructor here and in [`type_family`](super::type_family) takes the
//! width as a value — an [`IntBits`], a [`FloatBits`] — and none takes a
//! number. That is the difference between the two that can be checked:
//! `int(IntBits::B64)` cannot name a width no target has, and a site that means
//! "the ABI's counter width" passes the [`IntKind`] the ABI states rather than
//! re-typing `64`.
//!
//! What a caller then *asks* of a representation, and the constants each kind
//! mints, live in [`repr_kinds`](super::repr_kinds).

use inkwell::context::Context;
use inkwell::types::{
    ArrayType, BasicType, BasicTypeEnum, FloatType, FunctionType, IntType, PointerType, StructType,
    VectorType,
};
use inkwell::AddressSpace;

use axle_common::{IntBits, IntKind};

use crate::builder::sealed;
use crate::builder::sealed::Wraps;

/// The machine representation of a value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct Repr<'ctx> {
    pub(in crate::builder) llvm: BasicTypeEnum<'ctx>,
}

/// An integer representation, carrying its width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct IntRepr<'ctx> {
    pub(in crate::builder) llvm: IntType<'ctx>,
}

/// A register aggregate's representation, carrying its field list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct StructRepr<'ctx> {
    pub(in crate::builder) llvm: StructType<'ctx>,
}

/// A floating-point representation, carrying its width.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct FloatRepr<'ctx> {
    pub(in crate::builder) llvm: FloatType<'ctx>,
}

/// The representation of an address.
///
/// One per context since opaque pointers: it carries the address space and
/// nothing about the pointee.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct PointerRepr<'ctx> {
    pub(in crate::builder) llvm: PointerType<'ctx>,
}

/// A fixed run's representation, carrying its element type and length.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct ArrayRepr<'ctx> {
    pub(in crate::builder) llvm: ArrayType<'ctx>,
}

/// A lane bundle's representation, carrying its element type and lane count.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct VectorRepr<'ctx> {
    pub(in crate::builder) llvm: VectorType<'ctx>,
}

macro_rules! repr_kind {
    ($($name:ident wrapping $inner:ident, narrowed by $as:ident),* $(,)?) => {$(
        impl<'ctx> Wraps<'ctx> for $name<'ctx> {
            type Llvm = $inner<'ctx>;

            fn wrap(ty: $inner<'ctx>) -> Self {
                Self { llvm: ty }
            }

            fn llvm(self) -> $inner<'ctx> {
                self.llvm
            }
        }

        impl<'ctx> From<$name<'ctx>> for Repr<'ctx> {
            fn from(t: $name<'ctx>) -> Self {
                Repr { llvm: t.llvm.into() }
            }
        }

        impl sealed::Sealed for $name<'_> {}

        impl std::fmt::Display for $name<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(use_site_spelling(&self.llvm.to_string()))
            }
        }

        impl<'ctx> Repr<'ctx> {
            #[doc = concat!("This representation as a `", stringify!($name), "`, when it is one.")]
            #[must_use]
            pub fn $as(self) -> Option<$name<'ctx>> {
                match self.llvm {
                    BasicTypeEnum::$inner(t) => Some($name { llvm: t }),
                    _ => None,
                }
            }
        }
    )*};
}

repr_kind! {
    IntRepr wrapping IntType, narrowed by as_int,
    StructRepr wrapping StructType, narrowed by as_struct,
    FloatRepr wrapping FloatType, narrowed by as_float,
    PointerRepr wrapping PointerType, narrowed by as_pointer,
    ArrayRepr wrapping ArrayType, narrowed by as_array,
    VectorRepr wrapping VectorType, narrowed by as_vector,
}

impl sealed::Sealed for Repr<'_> {}

impl<'ctx> Wraps<'ctx> for Repr<'ctx> {
    type Llvm = BasicTypeEnum<'ctx>;

    fn wrap(ty: BasicTypeEnum<'ctx>) -> Self {
        Self { llvm: ty }
    }

    fn llvm(self) -> BasicTypeEnum<'ctx> {
        self.llvm
    }
}

/// LLVM's rendering of a type, cut down to what a use site spells.
///
/// The rendering quotes the text, and gives a named struct as its whole
/// definition (`%Point = type { i64 }`): a message reading `expected "i64"`
/// puts quotes where the reader expects a type, and one carrying a definition
/// buries the name it meant to give.
pub(in crate::builder) fn use_site_spelling(rendered: &str) -> &str {
    let unquoted = rendered.trim_matches('"');
    match unquoted.split_once(NAMED_STRUCT_DEFINITION) {
        Some((name, _body)) => name,
        None => unquoted,
    }
}

/// What separates a named struct's name from its body in LLVM's rendering.
const NAMED_STRUCT_DEFINITION: &str = " = type ";

/// A representation as it reads in the IR — `i64`, `ptr`, `%Point`.
///
/// What a diagnostic naming a type has to print: the token the reader will see
/// in the module, not this crate's spelling of it.
impl std::fmt::Display for Repr<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(use_site_spelling(&self.llvm.to_string()))
    }
}

/// A signature as it reads in the IR — `i64 (ptr, i32)`. See [`Repr`]'s.
impl std::fmt::Display for FnRepr<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(use_site_spelling(&self.llvm.to_string()))
    }
}

/// The width a floating-point value has.
///
/// The counterpart of [`IntBits`] for the two widths a target computes in.
/// Enumerated for the same reason: a width no target has cannot be named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FloatBits {
    /// 32-bit — single precision.
    B32,
    /// 64-bit — double precision.
    B64,
}

impl FloatBits {
    /// The width as a bit count — what an intrinsic's name spells.
    #[must_use]
    pub const fn bits(self) -> u32 {
        match self {
            FloatBits::B32 => 32,
            FloatBits::B64 => 64,
        }
    }
}

/// Whether a struct's fields sit at their natural alignment or end to end.
///
/// Named rather than the positional `bool` LLVM takes, because the two differ
/// by whether the layout has holes — which is the question a caller reading
/// the line has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packing {
    /// Fields at their natural alignment, with padding where the ABI wants it.
    Padded,
    /// Fields end to end, no padding.
    Packed,
}

/// The integer representation of `bits`.
///
/// Free as well as carried because two carriers need the same answer — a
/// lowerer holding a [`FnBuilder`](crate::builder::FnBuilder), and the metadata writer
/// holding only a context — and two matches over [`IntBits`] would be two
/// places for a width to be wrong.
pub(in crate::builder) fn int_type(ctx: &Context, bits: IntBits) -> IntRepr<'_> {
    IntRepr {
        llvm: match bits {
            IntBits::B8 => ctx.i8_type(),
            IntBits::B16 => ctx.i16_type(),
            IntBits::B32 => ctx.i32_type(),
            IntBits::B64 => ctx.i64_type(),
        },
    }
}

/// The integer representation `kind` lowers to.
///
/// Width only: LLVM integers carry no signedness, which lives on the
/// *instructions* (`sdiv`/`udiv`, `sext`/`zext`) rather than on the type.
pub(crate) fn int_type_of(ctx: &Context, kind: IntKind) -> IntRepr<'_> {
    int_type(ctx, kind.width())
}

/// The address representation (`ptr` in textual IR).
///
/// One spelling means the address space is chosen once — an open-coded
/// `ptr_type(AddressSpace::default())` is a site to find again the day a
/// target's default is not zero.
pub(in crate::builder) fn pointer_type(ctx: &Context) -> PointerRepr<'_> {
    PointerRepr {
        llvm: ctx.ptr_type(AddressSpace::default()),
    }
}

/// The signature of a function: what it takes, and what it answers.
///
/// Apart from [`Repr`] because it is not one — no value has a function type,
/// and nothing can be stored at one. It is what a declaration is made from and
/// what a call is checked against, which is the whole of its use here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(transparent)]
pub struct FnRepr<'ctx> {
    pub(in crate::builder) llvm: FunctionType<'ctx>,
}

impl<'ctx> Wraps<'ctx> for FnRepr<'ctx> {
    type Llvm = FunctionType<'ctx>;

    fn wrap(ty: FunctionType<'ctx>) -> Self {
        Self { llvm: ty }
    }

    fn llvm(self) -> FunctionType<'ctx> {
        self.llvm
    }
}

impl sealed::Sealed for FnRepr<'_> {}

impl<'ctx> Repr<'ctx> {
    /// `true` when a value of this representation has a statically known
    /// size.
    ///
    /// False for an opaque struct — one declared and never defined — which is
    /// the shape a layout query may not be asked about. [`StructRepr`] answers
    /// the same question directly, since that is the only kind that can say
    /// no.
    ///
    /// The two questions are separate doors because they have separate answers:
    /// this one is about the type, and
    /// [`FnBuilder::type_size_i64`](crate::builder::FnBuilder::type_size_i64) is about
    /// the number of bytes the datalayout in force gives it.
    #[must_use]
    pub fn is_sized(self) -> bool {
        self.llvm.size_of().is_some()
    }
}

impl<'ctx> FnRepr<'ctx> {
    /// What it declares its parameters to be, in order.
    ///
    /// A metadata parameter is skipped rather than reported: LLVM admits one
    /// at a call and no representation stands for it, so there is nothing to
    /// answer with. Nothing in this language declares one.
    #[must_use]
    pub fn params(self) -> Vec<Repr<'ctx>> {
        self.llvm
            .get_param_types()
            .into_iter()
            .filter_map(|p| BasicTypeEnum::try_from(p).ok())
            .map(Repr::wrap)
            .collect()
    }

    /// What this signature answers, or `None` when it answers nothing —
    /// LLVM's `void`, which is not a representation a value can have.
    #[must_use]
    pub fn returns(self) -> Option<Repr<'ctx>> {
        self.llvm.get_return_type().map(Repr::wrap)
    }

    /// How many parameters it declares.
    #[must_use]
    pub fn param_count(self) -> u32 {
        self.llvm.count_param_types()
    }
}

/// See [`crate::builder::values::value`]'s test adoption — the same, for the representations a
/// test names directly.
#[cfg(test)]
mod adopt_for_tests {
    use inkwell::types::{
        ArrayType, BasicTypeEnum, FloatType, IntType, PointerType, StructType, VectorType,
    };

    use super::{ArrayRepr, FloatRepr, IntRepr, PointerRepr, Repr, StructRepr, VectorRepr};

    macro_rules! adopt {
        ($($name:ident from $inner:ident),* $(,)?) => {$(
            impl<'ctx> From<$inner<'ctx>> for $name<'ctx> {
                fn from(t: $inner<'ctx>) -> Self {
                    Self { llvm: t }
                }
            }

            impl<'ctx> From<$inner<'ctx>> for Repr<'ctx> {
                fn from(t: $inner<'ctx>) -> Self {
                    Repr { llvm: t.into() }
                }
            }
        )*};
    }

    adopt! {
        IntRepr from IntType,
        StructRepr from StructType,
        FloatRepr from FloatType,
        PointerRepr from PointerType,
        ArrayRepr from ArrayType,
        VectorRepr from VectorType,
    }

    impl<'ctx> From<BasicTypeEnum<'ctx>> for Repr<'ctx> {
        fn from(t: BasicTypeEnum<'ctx>) -> Self {
            Repr { llvm: t }
        }
    }
}
