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
use axle_hir::{FunctionId, HirExpr, HirTypeDef, TypeId, UnwindReplay};

use axle_codegen_kernel::annotate::ProvenAlignment;
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Pointer, Value};
use axle_codegen_kernel::types::StructRepr;

use super::abandoned::{AbandonedBlock, BlockOwner};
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

impl AllocKind {
    /// Who owns the block this tier obtains, when the allocation itself owes it
    /// back if its constructor raises; `None` where something else reclaims the
    /// storage.
    ///
    /// A heap block is the allocation's own to free, and a shared block is
    /// returned through its refcounted release because its payload carries a
    /// header the plain `free` would not match. The frame reclaims a stack slot
    /// and the arena rewinds, so neither has a release to owe.
    fn abandoned_block_owner(self) -> Option<BlockOwner> {
        match self {
            AllocKind::Heap => Some(BlockOwner::Heap),
            AllocKind::Shared => Some(BlockOwner::Shared),
            AllocKind::Stack | AllocKind::Arena => None,
        }
    }
}

/// The allocation pipeline for a class instance: [`evaluate_ctor_args`], then
/// [`allocate_storage`], then [`construct_into`] (zero-init, constructor, RTTI
/// tag), the same body a write to an inlined field runs.
///
/// The arguments come first, on every tier. The block does not exist while they
/// run, so an argument that raises leaves nothing to release, and the block's
/// only unwind window is the constructor body, which [`AbandonedBlock`] covers.
/// Arguments that themselves allocate (`new A(new B())`) therefore obtain their
/// blocks before `A`'s.
fn lower_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    kind: AllocKind,
    site: AllocSite<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let st = cg.resolve_struct_type(site.ty)?;
    let pending = evaluate_ctor_args(cg, site)?;
    let ptr = allocate_storage(cg, kind, st)?;
    // No post-alloc OOM poll on any tier: the heap and arena doors abort on a
    // refused allocation and `axle_shared_alloc` aborts in the runtime. A
    // throwing *ctor* is polled in `construct_into`.
    let finalizer = site.finalizer;
    let abandoned = kind
        .abandoned_block_owner()
        .map(|owner| AbandonedBlock { block: ptr, owner });
    construct_into(cg, ptr, st, site, pending, abandoned)?;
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
    let pending = evaluate_ctor_args(cg, site)?;
    // The storage is a sub-object of the parent, which its own teardown frees.
    construct_into(cg, dest, st, site, pending, None)
}

/// A constructor call whose arguments are evaluated and whose receiver is not
/// yet known.
struct PendingCtor<'ctx> {
    /// The constructor the site runs.
    function: FunctionId,
    /// The evaluated arguments, receiver excluded.
    args: Vec<Value<'ctx>>,
}

/// Evaluates the arguments of the constructor `site` calls, or answers `None`
/// when the site calls none (a spliced body, or a class that declares no
/// constructor): its arguments are then not evaluated here.
fn evaluate_ctor_args<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    site: AllocSite<'_>,
) -> Result<Option<PendingCtor<'ctx>>, CodegenError> {
    let resolved = site
        .ctor
        .emits_call()
        .then(|| resolve_ctor(cg, site))
        .flatten();
    let Some(function) = resolved else {
        return Ok(None);
    };
    let args = args::lower_arg_values(cg, site.args, args::ArgProofs::NoCarrier)?;
    Ok(Some(PendingCtor { function, args }))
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
/// zero-init is about to clear. The caller evaluates them ([`evaluate_ctor_args`])
/// and hands them down as `pending`, so one body serves both.
///
/// `abandoned` is the block the constructor's unwind edge releases when the
/// constructor raises: the allocation's own block, never storage inside a parent.
fn construct_into<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
    st: StructRepr<'ctx>,
    site: AllocSite<'_>,
    pending: Option<PendingCtor<'ctx>>,
    abandoned: Option<AbandonedBlock<'ctx>>,
) -> Result<(), CodegenError> {
    let ty = site.ty;
    // When sema's `ctor_inline` spliced the ctor body in as field-init
    // statements, `pending` is `None`: only the call is elided (it would
    // double-construct); zero-init and the RTTI stamp apply.
    if read::class::needs_zero_init(cg, ty) {
        cg.emit_memset_zero(ptr, st)?;
    }
    if is_class(cg, ty) {
        cg.stamp_tag(st, ptr, ty)?;
    }
    if let Some(ctor) = pending {
        let lowered = args::receiver_first_or_alone(Some(ptr.into()), ctor.args);
        call_ctor(cg, ctor.function, &lowered, site.unwind, abandoned)?;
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
    let size_i64 = cg.struct_alloc_size_i64(st)?;
    // The object's own ABI alignment, not a blanket `ARENA_ALIGN`, so small
    // leaves pack densely; `emit_arena_alloc` narrows it to the block's. A
    // layout reports a trivial alignment as nothing to claim: one byte.
    let abi_align = u64::from(cg.abi_layout().abi_alignment(st));
    let align = ProvenAlignment::from_abi_alignment(abi_align)
        .unwrap_or_else(|| ProvenAlignment::from_exponent(0));
    arena_alloc::emit_arena_alloc(cg, size_i64, align)
}

/// `call ptr @axle_shared_alloc(i64 sizeof(T))`: the runtime prepends the
/// refcount header and returns the payload.
fn emit_shared_alloc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    st: StructRepr<'ctx>,
) -> Result<Pointer<'ctx>, CodegenError> {
    let size_i64 = cg.struct_alloc_size_i64(st)?;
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

/// The constructor `site` runs, or `None` when no class in its chain declares
/// one.
fn resolve_ctor(cg: &ProgramCodegen<'_, '_>, site: AllocSite<'_>) -> Option<FunctionId> {
    read::class::site_constructor(cg, site.ty, site.ctor_fid)
}

/// The constructor call over already-lowered arguments, plus the unwind check a
/// throwing ctor needs.
///
/// The allocation's unwind edge carries sema's owned-local cleanup list, as a
/// throwing call's does. The block the allocation obtained is on no such list
/// (no local names it yet), so a raising constructor's edge releases it first —
/// but only when sema decided the allocation owns that release
/// ([`read::function::allocation_releases_abandoned_block`]); a constructor that
/// parked `self` in a field, a collection or a callee leaves the block to leak
/// rather than dangle.
/// The fields the constructor already wrote are released by the constructor's
/// own raising paths (sema files them on the raising exits), not by this block
/// release: the object is not built, so its destructor does not run.
fn call_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ctor_fid: FunctionId,
    lowered: &CallArgs<'ctx>,
    unwind: UnwindReplay<'_>,
    abandoned: Option<AbandonedBlock<'ctx>>,
) -> Result<(), CodegenError> {
    let ctor = cg.resolve_function(ctor_fid)?;
    cg.ir().call(ctor, lowered, labels::LL_CTOR_CALL)?;
    if cg.callee_may_throw(ctor_fid) {
        let abandoned =
            abandoned.filter(|_| read::function::allocation_releases_abandoned_block(cg, ctor_fid));
        match abandoned {
            Some(block) => exceptions::emit_polled_unwind_check_abandoning(cg, unwind, block)?,
            None => exceptions::emit_polled_unwind_check(cg, unwind)?,
        }
    }
    Ok(())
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

/// Whether `ty` is a class, the only kind that carries a runtime tag to stamp
/// ([`ProgramCodegen::stamp_tag`], into the `__type_id` slot
/// `decl_types::declare_all` places). Structs, enums, traits and aliases do
/// not.
fn is_class(cg: &ProgramCodegen, ty: TypeId) -> bool {
    cg.class_def(ty).is_some()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_common::{abi::symbol, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir::{
        naming, ArenaId, CtorDisposition, HirAllocStrategy, HirAllocation, HirArenaAllocation,
        HirBlock, HirExpr, HirExprKind, HirField, HirFunction, HirNodeId, HirParameter, HirProgram,
        HirStmt, HirStmtKind, HirType, HirTypeDef, LeakReason, ParamId, UnwindOwner, Visibility,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::compile_hir_to_module;
    use crate::hir_codegen::test_support::function_body;

    /// The argument the allocation passes to the constructor.
    const BOX_VALUE: i128 = 7;
    /// The constructor's mangled name, as the module spells it.
    const BOX_CTOR: &str = "Box::__ctor";

    fn literal(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    /// `class Box { value : i32 }` with a constructor `Box::__ctor(self, v : i32)`,
    /// and `fn make()` holding `kind(Box(7))` as a statement. A zero-init proof is
    /// recorded as sema records it: the constructor writes every field.
    fn box_program(
        kind: fn(HirAllocation) -> HirExprKind,
        disposition: CtorDisposition,
        zero_init_proven: bool,
    ) -> HirProgram {
        let mut hir = HirProgram::new();
        let box_id = hir.add_type(HirTypeDef::Class {
            name: "Box".into(),
            base: None,
            traits: vec![],
            fields: vec![HirField {
                name: "value".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        if zero_init_proven {
            hir.requires_zero_init.insert(box_id, false);
        }
        let ctor = HirFunction {
            name: BOX_CTOR.into(),
            params: vec![
                HirParameter {
                    id: ParamId::new(0),
                    name: naming::SELF_PARAM_NAME.into(),
                    ty: HirType::HeapOwned(Box::new(HirType::User(box_id))),
                    ownership: OwnershipKind::Borrowed,
                    ..Default::default()
                },
                HirParameter {
                    id: ParamId::new(1),
                    name: "v".into(),
                    ty: HirType::I32,
                    ownership: OwnershipKind::Borrowed,
                    ..Default::default()
                },
            ],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        };
        hir.push_function(ctor);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(box_id),
            kind(HirAllocation {
                ty: box_id,
                args: vec![literal(BOX_VALUE)],
                strategy: Default::default(),
                ctor: disposition,
                escape: Default::default(),
                unwind: Default::default(),
                ctor_fid: None,
            }),
        );
        let make = HirFunction {
            name: "make".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(alloc), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        hir.push_function(make);
        hir
    }

    /// The IR of `make` in the module compiled from `hir`.
    fn make_body(hir: &HirProgram) -> String {
        let ctx = Context::new();
        let module = compile_hir_to_module(hir, &ctx, "t").expect("the program compiles");
        module.verify().expect("the emitted IR verifies");
        function_body(&module.ir_text(), "make")
    }

    /// The constructor runs over storage the allocator has already returned.
    #[test]
    fn test_heap_alloc_runs_the_constructor_after_the_malloc() {
        let body = make_body(&box_program(
            HirExprKind::HeapAlloc,
            CtorDisposition::Invoked,
            false,
        ));
        let allocated_at = body
            .find(&format!("@{}(", symbol::MALLOC))
            .unwrap_or_else(|| panic!("the object is malloc'd — body:\n{body}"));
        let constructed_at = body
            .find(BOX_CTOR)
            .unwrap_or_else(|| panic!("the constructor is called — body:\n{body}"));
        assert!(
            allocated_at < constructed_at,
            "the constructor must run on the allocated object — body:\n{body}"
        );
    }

    /// A constructor spliced into the site by sema is not called a second time,
    /// while the object is still allocated.
    #[test]
    fn test_heap_alloc_inlined_constructor_is_not_called_again() {
        let body = make_body(&box_program(
            HirExprKind::HeapAlloc,
            CtorDisposition::InlinedAtSite,
            false,
        ));
        assert!(
            !body.contains(BOX_CTOR),
            "an inlined constructor must not run twice — body:\n{body}"
        );
        assert!(
            body.contains(&format!("@{}(", symbol::MALLOC)),
            "the object is still allocated — body:\n{body}"
        );
    }

    /// [`box_program`] whose constructor raises and keeps no copy of its
    /// receiver, as sema proves of a constructor that only writes its fields.
    fn raising_box_program(kind: fn(HirAllocation) -> HirExprKind) -> HirProgram {
        let mut hir = box_program(kind, CtorDisposition::Invoked, false);
        let constructor = hir
            .functions
            .iter()
            .find(|f| f.name == BOX_CTOR)
            .map(|f| f.id)
            .expect("box_program registers the constructor");
        hir.set_may_throw_table(HashSet::from([constructor]));
        set_box_ctor_unwind_owner(&mut hir, UnwindOwner::Allocation { fields: Vec::new() });
        hir
    }

    /// Stamp who releases the block [`box_program`]'s constructor abandons by
    /// raising, as the sema retention pass would.
    fn set_box_ctor_unwind_owner(hir: &mut HirProgram, owner: UnwindOwner<u32>) {
        hir.functions
            .iter_mut()
            .find(|f| f.name == BOX_CTOR)
            .expect("box_program registers the constructor")
            .set_unwind_owner(Some(owner));
    }

    /// The raising-path owner of a constructor that parks its receiver.
    const RECEIVER_PARKED: UnwindOwner<u32> = UnwindOwner::Leaked {
        reason: LeakReason::ReceiverParked,
    };

    /// A raising constructor sema could not prove contained leaves its block
    /// alone: freeing storage a field or a collection may still name is a
    /// use-after-free, where not freeing it is a leak.
    #[test]
    fn test_heap_alloc_raising_constructor_that_keeps_self_does_not_free() {
        let mut hir = raising_box_program(HirExprKind::HeapAlloc);
        set_box_ctor_unwind_owner(&mut hir, RECEIVER_PARKED);
        let body = make_body(&hir);
        assert!(
            body.contains(BOX_CTOR),
            "the constructor is still called — body:\n{body}"
        );
        assert!(
            !body.contains(&format!("@{}(", symbol::FREE)),
            "an unproven constructor leaves the block — body:\n{body}"
        );
    }

    /// The constructor's unwind arm frees the block the allocation obtained, and
    /// only after the constructor call.
    #[test]
    fn test_heap_alloc_raising_constructor_frees_the_block_on_its_unwind_arm() {
        let body = make_body(&raising_box_program(HirExprKind::HeapAlloc));
        let free = format!("@{}(", symbol::FREE);
        let constructed_at = body
            .find(BOX_CTOR)
            .unwrap_or_else(|| panic!("the constructor is called — body:\n{body}"));
        let freed_at = body
            .find(&free)
            .unwrap_or_else(|| panic!("the abandoned block is freed — body:\n{body}"));
        assert!(
            constructed_at < freed_at,
            "the release belongs to the arm after the constructor call — body:\n{body}"
        );
        assert_eq!(
            body.matches(&free).count(),
            1,
            "the block is released once, on the unwind arm only — body:\n{body}"
        );
    }

    /// A constructor that cannot raise leaves no arm to release on.
    #[test]
    fn test_heap_alloc_quiet_constructor_emits_no_release() {
        let body = make_body(&box_program(
            HirExprKind::HeapAlloc,
            CtorDisposition::Invoked,
            false,
        ));
        assert!(
            !body.contains(&format!("@{}(", symbol::FREE)),
            "nothing can abandon the block — body:\n{body}"
        );
    }

    /// A stack slot belongs to the frame: freeing it would hand `free` an
    /// address that never came from the allocator.
    #[test]
    fn test_stack_alloc_raising_constructor_does_not_free() {
        let body = make_body(&raising_box_program(HirExprKind::StackAlloc));
        assert!(
            !body.contains(&format!("@{}(", symbol::FREE)),
            "a frame slot is never freed — body:\n{body}"
        );
    }

    /// A refcounted block abandoned by a raising constructor goes back through the
    /// refcounted release, once, on the unwind arm and after the constructor call.
    #[test]
    fn test_shared_alloc_raising_constructor_releases_the_shared_block_on_its_unwind_arm() {
        let body = make_body(&raising_box_program(HirExprKind::SharedAlloc));
        let release = format!("@{}(", symbol::SHARED_FREE);
        let constructed_at = body
            .find(BOX_CTOR)
            .unwrap_or_else(|| panic!("the constructor is called — body:\n{body}"));
        let released_at = body
            .find(&release)
            .unwrap_or_else(|| panic!("the abandoned block is released — body:\n{body}"));
        assert!(
            constructed_at < released_at,
            "the release belongs to the arm after the constructor call — body:\n{body}"
        );
        assert_eq!(
            body.matches(&release).count(),
            1,
            "the block is released once, on the unwind arm only — body:\n{body}"
        );
        assert!(
            !body.contains(&format!("@{}(", symbol::FREE)),
            "a refcounted block is never handed to the plain free — body:\n{body}"
        );
    }

    /// A shared block whose constructor was not proven to keep no copy of `self`
    /// is left alone, the direction that leaks instead of dangling.
    #[test]
    fn test_shared_alloc_raising_constructor_that_keeps_self_does_not_release() {
        let mut hir = raising_box_program(HirExprKind::SharedAlloc);
        set_box_ctor_unwind_owner(&mut hir, RECEIVER_PARKED);
        let body = make_body(&hir);
        assert!(
            !body.contains(&format!("@{}(", symbol::SHARED_FREE)),
            "an unproven constructor leaves the shared block — body:\n{body}"
        );
    }

    /// The `ArenaAlloc` node an escape promotion makes of a heap site's payload.
    fn arena_kind(a: HirAllocation) -> HirExprKind {
        HirExprKind::ArenaAlloc(HirArenaAllocation {
            ty: a.ty,
            args: a.args,
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::ArenaBump,
            unwind: a.unwind,
            finalizer: None,
            ctor_fid: a.ctor_fid,
            ctor: a.ctor,
        })
    }

    /// [`box_program`] over the arena tier: `make` is marked as an arena user, as
    /// the analysis marks a function holding an arena site.
    fn arena_box_program(disposition: CtorDisposition) -> HirProgram {
        let mut hir = box_program(arena_kind, disposition, false);
        for function in hir.functions.iter_mut().filter(|f| f.name == "make") {
            function.uses_arena = true;
        }
        hir
    }

    /// An arena site that still owes its constructor calls it.
    #[test]
    fn test_arena_alloc_invoked_constructor_is_called() {
        let body = make_body(&arena_box_program(CtorDisposition::Invoked));
        assert!(
            body.contains(BOX_CTOR),
            "an arena site that owes its constructor calls it — body:\n{body}"
        );
    }

    /// A constructor spliced into the site before the heap object was promoted to
    /// the arena is not called again: its argument list is already consumed.
    #[test]
    fn test_arena_alloc_inlined_constructor_is_not_called_again() {
        let body = make_body(&arena_box_program(CtorDisposition::InlinedAtSite));
        assert!(
            !body.contains(BOX_CTOR),
            "a spliced constructor must not run twice on the arena tier — body:\n{body}"
        );
    }

    /// The refcounted object runs its constructor after the refcounted allocation.
    #[test]
    fn test_shared_alloc_runs_the_constructor_after_the_refcounted_allocation() {
        let body = make_body(&box_program(
            HirExprKind::SharedAlloc,
            CtorDisposition::Invoked,
            false,
        ));
        let allocated_at = body
            .find(&format!("@{}(", symbol::SHARED_ALLOC))
            .unwrap_or_else(|| {
                panic!("the object is allocated by the refcounted allocator — body:\n{body}")
            });
        let constructed_at = body
            .find(BOX_CTOR)
            .unwrap_or_else(|| panic!("the constructor is called — body:\n{body}"));
        assert!(
            allocated_at < constructed_at,
            "the constructor must run on the shared object — body:\n{body}"
        );
    }

    /// Without a proof that the constructor writes every field, the storage is
    /// cleared.
    #[test]
    fn test_heap_alloc_unproven_constructor_clears_the_storage() {
        let body = make_body(&box_program(
            HirExprKind::HeapAlloc,
            CtorDisposition::Invoked,
            false,
        ));
        assert!(
            body.contains("zeroinitializer"),
            "the object's storage is zeroed when no proof says it is written — body:\n{body}"
        );
    }

    /// A constructor that sema proved writes every field leaves the storage alone.
    #[test]
    fn test_heap_alloc_proven_constructor_skips_the_zeroing() {
        let body = make_body(&box_program(
            HirExprKind::HeapAlloc,
            CtorDisposition::Invoked,
            true,
        ));
        assert!(
            !body.contains("zeroinitializer"),
            "a fully written object needs no zeroing — body:\n{body}"
        );
    }
}
