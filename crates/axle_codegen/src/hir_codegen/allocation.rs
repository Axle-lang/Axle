//! Heap / stack / arena / shared allocation lowering (audit v5
//! Phase D / §16.1). Each [`AllocKind`] picks the underlying LLVM
//! pattern; `HirAllocBuilder::build` factors out the shared "allocate
//! → zero-init → invoke ctor" sequence so the four public entry
//! points (`heap_alloc`, `stack_alloc`, `arena_alloc`,
//! `shared_alloc`) are one-liners that delegate to the builder.
//!
//! The builder also uses [`RuntimeCall`] for arena/shared allocator
//! calls (which take `i64 size` and return `ptr`), eliminating the
//! last hand-spelled `module.get_function().or(add_function)` pattern
//! in the codegen.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::HirCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirExpr, TypeId};
use inkwell::types::{BasicType, StructType};
use inkwell::values::{BasicValueEnum, PointerValue};

/// Allocation strategy chosen at lowering time. The four kinds
/// correspond one-to-one with the HIR variants `HeapAlloc`,
/// `StackAlloc`, `ArenaAlloc`, `SharedAlloc`.
#[derive(Clone, Copy, Debug)]
pub(super) enum AllocKind {
    /// `build_malloc` — LLVM `call ptr @malloc(i64 sizeof(T))`.
    Heap,
    /// `build_alloca` — stack slot in the current function's entry frame.
    Stack,
    /// `axle_arena_allocate(sizeof(T))` runtime call — freed when
    /// the arena resets.
    Arena,
    /// `axle_shared_alloc(sizeof(T))` runtime call — prepends a
    /// refcount header and returns the user-visible payload ptr.
    Shared,
}

/// Fluent builder: pick the `AllocKind`, pass a `TypeId`, then
/// `.build(&args)` to get a `BasicValueEnum` pointer value. The
/// builder allocates, zero-inits, and invokes the registered
/// constructor (if any) in one pass.
pub(super) struct HirAllocBuilder<'cg, 'ctx, 'hir> {
    cg: &'cg mut HirCodegen<'ctx, 'hir>,
    kind: AllocKind,
    ty: TypeId,
}

impl<'cg, 'ctx, 'hir> HirAllocBuilder<'cg, 'ctx, 'hir> {
    pub(super) fn new(
        cg: &'cg mut HirCodegen<'ctx, 'hir>,
        kind: AllocKind,
        ty: TypeId,
    ) -> Self {
        Self { cg, kind, ty }
    }

    /// Allocate, zero-init, invoke ctor if registered. Returns the
    /// pointer as a `BasicValueEnum::PointerValue`.
    pub(super) fn build(
        self,
        args: &[HirExpr],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let Self { cg, kind, ty } = self;
        let st = resolve_struct_type(cg, ty)?;
        let ptr = match kind {
            AllocKind::Heap => {
                let p = cg
                    .builder
                    .build_malloc(st.as_basic_type_enum(), labels::LL_HEAP_ALLOC)?;
                cg.emit_memset_zero(p, st)?;
                p
            }
            AllocKind::Stack => {
                let p = cg
                    .builder
                    .build_alloca(st.as_basic_type_enum(), labels::LL_STACK_ALLOC)?;
                cg.emit_memset_zero(p, st)?;
                p
            }
            AllocKind::Arena => runtime_alloc(cg, st, symbol::ARENA_ALLOCATE, labels::LL_ARENA_ALLOC)?,
            AllocKind::Shared => runtime_alloc(cg, st, symbol::SHARED_ALLOC, labels::LL_SHARED_ALLOC)?,
        };
        invoke_ctor(cg, ty, ptr, args)?;
        Ok(ptr.into())
    }
}

// ── Public entry points — each variant is a single `.build(…)` delegation.

/// `new Foo(args)` — heap allocation via `@llvm.malloc`.
///
/// Stdlib handle classes short-circuit the allocator entirely: the
/// native FFI's `_new(args)` returns a registry i32, which IS the
/// class instance at the LLVM level. No struct is allocated.
pub(super) fn heap_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if cg.hir.stdlib_handle_classes.contains(&ty) {
        return stdlib_handle_new(cg, ty, args);
    }
    HirAllocBuilder::new(cg, AllocKind::Heap, ty).build(args)
}

/// `new Foo(args)` for a stdlib handle class — emit a direct call
/// to the registered `__axle_stdlib_<module>_<Class>_new(args)` FFI
/// and return its i32 result as the class instance value.
fn stdlib_handle_new<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let class_name = match cg.hir.types.get(ty.0 as usize).map(|(_, d)| d) {
        Some(axle_hir::HirTypeDef::Class { name, .. }) => name.clone(),
        _ => {
            return Err(CodegenError::Internal {
                message: format!("stdlib handle TypeId({}) is not a class", ty.0),
            });
        }
    };
    // Resolve the `_new` native function by FunctionId via the
    // class's method table — `stdlib_class::synthesize` registers
    // it there under the `new` key.
    let new_fid = find_method(cg, ty, "new").ok_or_else(|| CodegenError::Internal {
        message: format!(
            "stdlib class `{}` has no `_new` ctor registered in its method table",
            class_name
        ),
    })?;
    let fn_val = cg.resolve_function(new_fid)?;

    let mut lowered: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(args.len());
    for a in args {
        lowered.push(cg.lower_expr(a)?.into());
    }
    let site = cg
        .builder
        .build_call(fn_val, &lowered, "stdlib_handle_new")?;
    site.try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "stdlib handle `_new` must return an i32".into(),
        })
}

fn find_method<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    class: TypeId,
    method: &str,
) -> Option<axle_hir::FunctionId> {
    let def = cg.hir.types.get(class.0 as usize).map(|(_, d)| d)?;
    let methods = match def {
        axle_hir::HirTypeDef::Class { methods, .. } => methods,
        _ => return None,
    };
    methods.iter().copied().find(|&fid| {
        cg.hir
            .functions
            .get(fid.0 as usize)
            .map(|f| {
                // Mangled names shaped `__axle_stdlib_<module>_<Class>_<method>`.
                f.name.ends_with(&format!("_{}", method))
            })
            .unwrap_or(false)
    })
}

/// `stack Foo(args)` — stack slot via LLVM `alloca`.
pub(super) fn stack_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    HirAllocBuilder::new(cg, AllocKind::Stack, ty).build(args)
}

/// `arena Foo(args)` — arena-scoped runtime allocation.
pub(super) fn arena_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    HirAllocBuilder::new(cg, AllocKind::Arena, ty).build(args)
}

/// `shared Foo(args)` — refcounted runtime allocation.
pub(super) fn shared_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    HirAllocBuilder::new(cg, AllocKind::Shared, ty).build(args)
}

// ── Private helpers ────────────────────────────────────────────────

fn resolve_struct_type<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    ty: TypeId,
) -> Result<StructType<'ctx>, CodegenError> {
    cg.type_mapper.user_type(ty.0).ok_or_else(|| CodegenError::Internal {
        message: format!("struct layout for TypeId({}) missing", ty.0),
    })
}

/// Declare-or-reuse a runtime allocator that takes `i64 size` and
/// returns `ptr`, invoke it, zero the payload, return the pointer.
fn runtime_alloc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    st: StructType<'ctx>,
    runtime_sym: &str,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let size = st.size_of().ok_or_else(|| CodegenError::Internal {
        message: format!("cannot compute sizeof({:?}) for runtime alloc", st),
    })?;
    let i64_ty = cg.context.i64_type();
    let size_i64 = cg
        .builder
        .build_int_z_extend_or_bit_cast(size, i64_ty, labels::LL_ALLOC_SIZE)?;
    let ptr_ret = cg.context.ptr_type(inkwell::AddressSpace::default()).as_basic_type_enum();
    let ret = RuntimeCall::new(cg, runtime_sym, RuntimeReturn::Basic(ptr_ret))
        .arg_int(size_i64)
        .build(label)?;
    let ptr = ret
        .ok_or_else(|| CodegenError::Internal {
            message: format!("runtime allocator `{}` returned void", runtime_sym),
        })?
        .into_pointer_value();
    cg.emit_memset_zero(ptr, st)?;
    Ok(ptr)
}

/// Invoke `T::__ctor(ptr, args…)` if the type has a registered constructor.
fn invoke_ctor<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: PointerValue<'ctx>,
    args: &[HirExpr],
) -> Result<(), CodegenError> {
    if let Some(&ctor_idx) = cg.constructors.get(&ty.0) {
        let ctor = cg.functions[ctor_idx];
        let mut lowered: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
            Vec::with_capacity(args.len() + 1);
        lowered.push(ptr.into());
        for a in args {
            lowered.push(cg.lower_expr(a)?.into());
        }
        cg.builder.build_call(ctor, &lowered, labels::LL_CTOR_CALL)?;
    }
    Ok(())
}
