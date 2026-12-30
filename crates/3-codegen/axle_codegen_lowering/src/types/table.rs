//! [`HirType`] → LLVM type mapping: the back end's one HIR-to-LLVM type table.
//!
//! A *shape* question (is a bare `User` a parameter carried by pointer, is a
//! `T | null` carried as the tagged pair) is answered by the crate that owns the
//! type and read here; this module only transcribes the verdict into a [`Repr`].
//!
//! `map` is exhaustive over [`HirType`], so an unmapped variant is a compile
//! error.

use std::collections::{HashMap, HashSet};

use axle_common::IntBits;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{nullable, ArraySize, HirType};
use axle_hir_core::verdict::ParamPassing;

use axle_hir::program::HirTypeDef;

use axle_codegen_llvm_kernel::types::{
    array_type_of, FloatBits, Packing, PointerRepr, Repr, StructRepr, Types,
};

use super::callable::AbiParam;
use crate::error::{internal_err, msg, CodegenError};

/// Mapper from [`HirType`] to LLVM [`Repr`], caching named user types
/// (struct/class layouts) by [`TypeId`].
pub(crate) struct HirTypeMapper<'ctx> {
    pub(crate) types: Types<'ctx>,
    user_types: HashMap<TypeId, StructRepr<'ctx>>,
    /// Stdlib handle classes sema synthesised. Their LLVM representation is `i64`
    /// (the raw pointer to a value the native side owns, see
    /// [`Self::wraps_handle_class`]), not a struct pointer.
    stdlib_handle_classes: HashSet<TypeId>,
    /// Ids whose [`HirTypeDef::param_abi_is_pointer`] holds: a class, an
    /// exception or a trait. Such a value is a reference handled by the address
    /// of its storage everywhere (receivers, args, GEPs), so in *parameter*
    /// position a bare `User(id)` lowers to an opaque pointer, never the struct
    /// by value. Records keep their by-value ABI. The verdict is stated in the
    /// crate that owns the type; only its answer lives here, since `map` has no
    /// program in reach.
    param_abi_pointer_ids: HashSet<TypeId>,
    /// `User` ids a `T | null` carries as the tagged `{ present, value }` pair.
    /// Raw `u32` because that is the set `HirProgram::tagged_nullable_user_ids`
    /// builds for `axle_hir_core::ty::nullable::is_tagged`.
    tagged_nullable_user_ids: HashSet<TypeId>,
    /// Ids whose `HirTypeDef` is a `Trait`: a reference type with no layout of
    /// its own, whose value is a plain pointer to the concrete object
    /// (RTTI-backed dispatch, no fat pointer). A bare `User(trait)` is therefore
    /// a pointer *everywhere*, unlike `param_abi_pointer_ids`, where a class is a
    /// pointer only at the call boundary and has a registered struct.
    trait_type_ids: HashSet<TypeId>,
}

impl<'ctx> HirTypeMapper<'ctx> {
    pub(crate) fn new(types: Types<'ctx>) -> Self {
        Self {
            types,
            user_types: HashMap::new(),
            stdlib_handle_classes: HashSet::new(),
            param_abi_pointer_ids: HashSet::new(),
            tagged_nullable_user_ids: HashSet::new(),
            trait_type_ids: HashSet::new(),
        }
    }

    /// Seeds the ids whose definition [`HirTypeDef::param_abi_is_pointer`]
    /// answers true. Called from `ProgramCodegen::new` before any signature
    /// lowering so [`Self::is_pointer_abi_param`] can route the parameter.
    pub(crate) fn set_param_abi_pointer_types(&mut self, types: &[(TypeId, HirTypeDef)]) {
        self.param_abi_pointer_ids = types
            .iter()
            .filter_map(|(id, def)| def.param_abi_is_pointer().then_some(*id))
            .collect();
    }

    /// Seeds the ids naming a trait, which [`Self::user_value_type`] lowers to a
    /// pointer. A question about the type's own layout, kept apart from the
    /// parameter-ABI set. Called from `ProgramCodegen::new`, beside the other id
    /// sets.
    pub(crate) fn set_trait_types(&mut self, types: &[(TypeId, HirTypeDef)]) {
        self.trait_type_ids = types
            .iter()
            .filter_map(|(id, def)| matches!(def, HirTypeDef::Trait { .. }).then_some(*id))
            .collect();
    }

    /// Whether `ty` is a bare `User(id)` whose ABI shape is a pointer (a
    /// non-handle reference type). Handle classes lower to `i64` and are
    /// excluded.
    fn is_pointer_abi_param(&self, ty: &HirType) -> bool {
        matches!(
            ty,
            HirType::User(id)
                if self.param_abi_pointer_ids.contains(id)
                    && !self.stdlib_handle_classes.contains(id)
        )
    }

    /// Seeds the stdlib-handle set from the HIR, before any type lowering.
    pub(crate) fn set_stdlib_handle_classes(&mut self, ids: &HashSet<TypeId>) {
        self.stdlib_handle_classes = ids.clone();
    }

    /// Seeds the tagged-nullable answer set, beside the other id sets and before
    /// any type lowering.
    pub(crate) fn set_tagged_nullable_user_ids(&mut self, ids: HashSet<TypeId>) {
        self.tagged_nullable_user_ids = ids;
    }

    /// Whether `T | null` over `inner` takes the tagged `{ i1 present, T value }`
    /// form, per [`axle_hir_core::ty::nullable::is_tagged`].
    pub(crate) fn nullable_is_tagged(&self, inner: &HirType) -> bool {
        nullable::is_tagged(inner, &self.tagged_nullable_user_ids)
    }

    /// The address representation, for a site with the mapper and no builder; it
    /// reaches the kernel's one definition, as the builder-side spelling does.
    pub(crate) fn pointer_type(&self) -> PointerRepr<'ctx> {
        self.types.pointer()
    }

    /// The LLVM element type of an array slot whose HIR element is `elem`.
    ///
    /// `Bool` widens to `i8` so the `[N x i8]` layout lets the loop vectoriser
    /// emit one `<N x i8>` store / `memcpy` / `memset`; the `<N x i1>` shape is
    /// valid IR it bails on. Read and write sites convert i1 ↔ i8 at the
    /// boundary.
    pub(crate) fn array_elem_storage_type(
        &self,
        elem: &HirType,
    ) -> Result<Repr<'ctx>, CodegenError> {
        if matches!(elem, HirType::Bool) {
            return Ok(self.types.int(IntBits::B8).into());
        }
        self.map(elem)
    }

    /// Maps a HIR type to its LLVM representation. Exhaustive, so a new
    /// `HirType` variant breaks this match; an arm that is a *decision* rather
    /// than a name delegates to a helper below.
    pub(crate) fn map(&self, ty: &HirType) -> Result<Repr<'ctx>, CodegenError> {
        let out: Repr<'ctx> = match ty {
            HirType::Bool => self.types.bool().into(),

            // LLVM integers have no signedness; it selects the instruction
            // (`udiv`/`sdiv`, `zext`/`sext`, `ult`/`slt`), not the type.
            HirType::I8 | HirType::U8 => self.types.int(IntBits::B8).into(),
            HirType::I16 | HirType::U16 => self.types.int(IntBits::B16).into(),
            HirType::I32 | HirType::U32 => self.types.int(IntBits::B32).into(),
            HirType::I64 | HirType::U64 => self.types.int(IntBits::B64).into(),
            HirType::F32 => self.types.float(FloatBits::B32).into(),
            HirType::F64 => self.types.float(FloatBits::B64).into(),
            HirType::Char => self.types.int(IntBits::B32).into(),
            HirType::String => self.pointer_type().into(),

            // A window narrows the values a slot holds, not its width.
            HirType::Bounded { base, .. } => self.map(base)?,

            // `i8` gives `Unit` a size-1 footprint distinct from LLVM's `void`.
            HirType::Unit => self.types.int(IntBits::B8).into(),

            // A handle class is `i64` however it is wrapped (see
            // [`Self::wraps_handle_class`]).
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner)
                if self.wraps_handle_class(inner) =>
            {
                self.types.int(IntBits::B64).into()
            }
            HirType::ArenaRef(inner, _) if self.wraps_handle_class(inner) => {
                self.types.int(IntBits::B64).into()
            }
            HirType::Nullable(inner) if self.nullable_is_tagged(inner) => {
                self.tagged_nullable_type(inner)?
            }

            // Every other pointer-shaped variant is an opaque pointer; a
            // `T | null` over one uses null.
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::ArenaRef(_, _)
            | HirType::Borrow(_)
            | HirType::Nullable(_) => self.pointer_type().into(),

            // `ptr` and `ptr<T>` both collapse to an opaque pointer; the element
            // type is a typing constraint only.
            HirType::Ptr(_) => self.pointer_type().into(),

            HirType::User(id) => self.user_value_type(*id)?,

            // The trait arguments are a typing fact, not a shape.
            HirType::TraitObject { trait_id, .. } => self.user_value_type(*trait_id)?,
            HirType::Array { elem, size } => self.array_type(elem, *size)?,
            HirType::Tuple(fields) => self.tuple_type(fields)?,
            HirType::Vec { elem, lanes, .. } => self.vector_type(elem, *lanes)?,
            HirType::Range(elem) => self.range_type(elem)?,

            // A 64-bit handle minted by `axle_task_spawn` or `axle_coro_create`
            // and consumed by `axle_await`.
            HirType::Future(_) => self.types.int(IntBits::B64).into(),

            // A thin function value is the function's address; a fat one is the
            // `{ code, env }` pair.
            HirType::Function(sig) if sig.abi.is_thin() => self.pointer_type().into(),
            HirType::Function(_) => self.closure_fat_type().into(),

            // A generic *template* body is emitted into the bitcode and never
            // called (only monomorphised copies are); a size-1 placeholder lets
            // it emit.
            HirType::TypeParam(_) => self.types.int(IntBits::B8).into(),

            // Sema stops before handing codegen an `Error` placeholder.
            HirType::Error => return Err(internal_err(msg::HIR_TYPE_ERROR_REACHED_CODEGEN)),
        };
        Ok(out)
    }

    /// Whether `inner` names a stdlib handle class.
    ///
    /// A handle is an `i64` raw pointer, the address of the `Box`ed Rust value
    /// (`axle_stdlib/native/handles.rs`), and must lower to that width through
    /// every wrapper. The stdlib's own HIR wraps `class Path` as
    /// `HeapOwned(User(Path))`, while user code sees it through
    /// `stdlib_class::synthesize`, which skips `class_type_ids` and resolves
    /// `let x : Path` to a bare `User(Path)`. Unwrapping here makes the two
    /// spellings one width; otherwise one side lowers to `ptr` and the other to
    /// `i64`, a return/alloca mismatch that corrupts the stack.
    pub(crate) fn wraps_handle_class(&self, inner: &HirType) -> bool {
        matches!(inner, HirType::User(id) if self.stdlib_handle_classes.contains(id))
    }

    /// `T | null` over a **non-pointer** inner as a tagged `{ i1 present, T }`:
    /// such an inner has no spare null sentinel (`0` is a valid `i32`, a struct
    /// is laid out inline), so the flag carries the presence. `nullable::*`
    /// builds the flag/payload split at flow boundaries.
    fn tagged_nullable_type(&self, inner: &HirType) -> Result<Repr<'ctx>, CodegenError> {
        let payload = self.map(inner)?;
        Ok(self
            .types
            .struct_of(&[self.types.bool().into(), payload], Packing::Padded)
            .into())
    }

    /// What a *value* of a user type lowers to: the registered struct, or the
    /// pointer or `i64` a trait or handle class takes instead. [`Self::user_type`]
    /// is the narrower question (the registered struct) and answers `None` where
    /// this one answers a pointer.
    ///
    /// A handle class skips the struct cache, since every instance is the `i64`
    /// the native FFI expects. A trait's named struct stays opaque, so a value of
    /// it maps to a pointer, not the bodyless struct.
    fn user_value_type(&self, id: TypeId) -> Result<Repr<'ctx>, CodegenError> {
        if self.stdlib_handle_classes.contains(&id) {
            return Ok(self.types.int(IntBits::B64).into());
        }
        if self.trait_type_ids.contains(&id) {
            return Ok(self.pointer_type().into());
        }
        match self.user_types.get(&id) {
            Some(st) => Ok((*st).into()),
            None => Err(internal_err(msg::unresolved_user_type(id))),
        }
    }

    /// `T[N]` as an inline `[N x T]`, `T[]` as an opaque pointer.
    ///
    /// A dynamic array's slot holds the heap buffer's address. `[0 x T]` would
    /// corrupt class layout, the next field colliding with the stored pointer,
    /// and loses nothing since indexing takes the element type at the GEP site.
    fn array_type(&self, elem: &HirType, size: ArraySize) -> Result<Repr<'ctx>, CodegenError> {
        match size {
            ArraySize::Static(n) => {
                let elem_ty = self.array_elem_storage_type(elem)?;
                Ok(array_type_of(elem_ty, n)?.into())
            }
            ArraySize::Dynamic => Ok(self.pointer_type().into()),
        }
    }

    /// A tuple as an unpacked struct of its lowered fields.
    fn tuple_type(&self, fields: &[HirType]) -> Result<Repr<'ctx>, CodegenError> {
        let lowered = fields
            .iter()
            .map(|f| self.map(f))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.types.struct_of(&lowered, Packing::Padded).into())
    }

    /// A SIMD vector of `lanes` lanes of `elem`'s mapping. Only a numeric lane is
    /// accepted: LLVM would build `<N x ptr>` or `<N x i1>`, but Axle's arithmetic, compares and
    /// reductions are defined on numeric lanes alone. Signedness selects the
    /// operation (`umax`/`smax`), not the vector type.
    fn vector_type(&self, elem: &HirType, lanes: u32) -> Result<Repr<'ctx>, CodegenError> {
        if !elem.is_numeric() {
            return Err(internal_err(msg::vec_non_scalar_elem(elem)));
        }
        let lane = self.map(elem)?;
        self.types
            .vector(lane, lanes)
            .map(Repr::from)
            .ok_or_else(|| internal_err(msg::vec_non_scalar_elem(elem)))
    }

    /// `Range<T>` as the value-carrying `{ T start, T end, i1 inclusive }`, which
    /// lets a bare `let r = 0..10;` materialise (see `expr::range_value`).
    fn range_type(&self, elem: &HirType) -> Result<Repr<'ctx>, CodegenError> {
        let elem_ll = self.map(elem)?;
        let bool_ll = self.types.bool().into();
        Ok(self
            .types
            .struct_of(&[elem_ll, elem_ll, bool_ll], Packing::Padded)
            .into())
    }

    /// The LLVM type of a function parameter at the ABI boundary.
    ///
    /// A static `T[N]` is passed as an opaque pointer, not an aggregate: by value
    /// it forces a full `[N x T]` SSA load per call site and a matching store in
    /// the callee, which instruction selection expands element by element, so a
    /// large array would never finish compiling. This also matches the `T[]`
    /// shape.
    pub(crate) fn param_abi_type(&self, param: AbiParam<'_>) -> Result<Repr<'ctx>, CodegenError> {
        let AbiParam { ty, passing } = param;
        // An address, whatever the type: a struct written through is the caller's
        // storage, and a struct only read is a copy made for the call — neither is
        // an aggregate to spread over arguments.
        match passing {
            ParamPassing::ByAddress | ParamPassing::ByReadOnlyAddress => {
                return Ok(self.pointer_type().into());
            }
            ParamPassing::ByValue => {}
        }
        if ty.is_static_array() {
            return Ok(self.pointer_type().into());
        }
        // A class instance travels by its storage's address, matching the call
        // site and the stdlib's pointer receiver; by value would be invalid IR.
        if self.is_pointer_abi_param(ty) {
            return Ok(self.pointer_type().into());
        }
        self.map(ty)
    }

    /// Records the named struct declared for user type `id`.
    pub(crate) fn register_user_type(&mut self, id: TypeId, st: StructRepr<'ctx>) {
        self.user_types.insert(id, st);
    }

    /// The struct registered for `id`, if one was declared.
    pub(crate) fn user_type(&self, id: TypeId) -> Option<StructRepr<'ctx>> {
        self.user_types.get(&id).copied()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ty::TupleShape;

    use axle_codegen_llvm_kernel::calls::CallShape;
    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::types::FailShape;

    #[test]
    fn primitives_have_distinct_llvm_widths() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        assert_eq!(
            m.map(&HirType::I8)
                .unwrap()
                .as_int()
                .expect("an integer type")
                .bits(),
            8
        );
        assert_eq!(
            m.map(&HirType::I64)
                .unwrap()
                .as_int()
                .expect("an integer type")
                .bits(),
            64
        );
    }

    #[test]
    fn bool_is_i1() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        assert_eq!(
            m.map(&HirType::Bool)
                .unwrap()
                .as_int()
                .expect("an integer type")
                .bits(),
            1
        );
    }

    #[test]
    fn unit_function_returns_void() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        let fty = m
            .callable_fn_type(&HirType::Unit, &[], CallShape::Thin, FailShape::None)
            .unwrap();
        assert!(fty.returns().is_none());
    }

    #[test]
    fn i32_function_returns_i32() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        let fty = m
            .callable_fn_type(
                &HirType::I32,
                &[AbiParam::of_function_value(&HirType::I32)],
                CallShape::Thin,
                FailShape::None,
            )
            .unwrap();
        assert!(fty.returns().is_some());
    }

    #[test]
    fn f32x8_lowers_to_8_lane_float_vector() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        let v8f32 = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 8,
        };
        let lowered = m.map(&v8f32).unwrap();
        let vt = lowered.as_vector().expect("a vector type");
        assert_eq!(vt.lanes(), 8);
        assert!(vt.element().as_float().is_some());
        let s = vt.to_string();
        assert!(s.contains("<8 x float>"), "got: {s}");
    }

    #[test]
    fn i32x4_lowers_to_4_lane_i32_vector() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        let v4i32 = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 4,
        };
        let lowered = m.map(&v4i32).unwrap();
        let vt = lowered.as_vector().expect("a vector type");
        assert_eq!(vt.lanes(), 4);
        let elem = vt.element().as_int().expect("an integer type");
        assert_eq!(elem.bits(), 32);
    }

    #[test]
    fn vec_of_string_is_rejected() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        let bad = HirType::Vec {
            elem: Box::new(HirType::String),
            lanes: 4,
        };
        assert!(m.map(&bad).is_err());
    }

    /// A truth value is a lane LLVM could hold as `i1`, but sema only ever
    /// builds numeric lanes, so a bool-lane vector is an internal error.
    #[test]
    fn test_map_vec_of_bool_is_refused_as_a_non_numeric_lane() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        let bad = HirType::Vec {
            elem: Box::new(HirType::Bool),
            lanes: 4,
        };
        assert!(m.map(&bad).is_err());
    }

    /// The LLVM spelling of `ty` through a fresh mapper over `ctx`.
    fn lowered(ctx: &Context, ty: &HirType) -> String {
        HirTypeMapper::new(ctx.types())
            .map(ty)
            .expect("type lowers")
            .to_string()
    }

    /// Signedness picks the instruction, never the type: `u32` and `i32` are one
    /// LLVM width.
    #[test]
    fn test_map_unsigned_and_signed_share_one_llvm_width() {
        let ctx = Context::new();
        assert_eq!(lowered(&ctx, &HirType::U32), "i32");
        assert_eq!(lowered(&ctx, &HirType::I32), "i32");
    }

    #[test]
    fn test_map_char_is_a_32_bit_integer() {
        let ctx = Context::new();
        assert_eq!(lowered(&ctx, &HirType::Char), "i32");
    }

    /// `Unit` is a byte, distinct from LLVM's `void`, so a unit value has a footprint.
    #[test]
    fn test_map_unit_is_a_byte_not_void() {
        let ctx = Context::new();
        assert_eq!(lowered(&ctx, &HirType::Unit), "i8");
    }

    #[test]
    fn test_map_string_is_one_opaque_pointer() {
        let ctx = Context::new();
        assert_eq!(lowered(&ctx, &HirType::String), "ptr");
    }

    #[test]
    fn test_map_float_widths_are_float_and_double() {
        let ctx = Context::new();
        assert_eq!(lowered(&ctx, &HirType::F32), "float");
        assert_eq!(lowered(&ctx, &HirType::F64), "double");
    }

    #[test]
    fn test_map_static_array_is_an_inline_array_of_its_element() {
        let ctx = Context::new();
        let ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        };
        assert_eq!(lowered(&ctx, &ty), "[4 x i32]");
    }

    /// A dynamic array's slot holds the heap buffer's address, not an inline array.
    #[test]
    fn test_map_dynamic_array_is_a_pointer() {
        let ctx = Context::new();
        let ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        assert_eq!(lowered(&ctx, &ty), "ptr");
    }

    /// A `bool` element is stored as a byte so the array has a vectorisable layout,
    /// while a bare `bool` stays `i1`.
    #[test]
    fn test_map_bool_array_element_is_stored_as_a_byte() {
        let ctx = Context::new();
        let ty = HirType::Array {
            elem: Box::new(HirType::Bool),
            size: ArraySize::Static(4),
        };
        assert_eq!(lowered(&ctx, &ty), "[4 x i8]");
        assert_eq!(lowered(&ctx, &HirType::Bool), "i1");
    }

    #[test]
    fn test_map_tuple_keeps_its_field_order() {
        let ctx = Context::new();
        let ty = HirType::Tuple(TupleShape::unlabelled(vec![HirType::I8, HirType::I64]));
        assert_eq!(lowered(&ctx, &ty), "{ i8, i64 }");
    }

    /// A range is its start, its end and an inclusive flag, in that order.
    #[test]
    fn test_map_range_is_start_end_and_inclusive_flag() {
        let ctx = Context::new();
        let ty = HirType::Range(Box::new(HirType::I32));
        assert_eq!(lowered(&ctx, &ty), "{ i32, i32, i1 }");
    }

    /// A `T | null` over a value primitive has no spare sentinel, so the presence
    /// flag travels beside the value.
    #[test]
    fn test_map_nullable_value_primitive_is_a_tagged_pair() {
        let ctx = Context::new();
        let ty = HirType::Nullable(Box::new(HirType::I32));
        assert_eq!(lowered(&ctx, &ty), "{ i1, i32 }");
    }

    /// A `T | null` over a pointer uses the null pointer itself and adds no flag.
    #[test]
    fn test_map_nullable_string_uses_the_null_pointer() {
        let ctx = Context::new();
        let ty = HirType::Nullable(Box::new(HirType::String));
        assert_eq!(lowered(&ctx, &ty), "ptr");
    }

    /// A stdlib handle class is one `i64` however it is wrapped, since the native side
    /// hands back a raw address; a pointer here would mismatch the return slot.
    #[test]
    fn test_map_handle_class_is_i64_through_every_wrapper() {
        let ctx = Context::new();
        let mut mapper = HirTypeMapper::new(ctx.types());
        let mut handles = HashSet::new();
        handles.insert(TypeId::new(3));
        mapper.set_stdlib_handle_classes(&handles);
        let wrapped = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(3))));
        assert_eq!(mapper.map(&wrapped).expect("lowers").to_string(), "i64");
        assert_eq!(
            mapper
                .map(&HirType::User(TypeId::new(3)))
                .expect("lowers")
                .to_string(),
            "i64"
        );
    }

    /// A user type with no registered layout is refused, never given a placeholder
    /// width that would silently mis-size a value.
    #[test]
    fn test_map_unregistered_user_type_is_refused() {
        let ctx = Context::new();
        let mapper = HirTypeMapper::new(ctx.types());
        assert!(mapper.map(&HirType::User(TypeId::new(5))).is_err());
    }

    #[test]
    fn test_map_error_type_is_refused_not_lowered() {
        let ctx = Context::new();
        let mapper = HirTypeMapper::new(ctx.types());
        assert!(mapper.map(&HirType::Error).is_err());
    }

    #[test]
    fn test_map_future_is_a_64_bit_handle() {
        let ctx = Context::new();
        let ty = HirType::Future(Box::new(HirType::I32));
        assert_eq!(lowered(&ctx, &ty), "i64");
    }

    /// Raw and owned pointers are both opaque pointers; the element type is typing only.
    #[test]
    fn test_map_pointer_shaped_types_are_opaque_pointers() {
        let ctx = Context::new();
        let raw = HirType::Ptr(Some(Box::new(HirType::I32)));
        let owned = HirType::HeapOwned(Box::new(HirType::I32));
        assert_eq!(lowered(&ctx, &raw), "ptr");
        assert_eq!(lowered(&ctx, &owned), "ptr");
    }

    /// A by-address parameter is a pointer to the caller's storage whatever its type.
    #[test]
    fn test_param_abi_by_address_is_a_pointer_for_a_scalar() {
        let ctx = Context::new();
        let mapper = HirTypeMapper::new(ctx.types());
        let ty = HirType::I32;
        let param = AbiParam {
            ty: &ty,
            passing: ParamPassing::ByAddress,
        };
        assert_eq!(
            mapper.param_abi_type(param).expect("lowers").to_string(),
            "ptr"
        );
    }

    /// A read-only address is a pointer as well, and the same type by value is the
    /// aggregate: the passing alone picks the slot.
    #[test]
    fn test_param_abi_read_only_address_is_a_pointer_where_by_value_is_the_scalar() {
        let ctx = Context::new();
        let mapper = HirTypeMapper::new(ctx.types());
        let ty = HirType::I32;
        let slot = |passing| {
            let param = AbiParam { ty: &ty, passing };
            mapper.param_abi_type(param).expect("lowers").to_string()
        };
        assert_eq!(slot(ParamPassing::ByReadOnlyAddress), "ptr");
        assert_eq!(slot(ParamPassing::ByValue), "i32");
    }

    /// A static array crosses the ABI as a pointer to its storage, not as an aggregate
    /// copied per call.
    #[test]
    fn test_param_abi_static_array_is_a_pointer() {
        let ctx = Context::new();
        let mapper = HirTypeMapper::new(ctx.types());
        let ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        };
        let param = AbiParam {
            ty: &ty,
            passing: ParamPassing::ByValue,
        };
        assert_eq!(
            mapper.param_abi_type(param).expect("lowers").to_string(),
            "ptr"
        );
    }
}
