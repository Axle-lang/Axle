//! [`HirType`] → LLVM type mapping.
//!
//! Distinct from [`crate::types::TypeMapper`], which consumes
//! [`axle_ast::AxleType`]; this mapper consumes HIR. LLVM types
//! emitted here follow the same layout conventions so the two paths
//! are binary-compatible where they overlap.

use crate::error::{internal_err, msg, CodegenError};
use axle_hir::{ArraySize, HirType};
use inkwell::context::Context;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};
use std::collections::{HashMap, HashSet};

/// Mapper from [`HirType`] to LLVM [`BasicTypeEnum`]. Caches named
/// user types (struct/class layouts) by `TypeId`.
pub(crate) struct HirTypeMapper<'ctx> {
    context: &'ctx Context,
    /// Cache of declared user types — keyed by the `TypeId.0` value.
    user_types: HashMap<u32, inkwell::types::StructType<'ctx>>,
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

    /// Opaque LLVM pointer in the default address space — mirrors
    /// `ProgramCodegen::opaque_ptr_type` so both sides of the codegen
    /// spell it the same way.
    fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
        self.context.ptr_type(inkwell::AddressSpace::default())
    }

    /// The uniform fat-pointer representation of a first-class function
    /// value: `{ ptr code, ptr env }`. `code` is the code pointer (env is
    /// its trailing parameter); `env` points at the captured environment
    /// (null for a bare / non-capturing value). The two-pointer layout
    /// itself is the kernel's [`axle_codegen_kernel::fat_pointer_type`] —
    /// this is the `HirType::Function` projection onto it, so every
    /// function slot, the `FnValue` builder, and the indirect-call
    /// tear-down agree on the shape.
    pub(in crate::hir_codegen) fn closure_fat_type(&self) -> inkwell::types::StructType<'ctx> {
        axle_codegen_kernel::fat_pointer_type(self.context)
    }

    /// The LLVM `FunctionType` of a function value's `code` pointer: the
    /// calling convention `ret (params…, ptr env)`. Every code pointer —
    /// a hoisted lambda's real body or a named function's adapter — takes
    /// the opaque environment as its **trailing** parameter (ignored when
    /// there is nothing to capture), so the indirect-call site and the
    /// closure-carrying definition agree on one fixed ABI. The env sits
    /// last precisely so the user parameters keep their natural LLVM
    /// slots `0..n` — the param-position attribute stamps need no offset.
    /// This is the sole builder of that ABI; callers never re-derive the
    /// env slot.
    pub(in crate::hir_codegen) fn closure_code_fn_type(
        &self,
        return_type: &HirType,
        params: &[&HirType],
    ) -> Result<inkwell::types::FunctionType<'ctx>, CodegenError> {
        let mut param_tys: Vec<BasicMetadataTypeEnum<'ctx>> = Vec::with_capacity(params.len() + 1);
        for p in params {
            param_tys.push(self.param_abi_type(p)?.into());
        }
        param_tys.push(self.opaque_ptr_type().as_basic_type_enum().into());
        Ok(match return_type {
            HirType::Unit => self.context.void_type().fn_type(&param_tys, false),
            other => self.map(other)?.fn_type(&param_tys, false),
        })
    }

    /// LLVM element type for an array slot whose HIR element is `elem`.
    ///
    /// `Bool` elements widen to `i8` so the resulting `[N x i8]`
    /// memory layout lets LLVM's loop vectoriser emit a single
    /// `<N x i8>` store / `memcpy` / `memset` instead of scalarising
    /// the bool fill loop into one byte-wide store per lane (the
    /// `<N x i1>` shape is technically valid but the vectorizer
    /// bails on it). Read / write sites convert i1 ↔ i8 at the
    /// boundary.
    pub(in crate::hir_codegen) fn array_elem_storage_type(
        &self,
        elem: &HirType,
    ) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        if matches!(elem, HirType::Bool) {
            return Ok(self.context.i8_type().as_basic_type_enum());
        }
        self.map(elem)
    }

    /// Map a HIR type to its LLVM representation. `Unit` is
    /// represented by `i8` so it has a unique size-1 footprint that
    /// won't clash with LLVM's `void` sentinel.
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
            // All pointer-shaped HIR variants lower to an opaque LLVM
            // pointer — codegen keeps the distinction inside runtime
            // wrappers (refcount metadata etc.) rather than the LLVM
            // type system.
            //
            // Exception: stdlib handle classes carry an `i64` raw
            // pointer (the address of the heap-`Box`ed Rust value —
            // see `axle_stdlib/native/handles.rs`), not a heap struct
            // pointer codegen tracks. The stdlib's own HIR lowers
            // `class Path { ... }` with `Path` in `class_type_ids`, so
            // every `Path`-typed return / param ends up wrapped as
            // `HeapOwned(User(Path))` in `stdlib_meta.bin`. User code,
            // by contrast, sees the same class through
            // `stdlib_class::synthesize` which intentionally skips
            // `class_type_ids` — so `let x : Path` resolves to bare
            // `User(Path)`. Both must lower to the *same* width
            // (`i64`): without unwrapping the wrapper here, the
            // metadata-side `HeapOwned(User(Path))` would lower to an
            // opaque `ptr` while the user-side bare `User(Path)`
            // lowers to `i64` — a return/alloca width mismatch that
            // corrupts the stack. Mirror the `User(id)` arm below so
            // the wrapper is invariant under the stdlib metadata
            // round-trip.
            HeapOwned(inner) | HeapShared(inner) | Borrow(inner) | Nullable(inner) if matches!(inner.as_ref(), User(id) if self.stdlib_handle_classes.contains(&id.0)) => {
                self.context.i64_type().as_basic_type_enum()
            }
            ArenaRef(inner, _) if matches!(inner.as_ref(), User(id) if self.stdlib_handle_classes.contains(&id.0)) => {
                self.context.i64_type().as_basic_type_enum()
            }
            // `T | null` over a **non-pointer** inner carries no spare
            // null sentinel in its value space (`0` is a valid `i32`, and
            // a `struct` is laid out inline with nothing to reserve), so
            // it lowers to a tagged `{ i1 present, T value }` struct
            // rather than a pointer. That covers the value primitives and
            // the value types — a `struct` or an `enum`. Pointer-shaped
            // inners (a class, an exception, a trait, `string`, the heap
            // wrappers) fall through to the opaque-pointer arm below,
            // where the null pointer is the sentinel; a stdlib handle
            // class was already taken by the `i64` arm above. The
            // present-flag / payload split is materialised at flow
            // boundaries by `nullable::*`.
            Nullable(inner) if self.nullable_is_tagged(inner) => {
                let payload = self.map(inner)?;
                self.context
                    .struct_type(&[self.context.bool_type().into(), payload], false)
                    .as_basic_type_enum()
            }
            HeapOwned(_)
            | HeapShared(_)
            | HeapWeak(_)
            | ArenaRef(_, _)
            | Borrow(_)
            | Nullable(_) => self.opaque_ptr_type().as_basic_type_enum(),
            // Raw libc / libm pointer — both `ptr` and `ptr<T>`
            // collapse to LLVM opaque `ptr`. The Axle-side element
            // type is a typing constraint only; codegen treats it
            // as opaque memory until an `unsafe { }` deref / cast.
            Ptr(_) => self.opaque_ptr_type().as_basic_type_enum(),
            Unit => self.context.i8_type().as_basic_type_enum(),
            User(id) => {
                // Stdlib handle classes short-circuit the struct cache:
                // every instance is a `i64` raw pointer to the boxed
                // Rust value, not a heap struct. Keeps method calls +
                // `new Foo(args)` running on the same primitive ABI the
                // native FFI expects (`handles::register` → `i64`).
                if self.stdlib_handle_classes.contains(&id.0) {
                    return Ok(self.context.i64_type().as_basic_type_enum());
                }
                // A trait has no layout of its own — a value typed
                // as the trait is a pointer to the concrete object.
                // Its named struct stays opaque, so map it straight to an
                // opaque pointer rather than the bodyless struct.
                if self.trait_type_ids.contains(&id.0) {
                    return Ok(self.opaque_ptr_type().as_basic_type_enum());
                }
                match self.user_types.get(&id.0) {
                    Some(st) => st.as_basic_type_enum(),
                    None => return Err(internal_err(msg::unresolved_user_type(*id))),
                }
            }
            Array { elem, size } => match size {
                ArraySize::Static(n) => {
                    let elem_ty = self.array_elem_storage_type(elem)?;
                    let count = u32::try_from(*n)
                        .map_err(|_| internal_err(msg::ARRAY_ELEMENT_COUNT_OVERFLOW))?;
                    elem_ty.array_type(count).as_basic_type_enum()
                }
                // Dynamic-sized arrays (`T[]`) lower to an opaque
                // pointer: the underlying storage is always heap-
                // allocated through `malloc<T>(n)`, and the value
                // carried at the field / local site is the heap
                // buffer's address. Mapping to `[0 x T]` (a zero-
                // sized array) corrupts class layout — the next
                // field's offset collides with where the actual
                // pointer ends up stored. Indexing through the
                // pointer uses the element type at the GEP site,
                // not on the struct slot, so the type-erased ptr
                // is sufficient.
                ArraySize::Dynamic => self.opaque_ptr_type().as_basic_type_enum(),
            },
            Tuple(fields) => {
                let mut lowered: std::vec::Vec<BasicTypeEnum<'ctx>> =
                    std::vec::Vec::with_capacity(fields.len());
                for f in fields {
                    lowered.push(self.map(f)?);
                }
                self.context
                    .struct_type(&lowered, false)
                    .as_basic_type_enum()
            }
            // SIMD vector lane type. Falls through to the integer /
            // float vector mapping; a non-scalar element type is
            // rejected loudly rather than silently emitting an i8. The
            // `signed` flag is irrelevant here — LLVM integer vector
            // types are sign-agnostic; signedness selects the op, not
            // the type (`umax`/`smax`, `udiv`/`sdiv`).
            HirType::Vec { elem, lanes, .. } => {
                let elem_ll = self.map(elem)?;
                match elem_ll {
                    BasicTypeEnum::IntType(t) => t.vec_type(*lanes).as_basic_type_enum(),
                    BasicTypeEnum::FloatType(t) => t.vec_type(*lanes).as_basic_type_enum(),
                    _ => {
                        return Err(internal_err(msg::vec_non_scalar_elem(elem)));
                    }
                }
            }
            // `Task<T>` / `Future<T>` are represented at the
            // LLVM level as a 64-bit task handle produced by
            // `axle_thread_spawn` and consumed by `axle_thread_await`
            // (Task) / `axle_coro_await` (Future).
            Task(_) | Future(_) => self.context.i64_type().as_basic_type_enum(),
            // `Range<T>` is a value-carrying struct
            // `{ T start, T end, i1 inclusive }`. Lets bare
            // `let r = 0..10;` materialise — see `pending::range_binary`.
            Range(elem) => {
                let elem_ll = self.map(elem)?;
                let bool_ll = self.context.bool_type().as_basic_type_enum();
                self.context
                    .struct_type(&[elem_ll, elem_ll, bool_ll], false)
                    .as_basic_type_enum()
            }
            // A first-class function value is a fat pointer
            // `{ ptr code, ptr env }` — carried by value at every slot
            // (local, param, field, return). The code pointer is
            // env-leading; the env is null for a bare / non-capturing
            // value. See [`Self::closure_fat_type`].
            Function(_) => self.closure_fat_type().as_basic_type_enum(),
            // Sema should have bailed out before reaching codegen with
            // an `Error` placeholder. Surface as an internal error so
            // the test suite catches any leak.
            Error => {
                return Err(internal_err(msg::HIR_TYPE_ERROR_REACHED_CODEGEN));
            }
            // TypeParam in a method/field type means we're lowering
            // a generic TEMPLATE body — the bodies live in the
            // bitcode but are never called directly (only
            // instantiated copies are). Generics monomorphise per
            // call site, so a `TypeParam` reaching codegen is a
            // template emitted without a concrete substitution. Map
            // to a zero-sized i8 placeholder so the template bitcode
            // emits without crashing; specialised copies are
            // generated at call sites with the concrete substitution.
            TypeParam(_) => self.context.i8_type().as_basic_type_enum(),
        };
        Ok(out)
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
    ) -> Result<inkwell::types::FunctionType<'ctx>, CodegenError> {
        let mut param_tys: Vec<BasicMetadataTypeEnum<'ctx>> = Vec::with_capacity(params.len());
        for p in params {
            param_tys.push(self.param_abi_type(p)?.into());
        }
        Ok(match return_type {
            HirType::Unit => self.context.void_type().fn_type(&param_tys, false),
            other => self.map(other)?.fn_type(&param_tys, false),
        })
    }

    pub(in crate::hir_codegen) fn register_user_type(
        &mut self,
        id: u32,
        st: inkwell::types::StructType<'ctx>,
    ) {
        self.user_types.insert(id, st);
    }

    pub(in crate::hir_codegen) fn user_type(
        &self,
        id: u32,
    ) -> Option<inkwell::types::StructType<'ctx>> {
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
