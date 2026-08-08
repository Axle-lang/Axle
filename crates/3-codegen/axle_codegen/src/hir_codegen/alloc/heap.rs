//! Heap / stack / arena / shared allocation lowering.
//!
//! Every `new T(args)` HIR site (`HeapAlloc` / `StackAlloc` /
//! `ArenaAlloc` / `SharedAlloc`) goes through one of the four
//! public entry points below. They all share the same three-phase
//! pipeline:
//!
//! 1. **Allocate storage** (variant-specific) — `malloc`, entry-block
//!    `alloca`, inlined arena bump, or `axle_shared_alloc`.
//! 2. **Initialise storage** — `memset 0` unless sema's
//!    `ctor_inits_all` flag (`axle_sema::analysis::ctor_init`)
//!    proved every field is written by the ctor body.
//! 3. **Invoke the user ctor and stamp the RTTI tag** — call
//!    `T::__ctor(self, args…)` if registered, then write the
//!    most-derived `TypeId.0` at the `__type_id` slot (leading for a
//!    normal class, trailing for a throwable one — see
//!    `rtti_tag`/`decl_types`) so the dispatch chain sees the concrete
//!    runtime class.
//!
//! Stdlib *handle classes* bypass the whole pipeline: their LLVM
//! value is the `i64` registry pointer returned by the native
//! `<Class>_new` FFI, not a struct address — see
//! [`stdlib_handle_new`].

use super::ProgramCodegen;
use super::{arena_alloc, exceptions};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::args;
use crate::labels;
use axle_codegen_kernel::expect_ptr;
use axle_hir::{CtorDisposition, HirAllocation, HirExpr, HirNodeId, HirTypeDef, TypeId};
use inkwell::types::{BasicType, StructType};
use inkwell::values::{BasicValueEnum, PointerValue};

// ─────────────────────────────────────────────────────────────────
// Public entry points
// ─────────────────────────────────────────────────────────────────

/// One `new T(args)` site: the class, its constructor arguments, whether
/// the constructor call is still owed here, and the node id the post-ctor
/// unwind edge is keyed on.
///
/// The four fields travel together through the whole allocation pipeline
/// (CONV-014), and grouping them keeps `ctor` next to the `args` it governs
/// instead of trailing as a fifth positional.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct AllocSite<'a> {
    /// The class being constructed.
    pub ty: TypeId,
    /// The constructor arguments, in source order.
    pub args: &'a [HirExpr],
    /// Whether the constructor still has to be invoked here. Read off
    /// [`HirAllocation::ctor`] — never re-derived from the shape of the
    /// statements that follow the allocation.
    pub ctor: CtorDisposition,
    /// The node id the post-ctor unwind edge reads its cleanups under.
    pub unwind_id: HirNodeId,
}

impl<'a> AllocSite<'a> {
    /// The site described by an allocation payload, carrying its stamped
    /// constructor disposition.
    pub(in crate::hir_codegen) fn new(a: &'a HirAllocation, unwind_id: HirNodeId) -> Self {
        Self {
            ty: a.ty,
            args: &a.args,
            ctor: a.ctor,
            unwind_id,
        }
    }

    /// A site whose HIR node carries no splice disposition — an arena
    /// allocation, or a bare `Foo(args)` call expression. Neither is ever
    /// spliced, so the constructor is invoked.
    pub(in crate::hir_codegen) fn invoked(
        ty: TypeId,
        args: &'a [HirExpr],
        unwind_id: HirNodeId,
    ) -> Self {
        Self {
            ty,
            args,
            ctor: CtorDisposition::Invoked,
            unwind_id,
        }
    }
}

/// `new Foo(args)` — heap allocation via `@llvm.malloc`.
///
/// Stdlib handle classes short-circuit the allocator entirely: the
/// native FFI's `_new(args)` returns an `i64` raw pointer (the
/// address of the heap-`Box`ed Rust value), which IS the class
/// instance at the LLVM level. No struct is allocated.
pub(in crate::hir_codegen) fn heap_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if cg.is_stdlib_handle(site.ty) {
        return stdlib_handle_new(cg, site.ty, site.args);
    }
    lower_alloc(cg, AllocKind::Heap, site)
}

/// `stack Foo(args)` — stack slot via LLVM `alloca` in the entry block.
pub(in crate::hir_codegen) fn stack_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    lower_alloc(cg, AllocKind::Stack, site)
}

/// `arena Foo(args)` — arena-scoped allocation. The fast path
/// (bump-pointer in the active chunk) is inlined into the caller's
/// IR; the Rust runtime is only called on chunk overflow. See
/// [`super::arena_inline`].
pub(in crate::hir_codegen) fn arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    lower_alloc(cg, AllocKind::Arena, site)
}

/// `shared Foo(args)` — refcounted allocation via
/// `axle_shared_alloc`. The runtime prepends a 16-byte refcount
/// header; the returned pointer is the user-visible payload.
pub(in crate::hir_codegen) fn shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    lower_alloc(cg, AllocKind::Shared, site)
}

// ─────────────────────────────────────────────────────────────────
// Pipeline core
// ─────────────────────────────────────────────────────────────────

/// Allocation strategy chosen at lowering time. Maps one-to-one
/// with the HIR variants `HeapAlloc` / `StackAlloc` / `ArenaAlloc`
/// / `SharedAlloc`.
#[derive(Clone, Copy, Debug)]
enum AllocKind {
    Heap,
    Stack,
    Arena,
    Shared,
}

/// Run the three-phase allocation pipeline for a class instance.
/// Phase split keeps each step short and independently testable:
///
/// 1. [`allocate_storage`] — variant-specific, returns the raw `ptr`.
/// 2. `emit_memset_zero` — gated by [`needs_zero_init`].
/// 3. [`invoke_ctor`] + [`stamp_type_id`] — order matters: the
///    derived-class RTTI tag must overwrite whatever the base-class
///    ctor stamped, so we always write it AFTER the ctor returns.
fn lower_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    site: AllocSite<'_>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ty = site.ty;
    let st = cg.resolve_struct_type(ty)?;
    let ptr = allocate_storage(cg, kind, st)?;
    // No post-alloc OOM poll on any tier: `axle_shared_alloc` aborts on
    // out-of-memory (`handle_alloc_error`, like `Box`/`Rc` and the arena
    // big-alloc path), so the allocation can no longer throw — which also
    // lets it fold in and inline as a native-IR leaf. A throwing *ctor* is
    // still polled after `invoke_ctor` below.
    if needs_zero_init(cg, ty) {
        cg.emit_memset_zero(ptr, st)?;
    }
    // When sema's `ctor_inline` pass spliced the constructor body in as
    // explicit field-init statements right after this allocation, the
    // ctor already runs at the site — re-invoking it here would
    // double-construct. The alloca / zero-init / RTTI stamp still apply;
    // only the ctor call is elided. (`args` is emptied by that pass, so
    // the skip is also arg-free.) The disposition rides the allocation
    // node, so a spliced site that inlining or monomorphisation copies
    // keeps it instead of constructing the object a second time.
    if site.ctor.emits_call() {
        invoke_ctor(cg, ty, ptr, site.args, site.unwind_id)?;
    }
    if is_class(cg, ty) {
        stamp_type_id(cg, ty, ptr, st)?;
    }
    Ok(ptr.into())
}

/// Dispatch on [`AllocKind`] to the matching LLVM emission pattern.
/// Each branch returns the raw payload pointer; zero-init and ctor
/// invocation are handled uniformly by the caller.
fn allocate_storage<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    st: StructType<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match kind {
        // Through the shared `malloc(i64)` choke point, not inkwell's
        // `build_malloc` (which auto-declares `malloc` with a divergent
        // 32-bit size type that collides with the array path's i64 call).
        AllocKind::Heap => cg.emit_struct_malloc(st),
        AllocKind::Stack => cg.build_entry_alloca(st.as_basic_type_enum(), labels::LL_STACK_ALLOC),
        AllocKind::Arena => emit_arena_alloc(cg, st),
        AllocKind::Shared => emit_shared_alloc(cg, st),
    }
}

/// Inlined arena bump-pointer + slow-path branch. See
/// [`super::arena_inline::emit_arena_alloc`] for the IR shape.
fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructType<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let size_i64 = struct_size_i64(cg, st)?;
    // Bump-align to the object's own ABI alignment, not a blanket 16: a
    // `{ i64 }` leaf packs at 8-byte stride, halving the arena's memory
    // traffic. `arena_inline` clamps to `ARENA_ALIGN`, the maximum the
    // chunk base guarantees.
    let align = cg.abi_layout().abi_alignment(&st.as_basic_type_enum());
    arena_alloc::emit_arena_alloc(cg, size_i64, align)
}

/// `call ptr @axle_shared_alloc(i64 sizeof(T))` — refcount header
/// prepended by the runtime; the returned pointer is the payload.
fn emit_shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructType<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    use super::runtime_call::{RuntimeCall, RuntimeReturn};
    use axle_common::abi::fn_name;

    let size_i64 = struct_size_i64(cg, st)?;
    let ptr_ret = cg.opaque_ptr_type().as_basic_type_enum();
    // Resolve through the one role→symbol table (CONV-005) so the shared
    // allocator matches the `axle_shared_free` the scope-exit drop emits.
    let alloc_sym = cg.abi().resolve_runtime(fn_name::SHARED_ALLOC)?;
    let ret = RuntimeCall::new(cg, &alloc_sym, RuntimeReturn::Basic(ptr_ret))
        .arg_int(size_i64)
        .build(labels::LL_SHARED_ALLOC)?;
    let ptr = expect_ptr(
        ret.ok_or_else(|| internal_err(msg::runtime_alloc_void(&alloc_sym)))?,
        "shared_alloc: runtime returns the payload pointer",
    )?;
    Ok(ptr)
}

// ─────────────────────────────────────────────────────────────────
// Phase 2 — zero init
// ─────────────────────────────────────────────────────────────────

/// `true` iff the fresh allocation needs a pre-ctor `memset(self, 0)`.
///
/// The decision is made once by sema's `analysis::zero_init` pass and
/// stamped on [`axle_hir::HirProgram::requires_zero_init`], keyed by
/// the allocated `TypeId`. Codegen reads the map (CONV-001) rather than
/// re-combining the `constructors` index with `ctor_inits_all`.
///
/// An absent key reads as `true` (memset required) — the conservative
/// value the analysis also stamps for types with no ctor or a ctor that
/// doesn't provably initialise every field.
fn needs_zero_init(cg: &ProgramCodegen, ty: TypeId) -> bool {
    cg.hir.requires_zero_init.get(&ty).copied().unwrap_or(true)
}

// ─────────────────────────────────────────────────────────────────
// Phase 3 — ctor invocation + RTTI tag
// ─────────────────────────────────────────────────────────────────

/// Invoke `T::__ctor(self, args…)` if `ty` has a registered ctor.
///
/// Constructors are user-written code and may throw — emit the
/// polling-model post-call exception check so a
/// `try { new Foo(...) } catch e : X` clause routes correctly when
/// the ctor stashes an exception. Skipped automatically by
/// [`super::exceptions::emit_post_call_unwind_check`] for ctors
/// whose `FunctionId` is absent from `program.may_throw`.
fn invoke_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: PointerValue<'ctx>,
    args: &[HirExpr],
    unwind_id: HirNodeId,
) -> Result<(), CodegenError> {
    // A subclass without its own ctor must invoke the nearest
    // ancestor's so inherited fields get initialised. Skip silently
    // when no ctor exists anywhere in the chain (`base = None` or
    // non-class type-def).
    let mut cur = Some(ty);
    let ctor_fid = loop {
        let Some(t) = cur else {
            return Ok(());
        };
        if let Some(&fid) = cg.indices.constructors.get(&t) {
            break fid;
        }
        cur = match cg.type_def(t) {
            Some(
                axle_hir::HirTypeDef::Class { base, .. }
                | axle_hir::HirTypeDef::Exception { base, .. },
            ) => *base,
            _ => None,
        };
    };
    let ctor = cg.resolve_function(ctor_fid)?;
    let lowered = args::lower_args_prepended(cg, ptr.into(), args, args::ArgProofs::None)?;
    cg.ir().call(ctor, &lowered, labels::LL_CTOR_CALL)?;
    if cg.callee_may_throw(ctor_fid) {
        // The allocating expression's node id carries sema's stamped
        // owned-local cleanup list (the drop-insertion CallIdCollector
        // records ctor-invoking alloc exprs alongside `Call`s), so a
        // throwing ctor releases the frame's live owned locals on the
        // unwind edge just like a throwing call.
        let cleanups = exceptions::cleanups_for_node(cg, unwind_id);
        exceptions::emit_post_call_unwind_check(cg, cleanups)?;
    }
    Ok(())
}

/// Stamp the most-derived `TypeId.0` at the leading `__type_id`
/// header slot prepended by `decl_types::declare_all` (index 0, owned
/// by `rtti_tag`). Called AFTER [`invoke_ctor`] so the derived class's
/// tag overwrites whatever a `super(...)` chain stamped at the same
/// slot during base-class construction.
fn stamp_type_id<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: PointerValue<'ctx>,
    st: StructType<'ctx>,
) -> Result<(), CodegenError> {
    // `lower_alloc`'s `is_class` guard already gates this call — only a
    // class carries the RTTI slot — so the tag is stamped unconditionally
    // here.
    cg.stamp_tag(st, ptr, ty)
}

// ─────────────────────────────────────────────────────────────────
// Stdlib handle bypass
// ─────────────────────────────────────────────────────────────────

/// `new Foo(args)` for a stdlib handle class: emit a direct call
/// to the registered `__axle_stdlib_<module>_<Class>_new(args)`
/// FFI and return its `i64` result (the handle pointer) as the
/// class instance value. No struct allocation, no ctor, no RTTI
/// stamp — the runtime owns the entire object lifecycle.
fn stdlib_handle_new<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    args: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Borrow rather than clone — the read uses below only need
    // shared access to `name` and `methods`, and `cg.hir` is not
    // mutated until `lower_args` / `build_call` (which take
    // `&mut cg.mcg.builder`, a disjoint field).
    let (class_name, methods): (&str, &[axle_hir::FunctionId]) = match cg.type_def(ty) {
        Some(HirTypeDef::Class { name, methods, .. }) => (name.as_str(), methods),
        _ => return Err(internal_err(msg::stdlib_handle_not_class(ty))),
    };
    // `stdlib_class::register_synthetic_ctor` appends the ctor
    // `FunctionId` last in the class's `methods` vec and names the
    // LLVM function with the mangled `_new` suffix from
    // `stdlib_naming::CTOR_METHOD_SUFFIX`. Look it up by suffix —
    // more robust than hard-coding `methods.last()`.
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

    let lowered = args::lower_args(cg, args, args::ArgProofs::None)?;
    let site = cg
        .ir()
        .call(fn_val, &lowered, labels::LL_STDLIB_HANDLE_NEW)?;
    cg.call_basic_value(site, "stdlib handle `_new` must return an i64")
}

// ─────────────────────────────────────────────────────────────────
// Small helpers
// ─────────────────────────────────────────────────────────────────

/// `sizeof(st)` as an `i64` LLVM value. The arena and shared
/// allocators both take an `i64` size; this helper centralises the
/// `size_of()` lookup + the zext-or-bitcast to keep the per-variant
/// emission functions short.
fn struct_size_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructType<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    let size = st
        .size_of()
        .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))?;
    let i64_ty = cg.context.i64_type();
    Ok(cg
        .ir()
        .int_z_extend_or_bit_cast(size, i64_ty, labels::LL_ALLOC_SIZE)?)
}

/// `true` iff `ty` is a class (and thus carries the `__type_id` RTTI
/// slot stamped by [`stamp_type_id`] — leading for a normal class,
/// trailing for a throwable one, see `rtti_tag`/`decl_types`). Structs,
/// enums, traits, aliases do not.
fn is_class(cg: &ProgramCodegen, ty: TypeId) -> bool {
    cg.class_def(ty).is_some()
}
