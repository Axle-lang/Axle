//! Insert end-of-scope cleanup for every local binding that owns a heap
//! allocation. The emitted shape is chosen in [`emit_dec`] from the
//! binding's type and originating allocation:
//!
//! * `HeapShared<T>` → `HirExprKind::RefcountDec`, which pairs with the
//!   codegen-side decrement-and-drop in
//!   `axle_codegen::hir_codegen::alloc::refcount`: when the strong count
//!   reaches zero the codegen block invokes the destructor (if any) then
//!   calls `axle_shared_free`. A `Nullable<HeapShared<T>>` (a
//!   `Weak::upgrade` recovery) rides the same null-safe dec.
//! * `HeapWeak<T>` → `HirExprKind::WeakDec` — release one weak reference.
//! * A dynamic `T[]` (`Array { size: Dynamic, .. }`) →
//!   `HirStmtKind::FreeArray`, with a per-element cleanup discriminator
//!   (so a `Shared<U>[]` releases each refcount and a `User<U>[]` runs
//!   `~U()` per slot before the buffer is freed).
//! * A heap array *buffer* local (`T[N](v)` / `malloc<T>(n)`, typed
//!   `HeapOwned<T>` by `promote_array_size`) → `HirStmtKind::DropArray`,
//!   freed tier-correctly: `libc::free` for the libc tier,
//!   `__axle_runtime_huge_free(base, size)` (munmap) for the mmap tier,
//!   at `ptr` (no header) or `ptr - ARRAY_HEADER_SIZE` (`malloc<T>`).
//! * A single `HeapOwned<T>` object (or the `Nullable<HeapOwned<T>>` a
//!   `Shared::try_unwrap` recovers) → `HirStmtKind::DropOwnedObject`:
//!   optional `__dtor` then `libc::free` at the raw pointer.
//! * A stack-promoted class with a `~Class()` → `HirStmtKind::StackDtor`
//!   (no allocation to free — only the dtor runs before the frame pops).
//!
//! Insertion points (uniform for every shape):
//!
//! - **Fall-through** at the end of the block that declared the
//!   binding (skipped when the block already ends on a terminator).
//! - **Before `Return`** for every owning binding still in scope.
//!   A binding the returned value truly escapes through — the
//!   binding itself, or an owning projection — is skipped: the read
//!   must outlive the cleanup, or the caller would receive freed
//!   memory. When the returned value is a self-contained scalar
//!   (`is_returnable_pod`) merely *derived* from an owning binding
//!   (`return c.n;`, `return arr[0];`), the value is hoisted into a
//!   temp materialised before the frees, then every owning binding is
//!   released, then the temp is returned — the scalar can't alias
//!   freed storage, so the binding is freed instead of leaked.
//! - **Before `Throw`** — the thrown value is an exception object, so
//!   the escape-skip path applies (never the POD hoist).
//!
//! Bindings inherited from the function's parameters are not
//! cleaned up: the caller passed in an existing reference and
//! keeps ownership.
//!
//! Aliasing: this is a conservative cleanup, not a full alias analysis.
//! For single-owner backings (`T[]` and heap array buffers) a
//! `let a = b` alias would otherwise free the same buffer twice. The
//! shared [`OriginMap`] resolves each binding's init to its originating
//! allocation and `owned_origins` claims that allocation once, so a later
//! alias reuses the existing cleanup and exactly one free fires per
//! backing. `Shared<T>` is the opposite — each alias is a distinct
//! refcount slot, so every alias keeps its own scope-exit dec.
//!
//! ## Submodules
//!
//! - [`handle_stmt`] — the per-`HirStmtKind` dispatcher.
//! - [`emit_dec`] — picks `StackDtor` / `FreeArray` / `DropArray` /
//!   `DropOwnedObject` / `WeakDec` / `RefcountDec` for a single owning
//!   binding at scope exit.
//! - [`collectors`] — the pre-walk `HirVisit` passes (`collect_locals`,
//!   `collect_transition_consumed`, `collect_moved_out`,
//!   `collect_explicit_freed`).
//! - [`walker_ops`] — the shared cleanup mechanics (loop/exit dec
//!   emission, the return-value temp minter, the classification hooks).

mod collectors;
mod emit_dec;
mod handle_stmt;
mod returns_fresh;
mod terminates;
mod walker_ops;

use std::collections::{HashMap, HashSet};

use collectors::{
    collect_exit_escaping_locals, collect_explicit_freed, collect_locals, collect_moved_out,
    collect_owning_enums, collect_transition_consumed,
};
use terminates::stmt_exits;

use crate::hir_analyses::alloc_routing::{classify_array_buffer_init, ArrayBufferDrop};

use super::escape::{
    build_lookup_tables, CalleeOwnershipMap, MethodFidMap, OriginMap, OriginVariants,
};
use super::next_local_id;
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::visitor::HirStmtRewrite;
use axle_hir::{
    ArraySize, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirNodeId, HirProgram,
    HirStmt, HirType, LocalId, NodeIdAllocator, TypeId, TypeIndices,
};

/// `true` for heap-allocated array types — `T[]` with
/// `ArraySize::Dynamic`. Static-size arrays (`i32[5]`, …) come
/// from inline literals laid out on the stack ; calling `free`
/// on them would mistake a stack pointer for a libc heap slot
/// and crash.
fn is_heap_array(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::Array {
            size: ArraySize::Dynamic,
            ..
        }
    )
}

/// `true` for a single heap object that scope-exit cleanup must
/// `dtor`-then-`free`: a `HeapOwned<T>` (e.g. `new T()`) or a
/// `Nullable<HeapOwned<T>>` (the value `Shared::try_unwrap` recovers).
/// Unlike `T[]` it carries no `[capacity|length]` header, so it is freed
/// at the raw pointer. `HeapShared` (refcounted) and arrays are handled
/// by their own paths.
fn is_drop_owned_object(ty: &HirType) -> bool {
    match ty {
        HirType::HeapOwned(_) => true,
        HirType::Nullable(inner) => matches!(inner.as_ref(), HirType::HeapOwned(_)),
        _ => false,
    }
}

pub fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    let mut ids = program.take_node_id_allocator();
    // Snapshot the destructor registry once so the per-function
    // walker can decide between `RefcountDec` / `DtorThenFree` for
    // array-element cleanups without a re-walk.
    let destructors: HashMap<TypeId, ()> = TypeIndices::compute(program)
        .destructors
        .iter()
        .map(|(&t, _)| (t, ()))
        .collect();
    // Program-level lookups for the move/borrow-aware `moved_out`
    // collector and the `Call`-init owned-object teardown: which callee
    // params are `own` (a true move) vs borrowed, and which functions
    // provably return a fresh owned object. Computed once under a shared
    // borrow, before the mutable per-function rewrite loop.
    let (callee_ownership, method_fids) = build_lookup_tables(program);
    let returns_owned_fresh = returns_fresh::compute(program);
    // Enums with an owning (`string`) payload field: a local of one needs a
    // tag-keyed `DropEnumPayload` at scope exit to free the active variant's
    // string. A payload-free / scalar-only enum has nothing to drop.
    let owning_enums = collect_owning_enums(program);
    let tables = ProgramTables {
        destructors: &destructors,
        owning_enums: &owning_enums,
        callee_ownership: &callee_ownership,
        method_fids: &method_fids,
        returns_owned_fresh: &returns_owned_fresh,
    };
    // Per-call-site owned-local cleanup snapshots, collected across the
    // function loop and handed to the program once the (mutable) loop
    // borrow ends. See `HirProgram::call_site_unwind_cleanups`.
    let mut unwind_stamps: HashMap<HirNodeId, Vec<HirStmt>> = HashMap::new();
    for f in &mut program.functions {
        // A destructor must not decrement `this` — it would re-enter
        // the free path. Codegen invokes dtors with the receiver as
        // a borrow.
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        rewrite_function(f, &mut ids, errors, tables, &mut unwind_stamps);
    }
    program.restore_node_id_allocator(ids);
    program.call_site_unwind_cleanups = unwind_stamps;
}

/// The read-only, program-level lookup tables every per-function rewrite
/// shares: the destructor registry, per-callee parameter ownership +
/// method-dispatch table (move/borrow-aware `moved_out`), and the
/// `returns_owned_fresh` set (`Call`-init owned-object teardown).
#[derive(Clone, Copy)]
struct ProgramTables<'a> {
    destructors: &'a HashMap<TypeId, ()>,
    owning_enums: &'a HashSet<TypeId>,
    callee_ownership: &'a CalleeOwnershipMap,
    method_fids: &'a MethodFidMap,
    returns_owned_fresh: &'a [bool],
}

fn rewrite_function(
    f: &mut HirFunction,
    ids: &mut NodeIdAllocator,
    errors: &mut Vec<SemanticError>,
    tables: ProgramTables,
    unwind_stamps: &mut HashMap<HirNodeId, Vec<HirStmt>>,
) {
    let local_tys: Vec<(LocalId, HirType)> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    // The escape pass has already rewritten any non-escaping
    // `HeapAlloc` to `StackAlloc` (and scope-local survivors to
    // `ArenaAlloc`), so `AllFour` is the right variant here : the
    // origin map must recognise every allocation kind that can back
    // a `T[]` / `Shared<T>` / class binding.
    let origins = OriginMap::build(&f.body, OriginVariants::AllFour);
    // Seed the temp-local minter past every existing id so a hoisted
    // return temp (see the `Return` arm of `handle_stmt`) can't collide
    // with a binding the body already uses.
    let next_id = next_local_id(&f.locals);
    let mut walker = Walker {
        ids,
        scopes: Vec::new(),
        local_tys,
        errors,
        fn_span: f.span,
        loop_scope_depth: Vec::new(),
        origins,
        owned_origins: HashSet::new(),
        owned_array_locals: HashSet::new(),
        destructors: tables.destructors,
        owning_enums: tables.owning_enums,
        owned_enum_locals: HashSet::new(),
        stack_dtor_classes: HashMap::new(),
        next_local_id: next_id,
        new_locals: Vec::new(),
        transition_consumed: collect_transition_consumed(&f.body),
        moved_out: collect_moved_out(&f.body, tables.callee_ownership, tables.method_fids),
        explicit_freed: collect_explicit_freed(&f.body),
        array_drops: HashMap::new(),
        callee_ownership: tables.callee_ownership,
        method_fids: tables.method_fids,
        returns_owned_fresh: tables.returns_owned_fresh,
        unwind_stamps,
    };
    walker.rewrite_block(&mut f.body);
    // Register any return-value temps minted during the walk so codegen
    // allocates a slot for them and the later analyses see them.
    f.locals.append(&mut walker.new_locals);
}

/// `true` for a return-value type that is a self-contained scalar copy:
/// it carries no heap storage, so materialising it into a temp and then
/// freeing every owning binding in scope cannot leave the temp aliasing
/// freed memory. Anything else (`String`, arrays, pointers, shared /
/// owned heap, composites, user classes) may alias an owned binding, so
/// the conservative read-skip path is kept for it.
fn is_returnable_pod(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    )
}

pub(super) struct Walker<'a> {
    pub(super) ids: &'a mut NodeIdAllocator,
    /// Stack of per-block bindings flagged for cleanup. Each entry
    /// stores the local id alone — the type and originating
    /// allocation are resolved at emit time through `local_tys` and
    /// `origins`.
    pub(super) scopes: Vec<Vec<LocalId>>,
    pub(super) local_tys: Vec<(LocalId, HirType)>,
    pub(super) errors: &'a mut Vec<SemanticError>,
    /// Span anchoring `cleanup_local_type_missing` diagnostics when
    /// the per-function local-type table loses a binding registered
    /// in the scope stack. Defends against a pre-pass drift ; never
    /// fires in a sema-clean compilation.
    pub(super) fn_span: Span,
    /// Snapshot of `scopes.len()` taken at the entry of each
    /// enclosing loop body. `Break` / `Continue` flush every
    /// binding registered above the top of this stack so the
    /// allocation each loop iteration owned releases before the
    /// branch out of the loop.
    pub(super) loop_scope_depth: Vec<usize>,
    /// Local-id → originating allocation map shared with the escape
    /// passes. Consumed by `handle_stmt` to recognise `let a = b`
    /// array aliases and emit a single cleanup per underlying
    /// allocation rather than one per binding.
    pub(super) origins: OriginMap,
    /// Set of allocation `HirNodeId`s already claimed by a live
    /// binding in the current cleanup chain. A later alias of the
    /// same origin reuses the existing cleanup rather than emitting
    /// its own free / dec — eliminates the double-free on
    /// `let a : T[] = b`.
    pub(super) owned_origins: HashSet<HirNodeId>,
    /// Heap-array buffer locals (`T[N](v)` / `malloc<T>(n)`) registered
    /// for a scope-exit free. `OriginMap` does not track array-buffer
    /// inits (`MallocArray` / `ArrayRepeat` are not alloc nodes it
    /// recognises), so this set — not `owned_origins` — is what a
    /// reassignment alias check consults: `a = c` where both are
    /// owned array buffers drops `a`'s free so the shared buffer is
    /// released exactly once.
    pub(super) owned_array_locals: HashSet<LocalId>,
    /// Class `TypeId`s that own a user destructor. Read at array
    /// cleanup classification time to decide between
    /// `RefcountDec` (for `Shared<U>` elements) and
    /// `DtorThenFree(class)` (for `User<class>` elements with
    /// `~class()`).
    pub(super) destructors: &'a HashMap<TypeId, ()>,
    /// Bindings whose initializer is a `StackAlloc` of a class that
    /// owns a destructor. Their scope-exit cleanup emits
    /// `HirStmtKind::StackDtor { class, ptr }` rather than the
    /// default `RefcountDec` — there's no refcount header on a stack
    /// allocation, just the user-defined dtor that must run before
    /// the frame pops.
    pub(super) stack_dtor_classes: HashMap<LocalId, TypeId>,
    /// Next free `LocalId.0` for a hoisted return-value temp. Seeded
    /// past every existing local in [`rewrite_function`].
    pub(super) next_local_id: u32,
    /// Return-value temps minted during the walk, appended to the
    /// function's `locals` once the walk completes.
    pub(super) new_locals: Vec<axle_hir::HirLocal>,
    /// Locals consumed by an `own ↔ Shared<T>` transition
    /// (`Shared::wrap(x)` / `Shared::try_unwrap(s)`). The transition
    /// codegen reclaims the operand's storage itself (free / refcount
    /// drop), so these bindings must NOT also get a scope-exit
    /// `RefcountDec` / `Free` — that would double-free. Conservative:
    /// a binding consumed on any path is excluded on every path, which
    /// at worst leaks (memory-safe) on a path that did not consume it.
    pub(super) transition_consumed: HashSet<LocalId>,
    /// Locals moved out of the scope: passed as a direct argument to a
    /// call, stored into a field, or spawned. Their new owner frees
    /// them, so a `Shared.try_unwrap` recovery in this set must NOT also
    /// get a scope-exit `DropOwnedObject` — that would double-free.
    /// Conservative (a borrowed-arg pass counts too): at worst leaks.
    pub(super) moved_out: HashSet<LocalId>,
    /// Locals released by an explicit `free(local)`. A heap array local
    /// in this set must NOT also get a scope-exit `DropArray` — that
    /// would double-free (`handle_stmt` does not consume `Free`).
    pub(super) explicit_freed: HashSet<LocalId>,
    /// Heap array-buffer locals registered for a scope-exit `DropArray`,
    /// with their tier-aware drop plan (header + libc/huge size). Filled
    /// in `handle_stmt`, read by `emit_dec`.
    pub(super) array_drops: HashMap<LocalId, ArrayBufferDrop>,
    /// Enum `TypeId`s with at least one owning (`string`) payload field.
    /// A local of such an enum gets a scope-exit `DropEnumPayload`.
    pub(super) owning_enums: &'a HashSet<TypeId>,
    /// Owning-enum locals registered for cleanup — the registry the
    /// `let b = a` alias / reassignment defuse consults so the inline
    /// value's owned fields are freed exactly once.
    pub(super) owned_enum_locals: HashSet<LocalId>,
    /// Per-callee parameter ownership, shared with the escape passes.
    /// Lets the `Return` handler tell a borrowed argument (which the
    /// callee cannot hand back) from one that may alias the returned
    /// value, so a scratch passed borrowed into the returned call is
    /// still freed.
    pub(super) callee_ownership: &'a CalleeOwnershipMap,
    /// Class-method dispatch table (`TypeId.0` → `MethodId.0` →
    /// `FunctionId.0`). Resolves a `Call`-init method receiver to its
    /// `FunctionId` so [`Self::call_returns_fresh_owned`] can consult
    /// `returns_owned_fresh` for `let m = obj.make()` bindings.
    pub(super) method_fids: &'a MethodFidMap,
    /// `returns_owned_fresh[fid.0]` — `true` when that function provably
    /// returns a freshly-allocated owned object on every path. Gates the
    /// `Call`-init `DropOwnedObject` registration so a returned alias
    /// (`return this` builder chaining) is never double-freed.
    pub(super) returns_owned_fresh: &'a [bool],
    /// Per-call-site owned-local cleanup snapshots (program-wide), keyed
    /// by the `Call` expression's `HirNodeId`. Written by
    /// [`Self::stamp_throwing_calls`]; drained into
    /// `HirProgram::call_site_unwind_cleanups` after the walk.
    pub(super) unwind_stamps: &'a mut HashMap<HirNodeId, Vec<HirStmt>>,
}

impl HirStmtRewrite for Walker<'_> {
    /// Scope-managing block walk: push a cleanup frame, rewrite each
    /// statement, then append fall-through decs (LIFO) for every
    /// binding the frame owns — unless the block ends on a terminator
    /// (a trailing dec after `return` / `throw` / `break` / `continue`
    /// would be unreachable IR).
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        self.scopes.push(Vec::new());

        let mut rewritten: Vec<HirStmt> = Vec::with_capacity(block.stmts.len() + 2);
        let stmts = std::mem::take(&mut block.stmts);
        for stmt in stmts {
            self.rewrite_stmt(stmt, &mut rewritten);
        }

        // A trailing statement that diverges on every path (a bare
        // terminator, or a nested block / `if` / `try` / `synchronized`
        // whose every path returns) means control never reaches the
        // fall-through — and its inner `return` already flushed the decs.
        // Appending decs here would be unreachable IR (and a spurious
        // missing-return). See [`stmt_exits`].
        let ends_on_terminator = rewritten.last().is_some_and(stmt_exits);

        let scope = match self.scopes.pop() {
            Some(s) => s,
            None => {
                self.errors
                    .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span));
                Vec::new()
            }
        };
        if !ends_on_terminator {
            // `block.result` is evaluated AFTER these statements, so a
            // scope-exit drop emitted here runs BEFORE it — freeing a
            // binding the result still reads (use-after-free). When the
            // result reads a binding this frame drops (checked against the
            // just-popped `scope`, not `self.scopes`), hoist it into a temp
            // first, then drop, then yield the temp (mirror of the `Return`
            // hoist in `handle_stmt`).
            let hoist = !scope.is_empty()
                && block.result.as_ref().is_some_and(|r| {
                    let read = collect_locals(r);
                    scope.iter().any(|id| read.contains(id))
                });
            if hoist {
                if let Some(result) = block.result.take() {
                    let ty = result.ty.clone();
                    // A binding the result value *aliases* (a directly
                    // yielded `{ …; s }`, an owning projection) must NOT be
                    // dropped: ownership transfers into the temp, so the dec
                    // frees live storage (UAF / premature dec). Skip it.
                    let escaping = collect_exit_escaping_locals(
                        &result,
                        self.callee_ownership,
                        self.method_fids,
                    );
                    let (tmp, decl) = self.hoist_into_temp(*result, block.span);
                    rewritten.push(decl);
                    for &local in scope.iter().rev() {
                        if escaping.contains(&local) {
                            continue;
                        }
                        rewritten.push(self.mk_dec_stmt(local, block.span));
                    }
                    block.result = Some(Box::new(HirExpr::new(
                        self.fresh_id(),
                        block.span,
                        ty,
                        HirExprKind::Local(tmp),
                    )));
                }
            } else {
                for &local in scope.iter().rev() {
                    let dec = self.mk_dec_stmt(local, block.span);
                    rewritten.push(dec);
                }
            }
        }
        block.stmts = rewritten;
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        self.handle_stmt(stmt, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_hir::{
        HirAllocStrategy, HirAllocation, HirExpr, HirExprKind, HirFunction, HirLocal, HirNodeId,
        HirStmtKind, HirVariableDecl, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    /// `fn f() : Shared<i32> { let s : Shared<i32> = SharedAlloc; s }`
    /// — the trailing `s` is the implicit return, so `s`'s ownership
    /// flows out to the caller. Codegen must NOT decrement its refcount
    /// at scope exit: the value the caller receives would then carry a
    /// count one too low, freeing it under the caller (use-after-free).
    fn function_yielding_owned_local() -> HirFunction {
        let s = LocalId::new(0);
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(HirAllocation {
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
            }),
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: s,
                name: "s".into(),
                ty: shared_ty(),
                init: Some(alloc),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let tail = HirExpr::new(HirNodeId::new(0), sp(), shared_ty(), HirExprKind::Local(s));
        HirFunction {
            name: "f".into(),
            return_type: shared_ty(),
            body: HirBlock::with_result(vec![decl], tail, sp()),
            locals: vec![HirLocal {
                id: s,
                name: "s".into(),
                ty: shared_ty(),
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        }
    }

    /// Count the `RefcountDec` statements emitted in `block` (the shape
    /// `mk_dec_stmt` produces for a `Shared<T>` binding at scope exit).
    fn count_refcount_decs(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| match &s.kind {
                HirStmtKind::Expression(e) => {
                    matches!(e.kind, HirExprKind::RefcountDec { .. })
                }
                _ => false,
            })
            .count()
    }

    /// A block whose tail result *is* an owned local must transfer that
    /// binding to the caller, not free it under the hoisted temp.
    #[test]
    fn test_block_yielding_owned_local_emits_no_dec() {
        let mut prog = HirProgram::new();
        prog.push_function(function_yielding_owned_local());
        let mut errors = Vec::new();
        run(&mut prog, &mut errors);
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            count_refcount_decs(&prog.functions[0].body),
            0,
            "the returned owned local must not be decremented at scope exit"
        );
    }
}
