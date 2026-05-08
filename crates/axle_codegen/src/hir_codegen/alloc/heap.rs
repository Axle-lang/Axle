//! Heap / stack / arena / shared allocation lowering. Each
//! [`AllocKind`] picks the underlying LLVM pattern; [`build_alloc`]
//! factors out the shared "allocate → zero-init → invoke ctor"
//! sequence so the four public entry points (`heap_alloc`,
//! `stack_alloc`, `arena_alloc`, `shared_alloc`) delegate to the
//! same free function.
//!
//! Arena / shared allocator calls go through [`RuntimeCall`], which
//! takes `i64 size` and returns `ptr`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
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

/// Allocate storage for `ty`, zero-init it, and invoke the
/// registered constructor (if any). The four public entry points
/// [`heap_alloc`] / [`stack_alloc`] / [`arena_alloc`] /
/// [`shared_alloc`] all delegate here.
///
/// We skip the `memset 0` zero-init when the
/// constructor is statically known to assign every field at the
/// top level of its body (no branches, no early return). That
/// elides up to `sizeof(T)` redundant writes per allocation in
/// the hot path — `new Point(x, y)` no longer pays for a 16-byte
/// memset before the ctor overwrites the same bytes.
fn build_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = resolve_struct_type(cg, ty)?;
    let needs_zero = !ctor_initializes_all_fields(cg, ty);
    let ptr = match kind {
        AllocKind::Heap => {
            let p = cg
                .mcg
                .builder
                .build_malloc(st.as_basic_type_enum(), labels::LL_HEAP_ALLOC)?;
            if needs_zero {
                cg.emit_memset_zero(p, st)?;
            }
            p
        }
        AllocKind::Stack => {
            let p = cg.build_entry_alloca(st.as_basic_type_enum(), labels::LL_STACK_ALLOC)?;
            if needs_zero {
                cg.emit_memset_zero(p, st)?;
            }
            p
        }
        AllocKind::Arena => runtime_alloc(
            cg,
            st,
            symbol::ARENA_ALLOCATE,
            labels::LL_ARENA_ALLOC,
            needs_zero,
        )?,
        AllocKind::Shared => runtime_alloc(
            cg,
            st,
            symbol::SHARED_ALLOC,
            labels::LL_SHARED_ALLOC,
            needs_zero,
        )?,
    };
    invoke_ctor(cg, ty, ptr, args)?;
    // Stamp the RTTI tag *after* the ctor — a user-written
    // `this.__type_id = …` would have been rejected by sema (the
    // field is hidden from the user surface), but a base-class ctor
    // call (`super(...)`) has stamped its own id at this slot, so we
    // overwrite with the most-derived id last. `TypeCheck` walks the
    // hierarchy via the codegen-emitted compare chain, so the id
    // stored here is only ever the concrete runtime class.
    if matches!(
        cg.hir.types.get(ty.0 as usize).map(|(_, d)| d),
        Some(axle_hir::HirTypeDef::Class { .. })
    ) {
        stamp_type_id(cg, ty, ptr, st)?;
    }
    Ok(ptr.into())
}

/// Store the class's `TypeId.0` at the trailing `__type_id` slot
/// appended by `decl_types::declare_all`. Field index = number of
/// user-visible fields (the slot is always last).
fn stamp_type_id<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: PointerValue<'ctx>,
    st: StructType<'ctx>,
) -> Result<(), CodegenError> {
    let field_count = match cg.hir.types.get(ty.0 as usize).map(|(_, d)| d) {
        Some(axle_hir::HirTypeDef::Class { fields, .. }) => fields.len(),
        _ => return Ok(()),
    };
    let i32_ty = cg.context.i32_type();
    let tag_ptr =
        cg.mcg
            .builder
            .build_struct_gep(st, ptr, field_count as u32, labels::LL_RTTI_TAG_PTR)?;
    cg.mcg
        .builder
        .build_store(tag_ptr, i32_ty.const_int(ty.0 as u64, false))?;
    Ok(())
}

/// Conservative analysis: does the registered ctor for `ty`
/// definitely store into every declared field of `ty` along the
/// straight-line ctor body?
///
/// Returns `false` when:
/// - `ty` has no registered ctor (the user gets no init at all,
///   so memset is required to satisfy any later field read).
/// - `ty` has no fields recorded — defensive default, no point
///   skipping the memset of a 0-byte struct anyway.
/// - `ty` inherits — base-class fields aren't visible in the
///   subclass ctor body, but they still need init. Skip the opt.
/// - Any field is not unconditionally assigned at the top level
///   (branches, loops, nested calls — any of these could leave a
///   field uninitialised).
///
/// Only top-level `this.<field> = value;` statements count. This
/// rules out pathologically permissive cases (`if cond { this.x =
/// 1 }`) at the cost of missing some legitimate
/// always-initialised ctors. Acceptable: the worst case is a
/// retained memset, never UB.
fn ctor_initializes_all_fields<'ctx, 'hir>(cg: &ProgramCodegen<'ctx, 'hir>, ty: TypeId) -> bool {
    use axle_hir::{HirExprKind, HirLValue, HirStmtKind, HirTypeDef};
    let Some(&ctor_fid) = cg.indices.constructors.get(&ty) else {
        return false;
    };
    let ctor = match cg.hir.functions.get(ctor_fid.0 as usize) {
        Some(f) => f,
        None => return false,
    };
    let (field_count, has_base) = match cg.hir.types.get(ty.0 as usize).map(|(_, d)| d) {
        Some(HirTypeDef::Class { fields, base, .. }) => (fields.len(), base.is_some()),
        Some(HirTypeDef::Struct { fields, .. }) => (fields.len(), false),
        _ => return false,
    };
    if field_count == 0 || has_base {
        return false;
    }
    let mut written = vec![false; field_count];
    for stmt in &ctor.body.stmts {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            continue;
        };
        let HirExprKind::Assign(a) = &expr.kind else {
            continue;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
        } = &a.target
        else {
            continue;
        };
        if *origin != ty {
            continue;
        }
        if !matches!(receiver.kind, HirExprKind::This) {
            continue;
        }
        if let Some(slot) = written.get_mut(*index as usize) {
            *slot = true;
        }
    }
    written.iter().all(|w| *w)
}

// ── Public entry points — each variant is a single `.build(…)` delegation.

/// `new Foo(args)` — heap allocation via `@llvm.malloc`.
///
/// Stdlib handle classes short-circuit the allocator entirely: the
/// native FFI's `_new(args)` returns a registry i32, which IS the
/// class instance at the LLVM level. No struct is allocated.
pub(in crate::hir_codegen) fn heap_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if cg.is_stdlib_handle(ty) {
        return stdlib_handle_new(cg, ty, args);
    }
    build_alloc(cg, AllocKind::Heap, ty, args)
}

/// `new Foo(args)` for a stdlib handle class — emit a direct call
/// to the registered `__axle_stdlib_<module>_<Class>_new(args)` FFI
/// and return its i32 result as the class instance value.
fn stdlib_handle_new<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Borrow rather than clone — the closure below and the
    // `internal_err` call only need read access to `name` and
    // `methods`, and `cg.hir` is not mutated until `lower_args` /
    // `build_call` later (which take `&mut cg.mcg.builder`, a
    // disjoint field).
    let (class_name, methods): (&str, &[axle_hir::FunctionId]) =
        match cg.hir.types.get(ty.0 as usize).map(|(_, d)| d) {
            Some(axle_hir::HirTypeDef::Class { name, methods, .. }) => (name.as_str(), methods),
            _ => return Err(internal_err(msg::stdlib_handle_not_class(ty))),
        };
    // `stdlib_class::register_synthetic_ctor` appends the ctor
    // FunctionId last in the class's `methods` vec and names the
    // LLVM function with the mangled suffix from
    // `stdlib_naming::CTOR_METHOD_SUFFIX` ("_new"). Look it up by
    // suffix — more robust than hard-coding `methods.last()`.
    let ctor_suffix = axle_common::abi::stdlib_naming::CTOR_METHOD_SUFFIX;
    let new_fid = methods
        .iter()
        .copied()
        .find(|&fid| {
            cg.hir
                .functions
                .get(fid.0 as usize)
                .map(|f| f.name.ends_with(ctor_suffix))
                .unwrap_or(false)
        })
        .ok_or_else(|| internal_err(msg::stdlib_class_no_new_ctor(class_name)))?;
    let fn_val = cg.resolve_function(new_fid)?;

    let lowered = cg.lower_args(args)?;
    let site = cg
        .mcg
        .builder
        .build_call(fn_val, &lowered, labels::LL_STDLIB_HANDLE_NEW)?;
    cg.call_basic_value(site, "stdlib handle `_new` must return an i32")
}

/// `stack Foo(args)` — stack slot via LLVM `alloca`.
pub(in crate::hir_codegen) fn stack_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    build_alloc(cg, AllocKind::Stack, ty, args)
}

/// `arena Foo(args)` — arena-scoped runtime allocation.
pub(in crate::hir_codegen) fn arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    build_alloc(cg, AllocKind::Arena, ty, args)
}

/// `shared Foo(args)` — refcounted runtime allocation.
pub(in crate::hir_codegen) fn shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    build_alloc(cg, AllocKind::Shared, ty, args)
}

// ── Private helpers ────────────────────────────────────────────────

fn resolve_struct_type<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
) -> Result<StructType<'ctx>, CodegenError> {
    cg.mcg
        .type_mapper
        .user_type(ty.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(ty)))
}

/// Declare-or-reuse a runtime allocator that takes `i64 size` and
/// returns `ptr`, invoke it, optionally zero the payload, return the
/// pointer. `needs_zero` honours `ctor_initializes_all_fields` so
/// arena / shared allocations match the heap / stack branches —
/// previously they emitted an unconditional memset that the ctor
/// then immediately overwrote.
fn runtime_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructType<'ctx>,
    runtime_sym: &str,
    label: &str,
    needs_zero: bool,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let size = st
        .size_of()
        .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))?;
    let i64_ty = cg.context.i64_type();
    let size_i64 =
        cg.mcg
            .builder
            .build_int_z_extend_or_bit_cast(size, i64_ty, labels::LL_ALLOC_SIZE)?;
    let ptr_ret = cg.opaque_ptr_type().as_basic_type_enum();
    let ret = RuntimeCall::new(cg, runtime_sym, RuntimeReturn::Basic(ptr_ret))
        .arg_int(size_i64)
        .build(label)?;
    let ptr = ret
        .ok_or_else(|| internal_err(msg::runtime_alloc_void(runtime_sym)))?
        .into_pointer_value();
    if needs_zero {
        cg.emit_memset_zero(ptr, st)?;
    }
    Ok(ptr)
}

/// Invoke `T::__ctor(ptr, args…)` if the type has a registered constructor.
///
/// Constructors are user-written code and may throw — emit the
/// polling-model post-call exception check so a `try { new Foo(...) }
/// catch (X)` clause routes correctly when the ctor stashes an
/// exception. Skipped automatically by `emit_post_call_unwind_check`
/// for ctors whose `FunctionId` is absent from `program.may_throw`.
fn invoke_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: PointerValue<'ctx>,
    args: &[HirExpr],
) -> Result<(), CodegenError> {
    if let Some(&ctor_fid) = cg.indices.constructors.get(&ty) {
        let ctor = cg.mcg.functions[ctor_fid.0 as usize];
        let lowered = cg.lower_args_prepended(ptr.into(), args)?;
        cg.mcg
            .builder
            .build_call(ctor, &lowered, labels::LL_CTOR_CALL)?;
        // Constructors live in `program.functions` like any other
        // user fn — consult `may_throw` to decide whether the
        // post-call check is needed. Pure ctors (e.g. `constructor(x:
        // i32) { this.x = x }`) get no instrumentation.
        if cg.callee_may_throw(ctor_fid) {
            super::exceptions::emit_post_call_unwind_check(cg)?;
        }
    }
    Ok(())
}
