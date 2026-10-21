//! [`HirType`] → LLVM type mapping — the back end's one HIR-to-LLVM type
//! table.
//!
//! A *shape* question — is a bare `User` a parameter carried by pointer, is a
//! `T | null` carried as the tagged pair — is answered by the crate that owns
//! the type and read here; this module only transcribes the verdict into a
//! [`Repr`]. `map` is exhaustive over [`HirType`], so an unmapped variant is a
//! compile error rather than a silent default.

use std::collections::{HashMap, HashSet};
use std::vec::Vec;

use axle_common::IntBits;
use axle_hir::{nullable, ArraySize, HirType, HirTypeDef, TypeId};

use axle_codegen_kernel::calls::FnParams;
use axle_codegen_kernel::types::{
    array_type_of, FloatBits, FnRepr, Packing, PointerRepr, Repr, StructRepr, Types,
};

use super::FailShape;
use crate::error::{internal_err, msg, CodegenError};

/// Mapper from [`HirType`] to LLVM [`Repr`]. Caches named
/// user types (struct/class layouts) by `TypeId`.
pub(crate) struct HirTypeMapper<'ctx> {
    pub(in crate::hir_codegen) types: Types<'ctx>,
    /// Cache of declared user types — keyed by the `TypeId.0` value.
    user_types: HashMap<u32, StructRepr<'ctx>>,
    /// TypeIds synthesised by sema as stdlib handle classes. Their
    /// LLVM representation is `i64` (the raw pointer to a value the native
    /// FFI side owns, see [`Self::wraps_handle_class`]) rather than a struct
    /// pointer.
    stdlib_handle_classes: HashSet<u32>,
    /// TypeIds whose `HirTypeDef::param_abi_is_pointer` holds — a class, an
    /// exception or a trait. Such a value is a reference: it lives in an
    /// alloca and is handled by the address of that storage everywhere
    /// (method receivers, args, GEPs run on `ptr`), so in *parameter*
    /// position a bare `User(id)` lowers to an opaque pointer — never the
    /// struct by value. Records (`HirTypeDef::Struct`) answer `false` and
    /// keep their by-value ABI. The verdict is stated once, in the crate
    /// that owns the type; what lives here is only its answer, since `map`
    /// runs with no program in reach.
    param_abi_pointer_ids: HashSet<u32>,
    /// `User` ids a `T | null` must carry as the tagged
    /// `{ present, value }` pair — the value types, minus the handle
    /// classes. Seeded from `HirProgram::tagged_nullable_user_ids`: the
    /// rule is `axle_hir::nullable::is_tagged`, and what lives here is
    /// only its answer, since `map` runs with no program in reach.
    tagged_nullable_user_ids: HashSet<u32>,
    /// TypeIds whose `HirTypeDef` is a `Trait`. A trait is a reference type
    /// with no layout of its own: a value typed as the trait is a plain
    /// pointer to the concrete object (RTTI-backed dispatch, no fat
    /// pointer), so a bare `User(trait)` lowers to an opaque pointer
    /// *everywhere*, not only at a parameter boundary. That is a different
    /// question from `param_abi_pointer_ids`, where a class is a pointer at
    /// the call boundary while still carrying a registered struct.
    trait_type_ids: HashSet<u32>,
}

impl<'ctx> HirTypeMapper<'ctx> {
    pub(in crate::hir_codegen) fn new(types: Types<'ctx>) -> Self {
        Self {
            types,
            user_types: HashMap::new(),
            stdlib_handle_classes: HashSet::new(),
            param_abi_pointer_ids: HashSet::new(),
            tagged_nullable_user_ids: HashSet::new(),
            trait_type_ids: HashSet::new(),
        }
    }

    /// Seed the ids whose definition [`HirTypeDef::param_abi_is_pointer`]
    /// answers true — the reference types a bare `User(id)` parameter lowers
    /// to an opaque pointer for. Called from `ProgramCodegen::new` before any
    /// signature lowering runs so [`Self::is_pointer_abi_param`] can route the
    /// parameter; records keep their by-value ABI.
    pub(in crate::hir_codegen) fn set_param_abi_pointer_types(
        &mut self,
        types: &[(TypeId, HirTypeDef)],
    ) {
        self.param_abi_pointer_ids = types
            .iter()
            .filter_map(|(id, def)| def.param_abi_is_pointer().then_some(id.0))
            .collect();
    }

    /// Seed the ids naming a trait. A trait has no layout of its own, so
    /// [`Self::user_value_type`] lowers a bare `User(trait)` to a pointer — a
    /// question about the type's own layout, which a class answers differently
    /// (it has a registered struct), kept apart from the parameter-ABI set
    /// above. Called from `ProgramCodegen::new`, beside the other id sets.
    pub(in crate::hir_codegen) fn set_trait_types(&mut self, types: &[(TypeId, HirTypeDef)]) {
        self.trait_type_ids = types
            .iter()
            .filter_map(|(id, def)| matches!(def, HirTypeDef::Trait { .. }).then_some(id.0))
            .collect();
    }

    /// `true` when `ty` is a bare `User(id)` whose ABI shape is a pointer (a
    /// non-handle reference type). Handle classes lower to `i64` and are
    /// excluded; records keep their by-value shape and are absent from
    /// `param_abi_pointer_ids`.
    fn is_pointer_abi_param(&self, ty: &HirType) -> bool {
        matches!(
            ty,
            HirType::User(id)
                if self.param_abi_pointer_ids.contains(&id.0)
                    && !self.stdlib_handle_classes.contains(&id.0)
        )
    }

    /// Seed the stdlib-handle marker set from the HIR. Called from
    /// `ProgramCodegen::new` before any type lowering runs.
    pub(in crate::hir_codegen) fn set_stdlib_handle_classes(
        &mut self,
        ids: &HashSet<axle_hir::TypeId>,
    ) {
        self.stdlib_handle_classes = ids.iter().map(|t| t.0).collect();
    }

    /// Seed the tagged-nullable answer set. Called from
    /// `ProgramCodegen::new`, beside the other id sets, before any type
    /// lowering runs.
    pub(in crate::hir_codegen) fn set_tagged_nullable_user_ids(&mut self, ids: HashSet<u32>) {
        self.tagged_nullable_user_ids = ids;
    }

    /// `true` when `T | null` over `inner` takes the tagged
    /// `{ i1 present, T value }` form. Defers to
    /// [`axle_hir::nullable::is_tagged`] — the rule is stated once, in the
    /// crate that owns the type.
    pub(in crate::hir_codegen) fn nullable_is_tagged(&self, inner: &HirType) -> bool {
        nullable::is_tagged(inner, &self.tagged_nullable_user_ids)
    }

    /// The address representation, for a site holding the type mapper and no
    /// builder. Both codegen spellings reach the kernel's one definition, so
    /// they cannot answer differently.
    pub(in crate::hir_codegen) fn pointer_type(&self) -> PointerRepr<'ctx> {
        self.types.pointer()
    }

    /// LLVM element type for an array slot whose HIR element is `elem`.
    ///
    /// `Bool` elements widen to `i8` so the `[N x i8]` layout lets LLVM's
    /// loop vectoriser emit one `<N x i8>` store / `memcpy` / `memset`
    /// instead of scalarising the fill into a byte-wide store per lane — the
    /// `<N x i1>` shape is valid IR the vectoriser bails on. Read and write
    /// sites convert i1 ↔ i8 at the boundary.
    pub(in crate::hir_codegen) fn array_elem_storage_type(
        &self,
        elem: &HirType,
    ) -> Result<Repr<'ctx>, CodegenError> {
        if matches!(elem, HirType::Bool) {
            return Ok(self.types.int(IntBits::B8).into());
        }
        self.map(elem)
    }

    /// Map a HIR type to its LLVM representation.
    ///
    /// Exhaustive by construction: a new `HirType` variant breaks this match
    /// rather than falling into a default (CONV-003). An arm whose mapping is
    /// a *decision* rather than a name delegates to a helper below, so what
    /// stays here reads as the table it is.
    pub(in crate::hir_codegen) fn map(&self, ty: &HirType) -> Result<Repr<'ctx>, CodegenError> {
        use HirType::*;

        let out: Repr<'ctx> = match ty {
            Bool => self.types.bool().into(),
            // An LLVM integer type has no signedness — `u32` and `i32` are
            // both `i32`, and the two differ only in the instructions their
            // operations select (`udiv`/`sdiv`, `zext`/`sext`, `ult`/`slt`).
            I8 | U8 => self.types.int(IntBits::B8).into(),
            I16 | U16 => self.types.int(IntBits::B16).into(),
            I32 | U32 => self.types.int(IntBits::B32).into(),
            I64 | U64 => self.types.int(IntBits::B64).into(),
            F32 => self.types.float(FloatBits::B32).into(),
            F64 => self.types.float(FloatBits::B64).into(),
            Char => self.types.int(IntBits::B32).into(),
            String => self.pointer_type().into(),
            // `i8`, so `Unit` has a unique size-1 footprint that cannot clash
            // with LLVM's `void` sentinel.
            Unit => self.types.int(IntBits::B8).into(),

            // A handle class is `i64` however it is wrapped — see
            // [`Self::wraps_handle_class`].
            HeapOwned(inner) | HeapShared(inner) | Borrow(inner) | Nullable(inner)
                if self.wraps_handle_class(inner) =>
            {
                self.types.int(IntBits::B64).into()
            }
            ArenaRef(inner, _) if self.wraps_handle_class(inner) => {
                self.types.int(IntBits::B64).into()
            }
            Nullable(inner) if self.nullable_is_tagged(inner) => {
                self.tagged_nullable_type(inner)?
            }
            // Every other pointer-shaped variant lowers to an opaque LLVM
            // pointer: codegen keeps the distinction in runtime wrappers, not in
            // the LLVM type system. A `T | null` over a pointer uses null.
            HeapOwned(_)
            | HeapShared(_)
            | HeapWeak(_)
            | ArenaRef(_, _)
            | Borrow(_)
            | Nullable(_) => self.pointer_type().into(),
            // Raw libc / libm pointer — `ptr` and `ptr<T>` both collapse to an
            // opaque `ptr`. The Axle-side element type is a typing constraint
            // only; the memory is opaque until an `unsafe` deref or cast.
            Ptr(_) => self.pointer_type().into(),

            User(id) => self.user_value_type(*id)?,
            // A trait-typed value is the object pointer whatever contract it is
            // viewed through — the arguments are a typing fact, not a shape.
            TraitObject { trait_id, .. } => self.user_value_type(*trait_id)?,
            Array { elem, size } => self.array_type(elem, *size)?,
            Tuple(fields) => self.tuple_type(fields)?,
            Vec { elem, lanes, .. } => self.vector_type(elem, *lanes)?,
            Range(elem) => self.range_type(elem)?,

            // `Future<T>` is a 64-bit handle — minted by `axle_task_spawn` or
            // `axle_coro_create`, consumed by the one door `axle_await`.
            Future(_) => self.types.int(IntBits::B64).into(),
            // A thin function value is one word — the function's own address —
            // and a fat one is the `{ code, env }` pair. The two are different
            // types, not one type spelled two ways, so the mapping is where
            // they part.
            Function(sig) if sig.abi.is_thin() => self.pointer_type().into(),
            Function(_) => self.closure_fat_type().into(),

            // A `TypeParam` here is a generic *template* body: it is emitted
            // into the bitcode and never called, since only monomorphised
            // copies are and each carries its concrete substitution. A size-1
            // placeholder is what lets the template emit.
            TypeParam(_) => self.types.int(IntBits::B8).into(),
            // Sema bails before handing codegen an `Error` placeholder;
            // surfacing it is what catches a leak.
            Error => return Err(internal_err(msg::HIR_TYPE_ERROR_REACHED_CODEGEN)),
        };
        Ok(out)
    }

    /// Whether `inner` names a stdlib handle class.
    ///
    /// A handle carries an `i64` raw pointer — the address of the heap-`Box`ed
    /// Rust value (`axle_stdlib/native/handles.rs`) — not a heap struct
    /// pointer codegen tracks, and it must lower to that width through every
    /// wrapper. The stdlib's own HIR wraps `class Path` as
    /// `HeapOwned(User(Path))` in `stdlib_meta.bin`, while user code sees it
    /// through `stdlib_class::synthesize`, which skips `class_type_ids` and so
    /// resolves `let x : Path` to a bare `User(Path)`. Unwrapping here is what
    /// makes the two spellings one width: otherwise the metadata side lowers
    /// to an opaque `ptr` and the user side to `i64`, a return/alloca mismatch
    /// that corrupts the stack.
    pub(in crate::hir_codegen) fn wraps_handle_class(&self, inner: &HirType) -> bool {
        matches!(inner, HirType::User(id) if self.stdlib_handle_classes.contains(&id.0))
    }

    /// `T | null` over a **non-pointer** inner: a tagged `{ i1 present, T }`.
    ///
    /// Such an inner has no spare null sentinel in its value space — `0` is a
    /// valid `i32`, and a struct is laid out inline with nothing to reserve —
    /// so the flag carries the presence. Pointer-shaped inners never reach
    /// here; `nullable::*` materialises the flag/payload split at flow
    /// boundaries.
    fn tagged_nullable_type(&self, inner: &HirType) -> Result<Repr<'ctx>, CodegenError> {
        let payload = self.map(inner)?;
        Ok(self
            .types
            .struct_of(&[self.types.bool().into(), payload], Packing::Padded)
            .into())
    }

    /// What a *value* of a user type lowers to: the registered struct, or the
    /// pointer a handle class and a trait each take instead.
    ///
    /// [`Self::user_type`] is the narrower question — the struct registered
    /// for an id — and answers `None` where this one answers a pointer.
    ///
    /// A handle class short-circuits the struct cache — every instance is the
    /// `i64` the native FFI expects, so `new Foo(args)` and its method calls
    /// run on one primitive ABI. A trait has no layout of its own: a value
    /// typed as the trait is a pointer to the concrete object, and its named
    /// struct stays opaque, so it maps straight to a pointer rather than to
    /// the bodyless struct.
    fn user_value_type(&self, id: TypeId) -> Result<Repr<'ctx>, CodegenError> {
        if self.stdlib_handle_classes.contains(&id.0) {
            return Ok(self.types.int(IntBits::B64).into());
        }
        if self.trait_type_ids.contains(&id.0) {
            return Ok(self.pointer_type().into());
        }
        match self.user_types.get(&id.0) {
            Some(st) => Ok((*st).into()),
            None => Err(internal_err(msg::unresolved_user_type(id))),
        }
    }

    /// `T[N]` as an inline `[N x T]`, `T[]` as an opaque pointer.
    ///
    /// A dynamic array's storage is always heap-allocated through
    /// `malloc<T>(n)` and the value at the field or local slot is the buffer's
    /// address. Mapping it to `[0 x T]` corrupts class layout — the next
    /// field's offset collides with where the pointer is actually stored — and
    /// nothing is lost, because indexing takes the element type at the GEP
    /// site rather than off the struct slot.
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

    /// A SIMD vector of `lanes` lanes.
    ///
    /// The element's own mapping picks the lane type, and anything but a
    /// number is refused: LLVM will build `<N x ptr>` and Axle's arithmetic,
    /// compares and reductions are defined on numeric lanes alone, so a
    /// reference lane would reach a lowering with no operation to emit.
    /// Signedness plays no part — LLVM integer vector types are sign-agnostic,
    /// and signedness selects the operation (`umax`/`smax`, `udiv`/`sdiv`),
    /// not the type.
    fn vector_type(&self, elem: &HirType, lanes: u32) -> Result<Repr<'ctx>, CodegenError> {
        let lane = self.map(elem)?;
        if lane.as_int().is_none() && lane.as_float().is_none() {
            return Err(internal_err(msg::vec_non_scalar_elem(elem)));
        }
        self.types
            .vector(lane, lanes)
            .map(Repr::from)
            .ok_or_else(|| internal_err(msg::vec_non_scalar_elem(elem)))
    }

    /// `Range<T>` as the value-carrying `{ T start, T end, i1 inclusive }`,
    /// which is what lets a bare `let r = 0..10;` materialise (see
    /// `pending::range_binary`).
    fn range_type(&self, elem: &HirType) -> Result<Repr<'ctx>, CodegenError> {
        let elem_ll = self.map(elem)?;
        let bool_ll = self.types.bool().into();
        Ok(self
            .types
            .struct_of(&[elem_ll, elem_ll, bool_ll], Packing::Padded)
            .into())
    }

    /// LLVM type used for a function parameter at the ABI boundary.
    ///
    /// Statically-sized inline arrays (`T[N]`) are passed as opaque
    /// pointers rather than aggregate values: the by-value alternative
    /// forces a full `[N x T]` SSA load at every call site plus a
    /// matching `store [N x T] %arg, ptr %alloca` in the callee, which
    /// LLVM's instruction selector expands element-by-element during
    /// legalization. For `T[500000]` that is several million scalar
    /// stores per call — compilation never completes in any reasonable
    /// time. Pointer-passing matches the dynamic-array (`T[]`) shape
    /// and the natural "arrays decay to a pointer" call semantics
    /// users expect.
    pub(in crate::hir_codegen) fn param_abi_type(
        &self,
        ty: &HirType,
    ) -> Result<Repr<'ctx>, CodegenError> {
        if ty.is_static_array() {
            return Ok(self.pointer_type().into());
        }
        // A class instance is reference-typed: it lives in an alloca and travels
        // by that storage's address, so a bare `User(class)` lowers to an opaque
        // pointer at the ABI boundary, matching the call site and the stdlib's
        // pointer receiver. A by-value lowering would produce invalid IR.
        if self.is_pointer_abi_param(ty) {
            return Ok(self.pointer_type().into());
        }
        self.map(ty)
    }

    /// Lower a function signature into an LLVM `FunctionType`. The
    /// return type is `void` only when the HIR says `Unit` AND the
    /// caller flags that they want the LLVM `void` shape; for any
    /// other shape we return the basic mapping. `Unit` always maps to
    /// `void` at the function-type level — HIR functions that want a
    /// "real" unit value return `i8`.
    pub(in crate::hir_codegen) fn function_type(
        &self,
        return_type: &HirType,
        params: &[&HirType],
        fail: FailShape,
    ) -> Result<FnRepr<'ctx>, CodegenError> {
        // The user parameters and the failure record.
        let mut param_tys = FnParams::with_capacity(params.len() + 1);
        for p in params {
            param_tys.push(self.param_abi_type(p)?);
        }
        if fail == FailShape::Tagged {
            param_tys.push(self.types.pointer());
        }
        let ret = match return_type {
            HirType::Unit => None,
            other => Some(self.map(other)?),
        };
        let ret = self.carry_failure(ret, fail);
        Ok(match ret {
            None => param_tys.fn_type_void(self.types),
            Some(t) => param_tys.fn_type(t),
        })
    }

    pub(in crate::hir_codegen) fn register_user_type(&mut self, id: u32, st: StructRepr<'ctx>) {
        self.user_types.insert(id, st);
    }

    pub(in crate::hir_codegen) fn user_type(&self, id: u32) -> Option<StructRepr<'ctx>> {
        self.user_types.get(&id).copied()
    }
}

#[cfg(test)]
mod tests {
    use axle_codegen_kernel::ir::Context;

    use super::*;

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
            .function_type(&HirType::Unit, &[], FailShape::None)
            .unwrap();
        assert!(fty.returns().is_none());
    }

    #[test]
    fn i32_function_returns_i32() {
        let ctx = Context::new();
        let m = HirTypeMapper::new(ctx.types());
        let fty = m
            .function_type(&HirType::I32, &[&HirType::I32], FailShape::None)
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
}
