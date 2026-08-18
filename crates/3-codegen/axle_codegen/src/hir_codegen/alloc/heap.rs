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
use crate::hir_codegen::read;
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
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg.resolve_struct_type(site.ty)?;
    let ptr = allocate_storage(cg, kind, st)?;
    // No post-alloc OOM poll on any tier: `axle_shared_alloc` aborts on
    // out-of-memory (`handle_alloc_error`, like `Box`/`Rc` and the arena
    // big-alloc path), so the allocation can no longer throw — which also
    // lets it fold in and inline as a native-IR leaf. A throwing *ctor* is
    // still polled, inside `construct_into`.
    construct_into(cg, ptr, st, site)?;
    Ok(ptr.into())
}

/// Construct a class instance **into storage the caller already owns** —
/// phases 2 and 3 of the pipeline, with phase 1 skipped because there is
/// nothing to allocate.
///
/// The one caller is a write to a field sema folded into its parent
/// (`inline_fields`): the sub-object's storage is a GEP into the parent, and
/// running the very same sequence over it is what makes an inlined child
/// indistinguishable from the separately allocated one it replaces. The
/// allocation that used to precede it is the saving.
pub(in crate::hir_codegen) fn construct_in_place<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dest: PointerValue<'ctx>,
    site: AllocSite<'_>,
) -> Result<(), CodegenError> {
    let st = cg.resolve_struct_type(site.ty)?;
    construct_into(cg, dest, st, site)
}

/// Phases 2 and 3 over storage that exists: zero-init when sema did not prove
/// the ctor writes every field, the ctor itself, then the RTTI tag.
///
/// Two orderings are load-bearing, for different reasons.
///
/// **The tag is stamped last**, so a derived class's tag overwrites whatever a
/// `super(...)` chain stamped at the same slot.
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
    ptr: PointerValue<'ctx>,
    st: StructType<'ctx>,
    site: AllocSite<'_>,
) -> Result<(), CodegenError> {
    let ty = site.ty;
    // When sema's `ctor_inline` pass spliced the constructor body in as
    // explicit field-init statements right after this allocation, the ctor
    // already runs at the site — re-invoking it here would double-construct.
    // The alloca / zero-init / RTTI stamp still apply; only the ctor call is
    // elided. (`args` is emptied by that pass, so the skip is also arg-free.)
    // The disposition rides the allocation node, so a spliced site that
    // inlining or monomorphisation copies keeps it instead of constructing the
    // object a second time.
    let call = match site
        .ctor
        .emits_call()
        .then(|| resolve_ctor(cg, ty))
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
    if let Some((fid, lowered)) = call {
        call_ctor(cg, fid, &lowered, site.unwind_id)?;
    }
    if is_class(cg, ty) {
        stamp_type_id(cg, ty, ptr, st)?;
    }
    Ok(())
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
// Phase 3 — ctor invocation + RTTI tag
// ─────────────────────────────────────────────────────────────────

/// The constructor `ty` runs: its own, or the nearest ancestor's so a subclass
/// without one still initialises its inherited fields. `None` when no class in
/// the chain registers one.
fn resolve_ctor(cg: &ProgramCodegen<'_, '_>, ty: TypeId) -> Option<axle_hir::FunctionId> {
    let mut cur = Some(ty);
    loop {
        let t = cur?;
        if let Some(&fid) = cg.indices.constructors.get(&t) {
            return Some(fid);
        }
        cur = match cg.type_def(t) {
            Some(
                axle_hir::HirTypeDef::Class { base, .. }
                | axle_hir::HirTypeDef::Exception { base, .. },
            ) => *base,
            _ => None,
        };
    }
}

/// Emit the constructor call over already-lowered arguments, plus the
/// polling-model unwind check a throwing ctor needs.
fn call_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ctor_fid: axle_hir::FunctionId,
    lowered: &[inkwell::values::BasicMetadataValueEnum<'ctx>],
    unwind_id: HirNodeId,
) -> Result<(), CodegenError> {
    let ctor = cg.resolve_function(ctor_fid)?;
    cg.ir().call(ctor, lowered, labels::LL_CTOR_CALL)?;
    if cg.callee_may_throw(ctor_fid) {
        // The allocating expression's node id carries sema's stamped
        // owned-local cleanup list (the drop-insertion CallIdCollector
        // records ctor-invoking alloc exprs alongside `Call`s), so a
        // throwing ctor releases the frame's live owned locals on the
        // unwind edge just like a throwing call.
        let cleanups = read::program::unwind_cleanups(cg, unwind_id);
        exceptions::emit_post_call_unwind_check(cg, cleanups)?;
    }
    Ok(())
}

/// Stamp the most-derived `TypeId.0` at the leading `__type_id`
/// header slot prepended by `decl_types::declare_all` (index 0, owned
/// by `rtti_tag`). Called AFTER the constructor so the derived class's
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
    // Borrow rather than clone — the read below only needs shared access to
    // `name`, and `cg.hir` is not mutated until `lower_args` / `build_call`
    // (which take `&mut cg.mcg.builder`, a disjoint field).
    let class_name: &str = match cg.type_def(ty) {
        Some(HirTypeDef::Class { name, .. }) => name.as_str(),
        _ => return Err(internal_err(msg::stdlib_handle_not_class(ty))),
    };
    // Which of the class's methods is its constructor is nominated by the pass
    // that synthesised it, at the moment it pushed the id into `methods`. Two
    // methods whose mangled symbols end alike are indistinguishable to a
    // spelling test and resolve to whichever `methods` happens to list first —
    // an order nothing fixes — so `new Foo(a, b)` would enter the wrong FFI
    // shim with the right arity. Absence is a typed error, not a guess.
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
    st: StructType<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, CodegenError> {
    cg.struct_alloc_size_i64(st)
}

/// `true` iff `ty` is a class (and thus carries the `__type_id` RTTI
/// slot stamped by [`stamp_type_id`] — leading for a normal class,
/// trailing for a throwable one, see `rtti_tag`/`decl_types`). Structs,
/// enums, traits, aliases do not.
fn is_class(cg: &ProgramCodegen, ty: TypeId) -> bool {
    cg.class_def(ty).is_some()
}
