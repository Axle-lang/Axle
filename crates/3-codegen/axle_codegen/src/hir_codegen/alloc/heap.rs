//! Heap / stack / arena / shared allocation lowering.
//!
//! Every `new T(args)` HIR site (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` /
//! `SharedAlloc`) takes one of the four public entry points below, which share
//! a three-phase pipeline:
//!
//! 1. **Allocate storage** (variant-specific) — `malloc`, entry-block `alloca`,
//!    inlined arena bump, or `axle_shared_alloc`.
//! 2. **Initialise storage** — `memset 0` unless sema's `ctor_inits_all` flag
//!    (`axle_sema::hir_analyses::ctor_init`) proved every field is ctor-written.
//! 3. **Stamp the RTTI tag and invoke the user ctor** — write the most-derived
//!    class's runtime tag at the `__type_id` slot (leading for a polymorphic
//!    class, trailing for a throwable one, absent for a monomorphic one; see
//!    `rtti_tag`), then call `T::__ctor(self, args…)` if registered, so the ctor
//!    body sees a real tag. `rtti_tag` owns the number; the stamp only says
//!    *whose*.
//!
//! Stdlib *handle classes* bypass the pipeline: their LLVM value is the `i64`
//! registry pointer returned by the native `<Class>_new` FFI, not a struct
//! address — see [`stdlib_handle_new`].

use axle_common::abi::symbol;
use axle_hir::{HirExpr, HirTypeDef, TypeId, UnwindReplay};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Int, Pointer, Value};
use axle_codegen_kernel::types::StructRepr;

pub(in crate::hir_codegen) use super::site::AllocSite;
use super::{arena_alloc, arena_finalizer};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::args;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::{exceptions, read, ProgramCodegen};
use crate::labels;

// ─────────────────────────────────────────────────────────────────
// Public entry points
// ─────────────────────────────────────────────────────────────────

/// `new Foo(args)` on the heap, through the checked `malloc` door.
///
/// Stdlib handle classes skip the allocator: the native `_new(args)` returns an
/// `i64` raw pointer (the address of the `Box`ed Rust value), which IS the class
/// instance at the LLVM level.
pub(in crate::hir_codegen) fn heap_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    if cg.is_stdlib_handle(site.ty) {
        return stdlib_handle_new(cg, site.ty, site.args);
    }
    lower_alloc(cg, AllocKind::Heap, site)
}

/// `stack Foo(args)` — stack slot via LLVM `alloca` in the entry block.
pub(in crate::hir_codegen) fn stack_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    lower_alloc(cg, AllocKind::Stack, site)
}

/// `arena Foo(args)`: arena-scoped allocation, bump-inlined into the caller's
/// IR (see [`super::arena_inline`]).
pub(in crate::hir_codegen) fn arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    lower_alloc(cg, AllocKind::Arena, site)
}

/// `shared Foo(args)`: refcounted allocation via `axle_shared_alloc`, which
/// prepends the refcount header and returns the payload pointer.
pub(in crate::hir_codegen) fn shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    lower_alloc(cg, AllocKind::Shared, site)
}

// ─────────────────────────────────────────────────────────────────
// Pipeline core
// ─────────────────────────────────────────────────────────────────

/// One variant per HIR allocation node: `HeapAlloc`, `StackAlloc`,
/// `ArenaAlloc`, `SharedAlloc`.
#[derive(Clone, Copy, Debug)]
enum AllocKind {
    Heap,
    Stack,
    Arena,
    Shared,
}

/// The allocation pipeline for a class instance: [`allocate_storage`], then
/// [`construct_into`] (zero-init, constructor, RTTI tag), the same body a write
/// to an inlined field runs.
fn lower_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let st = cg.resolve_struct_type(site.ty)?;
    let ptr = allocate_storage(cg, kind, st)?;
    // No post-alloc OOM poll on any tier: the heap and arena doors abort on a
    // refused allocation and `axle_shared_alloc` aborts in the runtime. A
    // throwing *ctor* is polled in `construct_into`.
    let finalizer = site.finalizer;
    construct_into(cg, ptr, st, site)?;
    // After the constructor, so a throw never leaves a half-built object listed
    // (see `arena_finalizer::emit_push`).
    if let Some(dtor) = finalizer {
        arena_finalizer::emit_push(cg, ptr, dtor)?;
    }
    Ok(ptr.into())
}

/// Constructs a class instance into storage the caller already owns (phases 2
/// and 3 only).
///
/// The caller is a write to a field sema folded into its parent
/// (`inline_fields`): the sub-object's storage is a GEP into the parent, and
/// the same sequence over it keeps an inlined child indistinguishable from a
/// separately allocated one.
pub(in crate::hir_codegen) fn construct_in_place<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dest: Pointer<'ctx>,
    site: AllocSite<'_>,
) -> Result<(), CodegenError> {
    let st = cg.resolve_struct_type(site.ty)?;
    construct_into(cg, dest, st, site)
}

/// Phases 2 and 3 over existing storage: zero-init when sema did not prove the
/// ctor writes every field, the RTTI tag, then the ctor.
///
/// Two orderings are load-bearing.
///
/// **The tag is stamped before the constructor runs.** The constructor body can
/// observe the tag through an `is` check or by passing `self` to a trait-typed
/// parameter, whose dispatch switches on it; a later write would be read as
/// uninitialised (or zero after the memset). The stamp names the most-derived
/// class and a `super(...)` chain writes no tag, so one store before the chain is
/// final and a base constructor sees the object's real class.
///
/// **The constructor's arguments are evaluated before the storage is touched.**
/// Over a fresh allocation the order is unobservable; over live storage it
/// decides the result: `self.a = new Wrap(self.a.value + 1)` reads the bytes the
/// zero-init is about to clear. One body serves both, since the correct order
/// costs the fresh path nothing.
fn construct_into<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    st: StructRepr<'ctx>,
    site: AllocSite<'_>,
) -> Result<(), CodegenError> {
    let ty = site.ty;
    // When sema's `ctor_inline` spliced the ctor body in as field-init
    // statements, only the call is elided (it would double-construct); zero-init
    // and the RTTI stamp apply.
    let call = match site
        .ctor
        .emits_call()
        .then(|| resolve_ctor(cg, site))
        .flatten()
    {
        Some(fid) => Some((
            fid,
            args::lower_args_prepended(cg, ptr.into(), site.args, args::ArgProofs::NoCarrier)?,
        )),
        None => None,
    };
    if read::class::needs_zero_init(cg, ty) {
        cg.emit_memset_zero(ptr, st)?;
    }
    if is_class(cg, ty) {
        stamp_type_id(cg, ty, ptr, st)?;
    }
    if let Some((fid, lowered)) = call {
        call_ctor(cg, fid, &lowered, site.unwind)?;
    }
    Ok(())
}

/// The raw payload pointer for `kind`; zero-init and the ctor are the caller's.
fn allocate_storage<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    st: StructRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    match kind {
        // The shared choke point attaches the alignment and byte-count claims.
        AllocKind::Heap => cg.emit_struct_malloc(st),
        AllocKind::Stack => Ok(cg.entry_slot(st.into(), labels::LL_STACK_ALLOC)?.ptr()),
        AllocKind::Arena => emit_arena_alloc(cg, st),
        AllocKind::Shared => emit_shared_alloc(cg, st),
    }
}

/// Arena storage for `st`; the IR shape is [`arena_alloc::emit_arena_alloc`]'s.
fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let size_i64 = struct_size_i64(cg, st)?;
    // The object's own ABI alignment, not a blanket `ARENA_ALIGN`, so small
    // leaves pack densely; `emit_arena_alloc` clamps it.
    let align = cg.abi_layout().abi_alignment(st);
    arena_alloc::emit_arena_alloc(cg, size_i64, align)
}

/// `call ptr @axle_shared_alloc(i64 sizeof(T))`: the runtime prepends the
/// refcount header and returns the payload.
fn emit_shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let size_i64 = struct_size_i64(cg, st)?;
    let ret = RuntimeCall::new(cg, symbol::SHARED_ALLOC)
        .arg(size_i64)
        .build(labels::LL_SHARED_ALLOC)?;
    let ptr = downcast::expect_ptr(
        ret.ok_or_else(|| internal_err(msg::runtime_alloc_void(symbol::SHARED_ALLOC)))?,
        "shared_alloc: runtime returns the payload pointer",
    )?;
    Ok(ptr)
}

// ─────────────────────────────────────────────────────────────────
// Phase 3 — ctor invocation + RTTI tag
// ─────────────────────────────────────────────────────────────────

/// The constructor `ty` runs: the one sema stamped on the site, else (a class
/// declaring none) its nearest ancestor's, so a subclass initialises its
/// inherited fields. `None` when no class in the chain registers one.
fn resolve_ctor(cg: &ProgramCodegen<'_, '_>, site: AllocSite<'_>) -> Option<axle_hir::FunctionId> {
    site.ctor_fid.or_else(|| {
        read::class::base_chain(cg, site.ty).find_map(|t| read::class::constructor(cg, t))
    })
}

/// The constructor call over already-lowered arguments, plus the unwind check a
/// throwing ctor needs.
fn call_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ctor_fid: axle_hir::FunctionId,
    lowered: &CallArgs<'ctx>,
    unwind: UnwindReplay<'_>,
) -> Result<(), CodegenError> {
    let ctor = cg.resolve_function(ctor_fid)?;
    cg.ir().call(ctor, lowered, labels::LL_CTOR_CALL)?;
    if cg.callee_may_throw(ctor_fid) {
        // The allocation's unwind edge carries sema's owned-local cleanup list,
        // as a throwing call's does.
        exceptions::emit_polled_unwind_check(cg, unwind)?;
    }
    Ok(())
}

/// Stamps the most-derived class's runtime tag into its `__type_id` slot (placed
/// by `decl_types::declare_all`, valued by `rtti_tag`). Runs before the
/// constructor, see [`construct_into`].
fn stamp_type_id<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: Pointer<'ctx>,
    st: StructRepr<'ctx>,
) -> Result<(), CodegenError> {
    cg.stamp_tag(st, ptr, ty)
}

// ─────────────────────────────────────────────────────────────────
// Stdlib handle bypass
// ─────────────────────────────────────────────────────────────────

/// `new Foo(args)` for a stdlib handle class: a direct call to the registered
/// `__axle_stdlib_<module>_<Class>_new`, whose `i64` result is the instance. No
/// struct, ctor or RTTI stamp: the runtime owns the object's lifecycle.
fn stdlib_handle_new<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let class_name: &str = match cg.type_def(ty) {
        Some(HirTypeDef::Class { name, .. }) => name.as_str(),
        _ => return Err(internal_err(msg::stdlib_handle_not_class(ty))),
    };
    // The pass that synthesised the class nominates the ctor: a spelling test
    // cannot tell apart methods whose mangled symbols end alike.
    let new_fid = read::class::handle_ctor(cg, ty)
        .ok_or_else(|| internal_err(msg::stdlib_class_no_new_ctor(class_name)))?;
    let fn_val = cg.resolve_function(new_fid)?;

    let lowered = args::lower_args(cg, args, args::ArgProofs::NoCarrier)?;
    let site = cg
        .ir()
        .call(fn_val, &lowered, labels::LL_STDLIB_HANDLE_NEW)?;
    cg.call_basic_value(site, "stdlib handle `_new` must return an i64")
}

// ─────────────────────────────────────────────────────────────────
// Small helpers
// ─────────────────────────────────────────────────────────────────

/// `sizeof(st)` as the `i64` the arena and shared allocators take, via
/// [`ProgramCodegen::struct_alloc_size_i64`].
fn struct_size_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructRepr<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    cg.struct_alloc_size_i64(st)
}

/// Whether `ty` is a class, the only kind [`stamp_type_id`] can apply to.
/// Structs, enums, traits and aliases are not.
fn is_class(cg: &ProgramCodegen, ty: TypeId) -> bool {
    cg.class_def(ty).is_some()
}
