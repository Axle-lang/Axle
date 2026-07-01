//! [`Walker`] helper operations shared by the statement dispatcher
//! ([`super::handle_stmt`]) and the per-binding emitter
//! ([`super::emit_dec`]): scope-exit dec emission (function exit, loop
//! exit), loop-body scope tracking, the stack-dtor / array-element
//! classification hooks, and the return-value temp minter.
//!
//! These are the cleanup-mechanics of the pass; the block-walk driver
//! and the owning-type predicates stay in [`super`].

use std::collections::HashSet;

use super::{
    collectors::{collect_exit_escaping_locals, collect_locals},
    Walker,
};
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, HirStmtRewrite, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirType, HirVariableDecl,
    LocalId, TypeId,
};

impl Walker<'_> {
    pub(super) fn fresh_id(&mut self) -> HirNodeId {
        self.ids.fresh()
    }

    /// The owning bindings to release, in LIFO drop order (innermost
    /// scope first, reverse registration within each scope), across scopes
    /// `[from..]` and keeping only those `keep` accepts. Shared core of the
    /// three scope-exit dec emitters.
    fn decs_to_emit(&self, from: usize, keep: impl Fn(LocalId) -> bool) -> Vec<LocalId> {
        self.scopes[from..]
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev().copied())
            .filter(|&id| keep(id))
            .collect()
    }

    /// Emit decs for every owning binding in scope, LIFO, skipping any
    /// the exit expression still reads — decrementing a binding the caller
    /// is about to read would free its storage while it's still live.
    pub(super) fn emit_exit_decs(
        &mut self,
        out: &mut Vec<HirStmt>,
        skip: &HashSet<LocalId>,
        span: Span,
    ) {
        for local in self.decs_to_emit(0, |id| !skip.contains(&id)) {
            out.push(self.mk_dec_stmt(local, span));
        }
    }

    /// The scope-exit cleanups active at a call site (the exact list
    /// `emit_exit_decs` would push on a `Return`/`Throw`, no skips), built
    /// rather than emitted. Snapshotted so codegen's post-call unwind edge
    /// can re-run them when an exception propagates out of the frame.
    /// Each call mints fresh node ids, so two call sites get
    /// independent statement copies.
    fn active_unwind_decs(&mut self, span: Span) -> Vec<HirStmt> {
        self.decs_to_emit(0, |_| true)
            .into_iter()
            .map(|local| self.mk_dec_stmt(local, span))
            .collect()
    }

    /// Stamp each `Call` in `expr` with the owned-local cleanups active
    /// here (keyed by the call's `HirNodeId`) so codegen's post-call
    /// unwind edge can re-run them when the call throws past a try-less
    /// frame. A call with nothing to release stays unstamped.
    ///
    /// Conservative on nesting: a call inside a block-expression is stamped
    /// with this outer scope, missing that block's own bindings — an
    /// under-clean (rare leak), never a double-free.
    pub(super) fn stamp_throwing_calls(&mut self, expr: &HirExpr, span: Span) {
        let mut collector = CallIdCollector { ids: Vec::new() };
        collector.visit_expr(expr);
        for id in collector.ids {
            if self.unwind_stamps.contains_key(&id) {
                continue;
            }
            let decs = self.active_unwind_decs(span);
            if !decs.is_empty() {
                self.unwind_stamps.insert(id, decs);
            }
        }
    }

    /// Stamp the throwing call(s) in a block's tail-expression
    /// (`block.result`) with the unwind cleanups active *now*. The caller
    /// times the invocation against the scope stack: with this block's
    /// frame still pushed when the result is evaluated before its decs
    /// (hoist), or after the pop when the fall-through decs already
    /// released the frame — so the snapshot never re-frees a local the
    /// fall-through path already dropped.
    pub(super) fn stamp_tail_throw(&mut self, block: &HirBlock) {
        if let Some(result) = &block.result {
            let result = result.clone();
            self.stamp_throwing_calls(&result, block.span);
        }
    }

    /// Finalize a block after its statements are rewritten: stamp the
    /// tail-expression's throwing calls, pop this scope frame, then emit
    /// its fall-through decs (or hoist the result past them). Splits the
    /// scope-exit mechanics out of [`super::Walker::rewrite_block`].
    pub(super) fn finalize_block_tail(
        &mut self,
        block: &mut HirBlock,
        rewritten: &mut Vec<HirStmt>,
    ) {
        // A trailing statement that diverges on every path means control
        // never reaches the fall-through — its inner `return` already
        // flushed the decs, so appending decs here would be unreachable IR
        // (and a spurious missing-return). See [`super::terminates::stmt_exits`].
        let ends_on_terminator = rewritten.last().is_some_and(super::terminates::stmt_exits);

        // `hoist`: the tail result reads a binding this frame drops, so it
        // is evaluated *before* those decs (bound into a temp first). The
        // same flag says whether this frame's owned locals are still live
        // if the result's call throws. Computed off the still-pushed frame.
        // A returnable-POD tail reading through *any* local of this frame is
        // hoisted too: the local may borrow-alias an owned binding's heap
        // storage (`{ let p = b.get(); p.x }`), and a scalar copy bound
        // before the decs cannot dangle — mirror of the `Return` POD hoist.
        let hoist = !ends_on_terminator
            && block.result.as_ref().is_some_and(|r| {
                let read = collect_locals(r);
                self.scopes.last().is_some_and(|s| {
                    s.iter().any(|id| read.contains(id))
                        || (!s.is_empty() && !read.is_empty() && super::is_returnable_pod(&r.ty))
                })
            });

        // Stamp the tail-expression's throwing call so its owned-local
        // cleanups run on the unwind edge instead of leaking. Hoist case:
        // the frame is still live, stamp before the pop. Otherwise the
        // fall-through decs already released this frame — stamp after the
        // pop, enclosing scopes only, or a restamp would double-free.
        if hoist {
            self.stamp_tail_throw(block);
        }
        let scope = match self.scopes.pop() {
            Some(s) => s,
            None => {
                self.errors
                    .push(crate::error::SemanticError::drop_insertion_scope_imbalance(
                        self.fn_span,
                    ));
                Vec::new()
            }
        };
        if !ends_on_terminator && !hoist {
            self.stamp_tail_throw(block);
        }
        if ends_on_terminator {
            return;
        }
        // The result is evaluated AFTER these statements, so a scope-exit
        // drop emitted here runs BEFORE it — freeing a binding the result
        // still reads (UAF). When the result reads such a binding, hoist it
        // into a temp first, then drop, then yield the temp (mirror of the
        // `Return` hoist in `handle_stmt`).
        if hoist {
            self.hoist_result_past_decs(block, &scope, rewritten);
        } else {
            for &local in scope.iter().rev() {
                let dec = self.mk_dec_stmt(local, block.span);
                rewritten.push(dec);
            }
        }
    }

    /// Bind the block result into a temp, emit this frame's fall-through
    /// decs, and replace the result with a read of the temp. A self-contained
    /// scalar result (`is_returnable_pod`, e.g. a tail `s.n`) is a copy that
    /// cannot alias the freed storage, so every owning binding is released;
    /// any other result may alias an owning binding, so the bindings it
    /// escapes through are kept alive (ownership transfers into the temp).
    /// Mirror of the `Return` hoist in [`super::handle_stmt`].
    fn hoist_result_past_decs(
        &mut self,
        block: &mut HirBlock,
        scope: &[LocalId],
        rewritten: &mut Vec<HirStmt>,
    ) {
        let Some(result) = block.result.take() else {
            return;
        };
        let ty = result.ty.clone();
        let skip = if super::is_returnable_pod(&ty) {
            HashSet::new()
        } else {
            collect_exit_escaping_locals(&result, self.callee_ownership, self.method_fids)
        };
        let (tmp, decl) = self.hoist_into_temp(*result, block.span);
        rewritten.push(decl);
        for &local in scope.iter().rev() {
            if skip.contains(&local) {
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

    /// Walk a loop body : push the current scope depth so any
    /// `Break` / `Continue` inside the body knows where the loop
    /// frame starts, then walk normally. The pop runs even if the
    /// walk short-circuits because each loop kind owns its own
    /// `walk_loop_body` call.
    pub(super) fn walk_loop_body(&mut self, body: &mut HirBlock) {
        self.loop_scope_depth.push(self.scopes.len());
        self.rewrite_block(body);
        self.loop_scope_depth.pop();
    }

    /// Emit decs for every binding registered inside the enclosing
    /// loop body before a `Break` / `Continue` branches out. The
    /// floor is the scope depth recorded by `walk_loop_body` at
    /// loop entry ; bindings declared in outer scopes are released
    /// by their own scope's fall-through or by the function-exit
    /// chain on `Return` / `Throw`.
    pub(super) fn emit_loop_exit_decs(&mut self, out: &mut Vec<HirStmt>, span: Span) {
        let Some(&floor) = self.loop_scope_depth.last() else {
            return;
        };
        for local in self.decs_to_emit(floor, |_| true) {
            let dec = self.mk_dec_stmt(local, span);
            out.push(dec);
        }
    }

    /// Returns the class `TypeId` if `decl.init` is a `StackAlloc`
    /// of a class that owns a user destructor. The cleanup pass
    /// pairs that binding with a `HirStmtKind::StackDtor` so the
    /// dtor runs before the frame pops — without this hook the
    /// dtor would never fire for stack-promoted objects.
    pub(super) fn stack_alloc_class_with_dtor(
        &self,
        decl: &axle_hir::HirVariableDecl,
    ) -> Option<TypeId> {
        let init = decl.init.as_ref()?;
        let HirExprKind::StackAlloc(alloc) = &init.kind else {
            return None;
        };
        if self.destructors.contains(&alloc.ty) {
            Some(alloc.ty)
        } else {
            None
        }
    }

    /// Per-slot cleanup for a local `T[]`'s element type, resolved
    /// against this walker's destructor registry via the shared
    /// [`axle_hir::ArrayElementCleanup::classify`].
    ///
    /// A local `string[]` is [`StringElemOwnership::Borrowed`]: its
    /// elements may be literals, borrows, or aliased into a collection, so
    /// a per-slot free would risk a double-free. Only a collection's
    /// stamped backing field owns its string elements (see `synth_dtor`).
    pub(super) fn classify_array_element(&self, elem: &HirType) -> axle_hir::ArrayElementCleanup {
        axle_hir::ArrayElementCleanup::classify(
            elem,
            |class| self.destructors.contains(&class),
            axle_hir::StringElemOwnership::Borrowed,
        )
    }

    /// Mint a fresh local of type `ty`, registering it for append to the
    /// function's `locals`. Used to hoist a return value before the
    /// scope-exit frees (F3).
    pub(super) fn fresh_local(&mut self, ty: HirType, span: Span) -> LocalId {
        let id = LocalId::new(self.next_local_id);
        self.next_local_id += 1;
        self.new_locals.push(axle_hir::HirLocal {
            id,
            name: format!("__ret{}", id.0),
            ty: ty.clone(),
            span,
            ..Default::default()
        });
        // Keep the type table in sync so a later emit that looks the
        // temp up resolves its type.
        self.local_tys.push((id, ty));
        id
    }

    /// Mint a fresh temp of `init`'s type and return its id together with
    /// a `VariableDecl` statement binding the temp to `init`. The temp's
    /// name is assigned once, by [`Self::fresh_local`]; the decl reuses it
    /// rather than re-spelling the `__ret{n}` convention. Shared by the
    /// `Return` POD-hoist ([`super::handle_stmt`]) and the block-result
    /// hoist ([`super::Walker::rewrite_block`]).
    pub(super) fn hoist_into_temp(&mut self, init: HirExpr, span: Span) -> (LocalId, HirStmt) {
        let ty = init.ty.clone();
        let tmp = self.fresh_local(ty.clone(), span);
        let name = self
            .new_locals
            .last()
            .map(|l| l.name.clone())
            .unwrap_or_default();
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: tmp,
                name,
                ty,
                init: Some(init),
                mutability: axle_common::Mutability::Mutable,
            }),
            span,
        );
        (tmp, decl)
    }

    /// `true` when at least one owning binding is registered for
    /// scope-exit cleanup. A returnable-POD return value is a scalar copy,
    /// so hoisting it into a temp before those frees is always sound — and
    /// necessary when the value reads through a local that *borrow-aliases*
    /// an owning binding's heap storage (`let p = b.get(); return p.x;`),
    /// an aliasing relation this conservative pass does not track. Drives
    /// the return-value POD hoist.
    pub(super) fn has_owning_binding_in_scope(&self) -> bool {
        self.scopes.iter().flatten().next().is_some()
    }

    /// `true` when `expr` reads an owning binding that does **not** alias
    /// the value it produces (`escaping`) — a scratch passed borrowed into
    /// the returned call. Such a binding is freeable, but only once the
    /// value is evaluated, so its presence drives the return-value hoist.
    pub(super) fn reads_freeable_owning_binding(
        &self,
        expr: &HirExpr,
        escaping: &HashSet<LocalId>,
    ) -> bool {
        let read = collect_locals(expr);
        self.scopes
            .iter()
            .flatten()
            .any(|id| read.contains(id) && !escaping.contains(id))
    }

    /// `true` when `init` is a `Call` to a function that provably returns
    /// a freshly-allocated owned object (`returns_owned_fresh`). Gates the
    /// `Call`-init `DropOwnedObject` registration: a callee returning an
    /// alias (`return this` builder chaining, a returned parameter) is
    /// `false`, so its binding is never registered — registering it would
    /// double-free the shared backing (or `libc::free` a stack-promoted
    /// receiver).
    pub(super) fn call_returns_fresh_owned(&self, init: Option<&HirExpr>) -> bool {
        let Some(init) = init else {
            return false;
        };
        let HirExprKind::Call(call) = &init.kind else {
            return false;
        };
        let fid = crate::hir_passes::escape::resolve_call_fid(&call.target, self.method_fids);
        fid.is_some_and(|f| {
            self.returns_owned_fresh
                .get(f as usize)
                .is_some_and(|&fresh| fresh)
        })
    }
}

/// Collect the `HirNodeId` of every `Call` expression in a subtree.
/// Used by [`Walker::stamp_throwing_calls`] to key the per-call-site
/// unwind-cleanup snapshots. Descends through every expression node
/// (including block / lambda children) — over-collection is harmless:
/// an extra stamp is read only on a throwing call's unwind edge, and
/// at worst carries an outer-scope cleanup list (a leak, never a
/// double-free; see `stamp_throwing_calls`).
struct CallIdCollector {
    ids: Vec<HirNodeId>,
}

impl HirVisit for CallIdCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Allocation expressions invoke a constructor — a throwing
        // ctor unwinds exactly like a throwing call, so their node
        // ids carry the same cleanup stamp (codegen's `invoke_ctor`
        // reads it on the post-ctor unwind edge). `Await` /
        // `AwaitTimeout` likewise poll for a coroutine/thread throw
        // after the runtime consume (see codegen `await_op`), so their
        // node ids must carry the cleanup stamp too — otherwise the
        // owned locals live across the await leak on that unwind edge.
        if matches!(
            expr.kind,
            HirExprKind::Call(_)
                | HirExprKind::HeapAlloc(_)
                | HirExprKind::StackAlloc(_)
                | HirExprKind::ArenaAlloc(_)
                | HirExprKind::SharedAlloc(_)
                | HirExprKind::Await(_)
                | HirExprKind::AwaitTimeout(_)
        ) {
            self.ids.push(expr.id);
        }
        walk_hir_expr(self, expr);
    }
}
