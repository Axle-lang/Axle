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
//!    class's runtime tag at the `__type_id` slot (leading for a normal class,
//!    trailing for a throwable one — see `rtti_tag`/`decl_types`), then call
//!    `T::__ctor(self, args…)` if registered, so the ctor body sees a real tag.
//!    `rtti_tag` owns the number; the stamp only says *whose*.
//!
//! Stdlib *handle classes* bypass the pipeline: their LLVM value is the `i64`
//! registry pointer returned by the native `<Class>_new` FFI, not a struct
//! address — see [`stdlib_handle_new`].

use axle_common::abi::fn_name;
use axle_hir::{HirExpr, HirTypeDef, TypeId, UnwindReplay};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Int, Pointer, Value};
use axle_codegen_kernel::types::StructRepr;

use super::runtime_call::RuntimeCall;
pub(in crate::hir_codegen) use super::site::AllocSite;
use super::{arena_alloc, arena_finalizer, exceptions, ProgramCodegen};
use crate::abi_resolver::runtime_symbol;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::args;
use crate::hir_codegen::read;
use crate::labels;

// ─────────────────────────────────────────────────────────────────
// Public entry points
// ─────────────────────────────────────────────────────────────────

/// `new Foo(args)` — heap allocation via `@llvm.malloc`.
///
/// Stdlib handle classes short-circuit the allocator entirely: the
/// native FFI's `_new(args)` returns an `i64` raw pointer (the
/// address of the heap-`Box`ed Rust value), which IS the class
/// instance at the LLVM level. No struct is allocated.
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

/// `arena Foo(args)` — arena-scoped allocation. The fast path
/// (bump-pointer in the active chunk) is inlined into the caller's
/// IR; the Rust runtime is only called on chunk overflow. See
/// [`super::arena_inline`].
pub(in crate::hir_codegen) fn arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    lower_alloc(cg, AllocKind::Arena, site)
}

/// `shared Foo(args)` — refcounted allocation via
/// `axle_shared_alloc`. The runtime prepends a 16-byte refcount
/// header; the returned pointer is the user-visible payload.
pub(in crate::hir_codegen) fn shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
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

/// Run the allocation pipeline for a class instance: take the storage, then
/// build into it.
///
/// 1. [`allocate_storage`] — variant-specific, returns the raw `ptr`.
/// 2. [`construct_into`] — zero-init, constructor, RTTI tag. The same body a
///    write to an inlined field runs, which is what keeps a sub-object and a
///    separately allocated object indistinguishable.
fn lower_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let st = cg.resolve_struct_type(site.ty)?;
    let ptr = allocate_storage(cg, kind, st)?;
    // No post-alloc OOM poll on any tier: `malloc` and the arena's slow path
    // answer null and `axle_shared_alloc` aborts in the runtime
    // (`handle_alloc_error`, like `Box`/`Rc`, which also lets it inline as a
    // native-IR leaf). A throwing *ctor* is polled in `construct_into`.
    let finalizer = site.finalizer;
    construct_into(cg, ptr, st, site)?;
    // Registered **after** the constructor: the rewind walks the list and runs
    // each destructor over its object, so an entry filed ahead of construction
    // would name storage a throw could leave half-built. The unwind edge inside
    // `construct_into` propagates before reaching here.
    if let Some(dtor) = finalizer {
        arena_finalizer::emit_push(cg, ptr, dtor)?;
    }
    Ok(ptr.into())
}

/// Construct a class instance **into storage the caller already owns** —
/// phases 2 and 3 of the pipeline, with phase 1 skipped because there is
/// nothing to allocate.
///
/// The one caller is a write to a field sema folded into its parent
/// (`inline_fields`): the sub-object's storage is a GEP into the parent, and
/// running the very same sequence over it is what makes an inlined child
/// indistinguishable from a separately allocated one. No allocation precedes
/// it — that is the saving.
pub(in crate::hir_codegen) fn construct_in_place<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dest: Pointer<'ctx>,
    site: AllocSite<'_>,
) -> Result<(), CodegenError> {
    let st = cg.resolve_struct_type(site.ty)?;
    construct_into(cg, dest, st, site)
}

/// Phases 2 and 3 over storage that exists: zero-init when sema did not prove
/// the ctor writes every field, the RTTI tag, then the ctor itself.
///
/// Two orderings are load-bearing, for different reasons.
///
/// **The tag is stamped before the constructor runs.** The constructor body
/// holds `self` and can observe the tag through an `is` check or by handing
/// `self` to a trait-typed parameter, whose dispatch switches on it; a tag
/// written afterwards would be read as uninitialised memory (or as zero after
/// the memset). The stamp names the most-derived class and a `super(...)` chain
/// is an ordinary constructor call that writes no tag, so one store before the
/// chain is final: nothing later needs to overwrite it, and a base constructor
/// sees the object's real class.
///
/// **The constructor's arguments are evaluated before the storage is touched.**
/// Over a fresh allocation that is unobservable — nobody can read memory the
/// allocator just handed out, so memset-then-args and args-then-memset are the
/// same program. Over storage that is already live it is the difference between
/// right and wrong: `self.a = new Wrap(self.a.value + 1)` reads the very bytes
/// the zero-init is about to clear, and the other order reads zero. One body
/// rather than two orderings, because the correct one costs the fresh path
/// nothing and a second body is where the two would drift.
fn construct_into<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    st: StructRepr<'ctx>,
    site: AllocSite<'_>,
) -> Result<(), CodegenError> {
    let ty = site.ty;
    // When sema's `ctor_inline` pass spliced the ctor body in as field-init
    // statements after this allocation, re-invoking it would double-construct,
    // so only the ctor call is elided; the alloca / zero-init / RTTI stamp still
    // apply. The disposition rides the allocation node, so a copied site keeps it.
    let call = match site
        .ctor
        .emits_call()
        .then(|| resolve_ctor(cg, site))
        .flatten()
    {
        Some(fid) => Some((
            fid,
            args::lower_args_prepended(cg, ptr.into(), site.args, args::ArgProofs::None)?,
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

/// Dispatch on [`AllocKind`] to the matching LLVM emission pattern.
/// Each branch returns the raw payload pointer; zero-init and ctor
/// invocation are handled uniformly by the caller.
fn allocate_storage<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    st: StructRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    match kind {
        // Through the shared choke point, so the struct allocation carries
        // the same alignment and byte-count claims the array path attaches.
        AllocKind::Heap => cg.emit_struct_malloc(st),
        AllocKind::Stack => Ok(cg.entry_slot(st.into(), labels::LL_STACK_ALLOC)?.ptr()),
        AllocKind::Arena => emit_arena_alloc(cg, st),
        AllocKind::Shared => emit_shared_alloc(cg, st),
    }
}

/// Inlined arena bump-pointer + slow-path branch. See
/// [`super::arena_inline::emit_arena_alloc`] for the IR shape.
fn emit_arena_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let size_i64 = struct_size_i64(cg, st)?;
    // Bump-align to the object's own ABI alignment, not a blanket 16: a
    // `{ i64 }` leaf packs at 8-byte stride, halving the arena's memory
    // traffic. `arena_inline` clamps to `ARENA_ALIGN`, the maximum the
    // chunk base guarantees.
    let align = cg.abi_layout().abi_alignment(st);
    arena_alloc::emit_arena_alloc(cg, size_i64, align)
}

/// `call ptr @axle_shared_alloc(i64 sizeof(T))` — refcount header
/// prepended by the runtime; the returned pointer is the payload.
fn emit_shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let size_i64 = struct_size_i64(cg, st)?;
    // Resolve through the one role→symbol table (CONV-005) so the shared
    // allocator matches the `axle_shared_free` the scope-exit drop emits.
    let alloc_sym = runtime_symbol(fn_name::SHARED_ALLOC)?;
    let ret = RuntimeCall::new(cg, alloc_sym)
        .arg(size_i64)
        .build(labels::LL_SHARED_ALLOC)?;
    let ptr = downcast::expect_ptr(
        ret.ok_or_else(|| internal_err(msg::runtime_alloc_void(alloc_sym)))?,
        "shared_alloc: runtime returns the payload pointer",
    )?;
    Ok(ptr)
}

// ─────────────────────────────────────────────────────────────────
// Phase 3 — ctor invocation + RTTI tag
// ─────────────────────────────────────────────────────────────────

/// The constructor `ty` runs: the one sema resolved and stamped on the site,
/// or — when the site carries none, a class that declares no constructor of its
/// own — its nearest ancestor's, so a subclass without one still initialises its
/// inherited fields. `None` when no class in the chain registers one.
fn resolve_ctor(cg: &ProgramCodegen<'_, '_>, site: AllocSite<'_>) -> Option<axle_hir::FunctionId> {
    site.ctor_fid.or_else(|| {
        read::class::base_chain(cg, site.ty).find_map(|t| read::class::constructor(cg, t))
    })
}

/// Emit the constructor call over already-lowered arguments, plus the
/// polling-model unwind check a throwing ctor needs.
fn call_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ctor_fid: axle_hir::FunctionId,
    lowered: &CallArgs<'ctx>,
    unwind: UnwindReplay<'_>,
) -> Result<(), CodegenError> {
    let ctor = cg.resolve_function(ctor_fid)?;
    cg.ir().call(ctor, lowered, labels::LL_CTOR_CALL)?;
    if cg.callee_may_throw(ctor_fid) {
        // The allocating expression's own unwind edge carries sema's stamped
        // owned-local cleanup list, so a throwing ctor releases the frame's live
        // owned locals on the unwind edge just like a throwing call.
        exceptions::emit_polled_unwind_check(cg, unwind)?;
    }
    Ok(())
}

/// Stamp the most-derived class's runtime tag at the leading `__type_id`
/// header slot prepended by `decl_types::declare_all` (index 0, owned
/// by `rtti_tag`, which also owns what the number is). Called BEFORE the
/// constructor, see [`construct_into`].
fn stamp_type_id<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    ptr: Pointer<'ctx>,
    st: StructRepr<'ctx>,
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
) -> Result<Value<'ctx>, CodegenError> {
    // Borrow rather than clone — the read below only needs shared access to
    // `name`, and `cg.hir` is not mutated until `lower_args` / `build_call`
    // (which take `&mut cg.mcg.builder`, a disjoint field).
    let class_name: &str = match cg.type_def(ty) {
        Some(HirTypeDef::Class { name, .. }) => name.as_str(),
        _ => return Err(internal_err(msg::stdlib_handle_not_class(ty))),
    };
    // The ctor is nominated by the pass that synthesised the class (it pushed
    // the id into `methods`): a spelling test cannot tell two methods whose
    // mangled symbols end alike apart, so `new Foo(a, b)` would enter the wrong
    // FFI shim. Absence is a typed error, not a guess.
    let new_fid = read::class::handle_ctor(cg, ty)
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

/// `sizeof(st)` as an `i64` LLVM value. The arena and shared allocators
/// both take an `i64` size; the literal comes from
/// [`ProgramCodegen::struct_alloc_size_i64`], which documents why a
/// constant expression is the wrong operand here.
fn struct_size_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructRepr<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    cg.struct_alloc_size_i64(st)
}

/// `true` iff `ty` is a class (and thus carries the `__type_id` RTTI
/// slot stamped by [`stamp_type_id`] — leading for a normal class,
/// trailing for a throwable one, see `rtti_tag`/`decl_types`). Structs,
/// enums, traits, aliases do not.
fn is_class(cg: &ProgramCodegen, ty: TypeId) -> bool {
    cg.class_def(ty).is_some()
}
