//! [`HirType`] → LLVM type mapping.
//!
//! Distinct from [`crate::types::TypeMapper`], which consumes
//! [`axle_ast::AxleType`]; this mapper consumes HIR. LLVM types
//! emitted here follow the same layout conventions so the two paths
//! are binary-compatible where they overlap.

use crate::error::{internal_err, msg, CodegenError};
use axle_codegen_kernel::array_type_of;
use axle_hir::{ArraySize, HirType, TypeId};
use inkwell::context::Context;
use inkwell::types::FunctionType;
use inkwell::types::PointerType;
use inkwell::types::StructType;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};

use axle_codegen_kernel::opaque_ptr_type as kernel_opaque_ptr_type;
use std::collections::{HashMap, HashSet};

/// Mapper from [`HirType`] to LLVM [`BasicTypeEnum`]. Caches named
/// user types (struct/class layouts) by `TypeId`.
pub(crate) struct HirTypeMapper<'ctx> {
    pub(super) context: &'ctx Context,
    /// Cache of declared user types — keyed by the `TypeId.0` value.
    user_types: HashMap<u32, StructType<'ctx>>,
    /// TypeIds synthesised by sema as stdlib handle classes. Their
    /// LLVM representation is `i32` (a registry handle owned by the
    /// native FFI side) rather than a struct pointer.
    stdlib_handle_classes: HashSet<u32>,
    /// TypeIds whose `HirTypeDef` is a `Class` (reference type). A
    /// class instance lives in an alloca and is handled by the
    /// address of that storage everywhere (method receivers, args,
    /// GEPs run on `ptr`), so in *parameter* position a bare
    /// `User(class)` lowers to an opaque pointer — never the struct
    /// by value. Records (`HirTypeDef::Struct`) are absent from this
    /// set and keep their by-value ABI.
    class_value_type_ids: HashSet<u32>,
    /// `User` ids a `T | null` must carry as the tagged
    /// `{ present, value }` pair — the value types, minus the handle
    /// classes. Seeded from `HirProgram::tagged_nullable_user_ids`: the
    /// rule is `axle_hir::nullable::is_tagged`, and what lives here is
    /// only its answer, since `map` runs with no program in reach.
    tagged_nullable_user_ids: HashSet<u32>,
    /// TypeIds whose `HirTypeDef` is a `Trait`. A trait is a
    /// reference type with no layout of its own: a value typed as the
    /// trait is a plain pointer to the concrete object (RTTI-backed
    /// dispatch, no fat pointer). Its LLVM struct stays opaque, so a
    /// bare `User(trait)` lowers to an opaque pointer everywhere —
    /// never the bodyless struct by value.
    trait_type_ids: HashSet<u32>,
}

impl<'ctx> HirTypeMapper<'ctx> {
    pub(in crate::hir_codegen) fn new(context: &'ctx Context) -> Self {
        Self {
            context,
            user_types: HashMap::new(),
            stdlib_handle_classes: HashSet::new(),
            class_value_type_ids: HashSet::new(),
            tagged_nullable_user_ids: HashSet::new(),
            trait_type_ids: HashSet::new(),
        }
    }

    /// Seed the set of class (reference-type) `TypeId`s from the HIR
    /// type table — only `HirTypeDef::Class` entries feed it. Called
    /// from `ProgramCodegen::new` before any signature lowering runs so
    /// [`Self::param_abi_type`] can route a bare `User(class)` parameter
    /// to a pointer; records and the other type-def variants keep their
    /// by-value ABI.
    pub(in crate::hir_codegen) fn set_class_value_types(
        &mut self,
        types: &[(axle_hir::TypeId, axle_hir::HirTypeDef)],
    ) {
        self.class_value_type_ids = types
            .iter()
            .filter_map(|(id, def)| {
                matches!(
                    def,
                    axle_hir::HirTypeDef::Class { .. } | axle_hir::HirTypeDef::Exception { .. }
                )
                .then_some(id.0)
            })
            .collect();
        self.trait_type_ids = types
            .iter()
            .filter_map(|(id, def)| {
                matches!(def, axle_hir::HirTypeDef::Trait { .. }).then_some(id.0)
            })
            .collect();
    }

    /// `true` when `ty` is a bare `User(class)` whose ABI shape is a
    /// pointer (a non-handle reference type). Handle classes lower to
    /// `i64` and are excluded; records / structs keep their by-value
    /// shape and are absent from `class_value_type_ids`.
    fn is_pointer_class_param(&self, ty: &HirType) -> bool {
        matches!(
            ty,
            HirType::User(id)
                if (self.class_value_type_ids.contains(&id.0)
                    || self.trait_type_ids.contains(&id.0))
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
        axle_hir::nullable::is_tagged(inner, &self.tagged_nullable_user_ids)
    }

    /// The default opaque LLVM pointer type, for a site holding the type
    /// mapper. Both codegen spellings reach the kernel's one definition, so
    /// they cannot answer differently.
    pub(super) fn opaque_ptr_type(&self) -> PointerType<'ctx> {
        kernel_opaque_ptr_type(self.context)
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
    ) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        if matches!(elem, HirType::Bool) {
            return Ok(self.context.i8_type().as_basic_type_enum());
        }
        self.map(elem)
    }

    /// Map a HIR type to its LLVM representation.
    ///
    /// Exhaustive by construction: a new `HirType` variant breaks this match
    /// rather than falling into a default (CONV-003). An arm whose mapping is
    /// a *decision* rather than a name delegates to a helper below, so what
    /// stays here reads as the table it is.
    pub(in crate::hir_codegen) fn map(
        &self,
        ty: &HirType,
    ) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        use HirType::*;
        let out: BasicTypeEnum<'ctx> = match ty {
            Bool => self.context.bool_type().as_basic_type_enum(),
            // An LLVM integer type has no signedness — `u32` and `i32` are
            // both `i32`, and the two differ only in the instructions their
            // operations select (`udiv`/`sdiv`, `zext`/`sext`, `ult`/`slt`).
            I8 | U8 => self.context.i8_type().as_basic_type_enum(),
            I16 | U16 => self.context.i16_type().as_basic_type_enum(),
            I32 | U32 => self.context.i32_type().as_basic_type_enum(),
            I64 | U64 => self.context.i64_type().as_basic_type_enum(),
            F32 => self.context.f32_type().as_basic_type_enum(),
            F64 => self.context.f64_type().as_basic_type_enum(),
            Char => self.context.i32_type().as_basic_type_enum(),
            String => self.opaque_ptr_type().as_basic_type_enum(),
            // `i8`, so `Unit` has a unique size-1 footprint that cannot clash
            // with LLVM's `void` sentinel.
            Unit => self.context.i8_type().as_basic_type_enum(),

            // A handle class is `i64` however it is wrapped — see
            // [`Self::wraps_handle_class`].
            HeapOwned(inner) | HeapShared(inner) | Borrow(inner) | Nullable(inner)
                if self.wraps_handle_class(inner) =>
            {
                self.context.i64_type().as_basic_type_enum()
            }
            ArenaRef(inner, _) if self.wraps_handle_class(inner) => {
                self.context.i64_type().as_basic_type_enum()
            }
            Nullable(inner) if self.nullable_is_tagged(inner) => {
                self.tagged_nullable_type(inner)?
            }
            // Every other pointer-shaped variant lowers to an opaque LLVM
            // pointer: codegen keeps the distinction in runtime wrappers
            // (refcount metadata and the rest), not in the LLVM type system.
            // For a `T | null` over a pointer inner, the null pointer is the
            // sentinel.
            HeapOwned(_)
            | HeapShared(_)
            | HeapWeak(_)
            | ArenaRef(_, _)
            | Borrow(_)
            | Nullable(_) => self.opaque_ptr_type().as_basic_type_enum(),
            // Raw libc / libm pointer — `ptr` and `ptr<T>` both collapse to an
            // opaque `ptr`. The Axle-side element type is a typing constraint
            // only; the memory is opaque until an `unsafe` deref or cast.
            Ptr(_) => self.opaque_ptr_type().as_basic_type_enum(),

            User(id) => self.user_value_type(*id)?,
            Array { elem, size } => self.array_type(elem, *size)?,
            Tuple(fields) => self.tuple_type(fields)?,
            Vec { elem, lanes, .. } => self.vector_type(elem, *lanes)?,
            Range(elem) => self.range_type(elem)?,

            // `Task<T>` / `Future<T>` are a 64-bit handle, produced by
            // `axle_thread_spawn` and consumed by `axle_thread_await` (Task) /
            // `axle_coro_await` (Future).
            Task(_) | Future(_) => self.context.i64_type().as_basic_type_enum(),
            // A thin function value is one word — the function's own address —
            // and a fat one is the `{ code, env }` pair. The two are different
            // types, not one type spelled two ways, so the mapping is where
            // they part.
            Function(sig) if sig.abi.is_thin() => self.opaque_ptr_type().as_basic_type_enum(),
            Function(_) => self.closure_fat_type().as_basic_type_enum(),

            // A `TypeParam` here is a generic *template* body: it is emitted
            // into the bitcode and never called, since only monomorphised
            // copies are and each carries its concrete substitution. A size-1
            // placeholder is what lets the template emit.
            TypeParam(_) => self.context.i8_type().as_basic_type_enum(),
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
    fn wraps_handle_class(&self, inner: &HirType) -> bool {
        matches!(inner, HirType::User(id) if self.stdlib_handle_classes.contains(&id.0))
    }

    /// `T | null` over a **non-pointer** inner: a tagged `{ i1 present, T }`.
    ///
    /// Such an inner has no spare null sentinel in its value space — `0` is a
    /// valid `i32`, and a struct is laid out inline with nothing to reserve —
    /// so the flag carries the presence. Pointer-shaped inners never reach
    /// here; `nullable::*` materialises the flag/payload split at flow
    /// boundaries.
    fn tagged_nullable_type(&self, inner: &HirType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        let payload = self.map(inner)?;
        Ok(self
            .context
            .struct_type(&[self.context.bool_type().into(), payload], false)
            .as_basic_type_enum())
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
    fn user_value_type(&self, id: TypeId) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        if self.stdlib_handle_classes.contains(&id.0) {
            return Ok(self.context.i64_type().as_basic_type_enum());
        }
        if self.trait_type_ids.contains(&id.0) {
            return Ok(self.opaque_ptr_type().as_basic_type_enum());
        }
        match self.user_types.get(&id.0) {
            Some(st) => Ok(st.as_basic_type_enum()),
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
    fn array_type(
        &self,
        elem: &HirType,
        size: ArraySize,
    ) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        match size {
            ArraySize::Static(n) => {
                let elem_ty = self.array_elem_storage_type(elem)?;
                Ok(array_type_of(elem_ty, n)?.as_basic_type_enum())
            }
            ArraySize::Dynamic => Ok(self.opaque_ptr_type().as_basic_type_enum()),
        }
    }

    /// A tuple as an unpacked struct of its lowered fields.
    fn tuple_type(&self, fields: &[HirType]) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        let lowered = fields
            .iter()
            .map(|f| self.map(f))
            .collect::<Result<std::vec::Vec<_>, _>>()?;
        Ok(self
            .context
            .struct_type(&lowered, false)
            .as_basic_type_enum())
    }

    /// A SIMD vector of `lanes` lanes.
    ///
    /// The element's own mapping picks the lane type, and a non-scalar element
    /// is refused rather than silently lowered to `i8`. Signedness plays no
    /// part: LLVM integer vector types are sign-agnostic, and signedness
    /// selects the operation (`umax`/`smax`, `udiv`/`sdiv`), not the type.
    fn vector_type(&self, elem: &HirType, lanes: u32) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        match self.map(elem)? {
            BasicTypeEnum::IntType(t) => Ok(t.vec_type(lanes).as_basic_type_enum()),
            BasicTypeEnum::FloatType(t) => Ok(t.vec_type(lanes).as_basic_type_enum()),
            _ => Err(internal_err(msg::vec_non_scalar_elem(elem))),
        }
    }

    /// `Range<T>` as the value-carrying `{ T start, T end, i1 inclusive }`,
    /// which is what lets a bare `let r = 0..10;` materialise (see
    /// `pending::range_binary`).
    fn range_type(&self, elem: &HirType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        let elem_ll = self.map(elem)?;
        let bool_ll = self.context.bool_type().as_basic_type_enum();
        Ok(self
            .context
            .struct_type(&[elem_ll, elem_ll, bool_ll], false)
            .as_basic_type_enum())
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
    ) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        if ty.is_static_array() {
            return Ok(self.opaque_ptr_type().as_basic_type_enum());
        }
        // A class instance is reference-typed: it lives in an alloca
        // and travels by the address of that storage (method receivers,
        // args). A bare `User(class)` therefore lowers to an opaque
        // pointer at the ABI boundary, matching the call-site shape and
        // the pointer-receiver the stdlib definitions emit. Without this
        // the user-side external declaration (`self : User(C)` from the
        // stdlib metadata) would lower the receiver by value while every
        // call passes the pointer — invalid IR that `module.verify()`
        // rejects.
        if self.is_pointer_class_param(ty) {
            return Ok(self.opaque_ptr_type().as_basic_type_enum());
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
    ) -> Result<FunctionType<'ctx>, CodegenError> {
        let mut param_tys: Vec<BasicMetadataTypeEnum<'ctx>> = Vec::with_capacity(params.len());
        for p in params {
            param_tys.push(self.param_abi_type(p)?.into());
        }
        Ok(match return_type {
            HirType::Unit => self.context.void_type().fn_type(&param_tys, false),
            other => self.map(other)?.fn_type(&param_tys, false),
        })
    }

    pub(in crate::hir_codegen) fn register_user_type(&mut self, id: u32, st: StructType<'ctx>) {
        self.user_types.insert(id, st);
    }

    pub(in crate::hir_codegen) fn user_type(&self, id: u32) -> Option<StructType<'ctx>> {
        self.user_types.get(&id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_have_distinct_llvm_widths() {
        let ctx = Context::create();
        let m = HirTypeMapper::new(&ctx);
        assert_eq!(
            m.map(&HirType::I8).unwrap().into_int_type().get_bit_width(),
            8
        );
        assert_eq!(
            m.map(&HirType::I64)
                .unwrap()
                .into_int_type()
                .get_bit_width(),
            64
        );
    }

    #[test]
    fn bool_is_i1() {
        let ctx = Context::create();
        let m = HirTypeMapper::new(&ctx);
        assert_eq!(
            m.map(&HirType::Bool)
                .unwrap()
                .into_int_type()
                .get_bit_width(),
            1
        );
    }

    #[test]
    fn unit_function_returns_void() {
        let ctx = Context::create();
        let m = HirTypeMapper::new(&ctx);
        let fty = m.function_type(&HirType::Unit, &[]).unwrap();
        assert!(fty.get_return_type().is_none());
    }

    #[test]
    fn i32_function_returns_i32() {
        let ctx = Context::create();
        let m = HirTypeMapper::new(&ctx);
        let fty = m.function_type(&HirType::I32, &[&HirType::I32]).unwrap();
        assert!(fty.get_return_type().is_some());
    }

    #[test]
    fn f32x8_lowers_to_8_lane_float_vector() {
        let ctx = Context::create();
        let m = HirTypeMapper::new(&ctx);
        let v8f32 = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 8,
        };
        let lowered = m.map(&v8f32).unwrap();
        let vt = lowered.into_vector_type();
        assert_eq!(vt.get_size(), 8);
        assert!(vt.get_element_type().is_float_type());
        let s = vt.print_to_string().to_string();
        assert!(s.contains("<8 x float>"), "got: {}", s);
    }

    #[test]
    fn i32x4_lowers_to_4_lane_i32_vector() {
        let ctx = Context::create();
        let m = HirTypeMapper::new(&ctx);
        let v4i32 = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 4,
        };
        let lowered = m.map(&v4i32).unwrap();
        let vt = lowered.into_vector_type();
        assert_eq!(vt.get_size(), 4);
        let elem = vt.get_element_type().into_int_type();
        assert_eq!(elem.get_bit_width(), 32);
    }

    #[test]
    fn vec_of_string_is_rejected() {
        let ctx = Context::create();
        let m = HirTypeMapper::new(&ctx);
        let bad = HirType::Vec {
            elem: Box::new(HirType::String),
            lanes: 4,
        };
        assert!(m.map(&bad).is_err());
    }
}
