//! [`Types`] — every representation one LLVM context can name, and nothing else
//! that context has.
//!
//! A back end that maps its own types to machine ones needs the whole family
//! and no builder: the mapping is a property of the context, and is settled
//! long before there is a function to emit into. Holding a context directly is
//! what that used to mean, and it handed the holder every door LLVM has — which
//! is the reach this vocabulary exists to close.
//!
//! [`FnBuilder`](super::FnBuilder)'s type doors are one line over this family
//! each, so a lowerer holding a carrier and a mapper holding only [`Types`]
//! cannot name two different widths for one kind.

use std::num::NonZeroU32;

use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::BasicValueEnum;

use axle_common::{IntBits, IntKind};

use super::repr::{int_type, int_type_of, pointer_type};
use super::sealed::Wraps;
use super::{
    Array, FloatBits, FloatRepr, FnBuilder, IntRepr, Packing, PointerRepr, Repr, Struct,
    StructRepr, Value, VectorRepr,
};

/// The types of one LLVM context, under this vocabulary's names.
///
/// A back end that maps its own types to machine ones needs the whole family
/// and no builder: the mapping is a property of the context, and is settled
/// long before there is a function to emit into. Holding a context directly is
/// what that used to mean, and it handed the holder every door LLVM has —
/// which is the reach this vocabulary exists to close. `Types` is that reach,
/// narrowed to the constructors.
///
/// [`FnBuilder`] answers the same family through [`FnBuilder::types`], so a
/// lowerer with a carrier and a mapper without one cannot name two different
/// widths for one kind.
#[derive(Clone, Copy)]
pub struct Types<'ctx> {
    ctx: &'ctx Context,
}

impl<'ctx> Types<'ctx> {
    /// The family living in `ctx`.
    #[must_use]
    pub(crate) fn of(ctx: &'ctx Context) -> Self {
        Self { ctx }
    }

    /// The context itself, for the kernel's own use.
    ///
    /// Crate-private, and that is the whole point of the carrier: what a back
    /// end gets is the family below, and what needs LLVM's own surface — a
    /// `void` return, which is not a representation any value has — stays in
    /// here.
    pub(crate) fn context(&self) -> &'ctx Context {
        self.ctx
    }

    /// The integer representation of `bits`. See [`int_type`].
    #[must_use]
    pub fn int(&self, bits: IntBits) -> IntRepr<'ctx> {
        int_type(self.ctx, bits)
    }

    /// The integer representation `kind` lowers to. See [`int_type_of`].
    #[must_use]
    pub fn int_of(&self, kind: IntKind) -> IntRepr<'ctx> {
        int_type_of(self.ctx, kind)
    }

    /// The `i1` representation — what a predicate is, and what a `bool` local
    /// holds.
    #[must_use]
    pub fn bool(&self) -> IntRepr<'ctx> {
        IntRepr(self.ctx.bool_type())
    }

    /// An integer of exactly `bits`, for the one shape a target width cannot
    /// name: the `i<lanes>` a lane mask bitcasts to, whose width is a lane
    /// count rather than a machine word.
    ///
    /// `None` for a width LLVM will not build — zero, or past its ceiling.
    #[must_use]
    pub fn int_of_width(&self, bits: u32) -> Option<IntRepr<'ctx>> {
        NonZeroU32::new(bits)
            .and_then(|b| self.ctx.custom_width_int_type(b).ok())
            .map(IntRepr)
    }

    /// The address representation. See [`pointer_type`].
    #[must_use]
    pub fn pointer(&self) -> PointerRepr<'ctx> {
        pointer_type(self.ctx)
    }

    /// The floating-point representation of `bits`.
    #[must_use]
    pub fn float(&self, bits: FloatBits) -> FloatRepr<'ctx> {
        FloatRepr(match bits {
            FloatBits::B32 => self.ctx.f32_type(),
            FloatBits::B64 => self.ctx.f64_type(),
        })
    }

    /// `bytes` as a constant run of `i8`, with a trailing NUL when
    /// `nul_terminated` — what a C string literal is before it is interned.
    #[must_use]
    pub fn const_bytes(&self, bytes: &[u8], nul_terminated: bool) -> Array<'ctx> {
        Array::wrap(self.ctx.const_string(bytes, nul_terminated))
    }

    /// An anonymous constant aggregate holding `fields`.
    ///
    /// The type comes from the values, the way a call's parameter types come
    /// from its arguments: an aggregate whose fields are constants has exactly
    /// one shape, and stating it beside them is the restatement that drifts.
    #[must_use]
    pub fn const_struct(&self, fields: &[Value<'ctx>], packing: Packing) -> Struct<'ctx> {
        let fields: Vec<BasicValueEnum<'ctx>> = fields.iter().map(|f| f.llvm()).collect();
        Struct::wrap(self.ctx.const_struct(&fields, packing == Packing::Packed))
    }

    /// `values` as one constant run of `element`, or `None` when any of them is
    /// not a constant of that kind.
    ///
    /// The kind test is here rather than at the call site because LLVM hangs
    /// `const_array` off the *element* type: folding a literal means recovering
    /// the element kind and narrowing every value to it, which is a match over
    /// LLVM's enum and the one thing a back end has no way to write. Refusing is
    /// always safe — the caller that gets `None` builds the run in memory, the
    /// fold being an optimisation rather than a correctness gate.
    #[must_use]
    pub fn const_array(&self, element: Repr<'ctx>, values: &[Value<'ctx>]) -> Option<Array<'ctx>> {
        crate::builder::consts::const_array_of(element, values)
    }

    /// An anonymous register aggregate of `fields`.
    #[must_use]
    pub fn struct_of(&self, fields: &[Repr<'ctx>], packing: Packing) -> StructRepr<'ctx> {
        let fields: Vec<BasicTypeEnum<'ctx>> = fields.iter().map(|f| f.0).collect();
        StructRepr(self.ctx.struct_type(&fields, packing == Packing::Packed))
    }

    /// A named register aggregate, its fields not yet stated.
    ///
    /// The two-step definition LLVM needs for a type that refers to itself:
    /// name it, then state its fields once the name resolves.
    #[must_use]
    pub fn named_struct(&self, name: &str) -> StructRepr<'ctx> {
        StructRepr(self.ctx.opaque_struct_type(name))
    }

    /// `lanes` values of `element`, computed together — `None` when
    /// `element` is an aggregate, which has no vector form.
    #[must_use]
    pub fn vector(&self, element: impl Into<Repr<'ctx>>, lanes: u32) -> Option<VectorRepr<'ctx>> {
        let lanes_of = match element.into().0 {
            BasicTypeEnum::IntType(t) => t.vec_type(lanes),
            BasicTypeEnum::FloatType(t) => t.vec_type(lanes),
            BasicTypeEnum::PointerType(t) => t.vec_type(lanes),
            // An aggregate is not a lane: LLVM has no vector of them, so the
            // refusal is the type system's rather than a check of ours.
            BasicTypeEnum::ArrayType(_)
            | BasicTypeEnum::StructType(_)
            | BasicTypeEnum::VectorType(_)
            | BasicTypeEnum::ScalableVectorType(_) => return None,
        };
        Some(VectorRepr(lanes_of))
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// The types of the context this builder emits into.
    ///
    /// Every type door below is one line over it, so a lowerer holding a
    /// carrier and a mapper holding only [`Types`] read the same table.
    #[must_use]
    pub fn types(&self) -> Types<'ctx> {
        Types::of(self.ctx)
    }

    /// The integer representation of `bits`. See [`int_type`].
    pub fn int_type(&self, bits: IntBits) -> IntRepr<'ctx> {
        self.types().int(bits)
    }

    /// The integer representation `kind` lowers to. See [`int_type_of`].
    pub fn int_type_of(&self, kind: IntKind) -> IntRepr<'ctx> {
        self.types().int_of(kind)
    }

    /// The `i1` representation — what a predicate is, and what a `bool` local
    /// holds.
    pub fn bool_type(&self) -> IntRepr<'ctx> {
        self.types().bool()
    }

    /// The address representation. See [`pointer_type`].
    pub fn pointer_type(&self) -> PointerRepr<'ctx> {
        self.types().pointer()
    }

    /// The floating-point representation of `bits`.
    pub fn float_type(&self, bits: FloatBits) -> FloatRepr<'ctx> {
        self.types().float(bits)
    }

    /// An anonymous register aggregate of `fields`.
    pub fn struct_type(&self, fields: &[Repr<'ctx>], packing: Packing) -> StructRepr<'ctx> {
        self.types().struct_of(fields, packing)
    }

    /// A named register aggregate, its fields not yet stated. See
    /// [`Types::named_struct`].
    pub fn named_struct_type(&self, name: &str) -> StructRepr<'ctx> {
        self.types().named_struct(name)
    }

    /// `lanes` values of `element`. See [`Types::vector`].
    pub fn vector_type(
        &self,
        element: impl Into<Repr<'ctx>>,
        lanes: u32,
    ) -> Option<VectorRepr<'ctx>> {
        self.types().vector(element, lanes)
    }
}
