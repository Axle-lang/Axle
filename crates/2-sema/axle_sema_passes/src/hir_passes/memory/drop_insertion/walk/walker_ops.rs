//! [`Walker`] helper operations shared by the statement dispatcher
//! (`walk::stmt`) and the per-binding emitter
//! (`walk::emit_dec`): scope-exit dec emission (function exit, loop
//! exit), loop-body scope tracking, and the return-value temp minter.
//! Deciding *which* cleanup a binding owes is `bindings::classify`.
//!
//! These are the cleanup-mechanics of the pass; the block-walk driver
//! and the owning-type predicates stay in [`super`].

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, HirStmtRewrite, HirVisit};
use axle_hir::{
    build, naming, CleanupSetId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirStmt,
    HirStmtKind, HirType, HirVariableDecl, LocalId, UnwindCleanups,
};

use axle_hir_facts::cfg::unwind;

use axle_sema_kernel::ownership::Raise;

use super::exit_value::ExitChain;
use super::terminates;
use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ExitEdge};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::Raised;

/// What a raising site releases itself — its list and the set that list is —
/// and the entries withheld from it for the handlers of this frame.
struct ActiveUnwind {
    stmts: Vec<HirStmt>,
    set: CleanupSetId,
    withheld: Vec<Vec<CleanupEntry>>,
}

/// The id-derived name a hoisted return-value temp carries. Single-sourced
/// so [`Walker::hoist_into_temp`] reconstructs it from the id alone instead
/// of reading the just-minted local back out of the minter.
fn ret_temp_name(id: LocalId) -> String {
    naming::return_temp_name(id.0)
}

impl Walker<'_> {
    /// Report a frame stack that drifted from the block structure. The kernel
    /// refused the operation and changed nothing, so nothing is released from a
    /// slice that does not exist.
    pub(in super::super) fn report_drift(&mut self) {
        self.errors
            .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span));
    }

    /// What a site raising `raised` owes, split by who runs it: the innermost
    /// `try` that receives it sets the floor.
    ///
    /// A raise runs only the entries whose paths include a raising edge: the
    /// one place every unwind edge and `throw` reads its list from, so a release
    /// owed at normal exits only cannot reach one.
    pub(super) fn raise_of(&self, raised: &Raised) -> Raise<CleanupEntry> {
        let types = self.tables.types;
        let mut raise = self.exits.raising(|frame| frame.receives(raised, types));
        let runs_on_unwind = |entry: &CleanupEntry| entry.exit_paths().runs_on(ExitEdge::Raising);
        raise.released.retain(runs_on_unwind);
        for level in &mut raise.withheld {
            level.retain(runs_on_unwind);
        }
        raise
    }

    /// Emit `entries` in the order given, until one leaves the function.
    pub(super) fn emit_entries(
        &mut self,
        out: &mut Vec<HirStmt>,
        entries: Vec<CleanupEntry>,
        edge: ExitEdge,
        span: Span,
    ) {
        for entry in self.batch(entries, edge) {
            if self.push_entry(out, entry, span) {
                return;
            }
        }
    }

    /// Append one frame entry to `out` and report whether it left the
    /// function.
    ///
    /// A deferred body may itself be a `return` / `throw` / `break`. It
    /// supersedes everything registered before it — an exit taken from
    /// inside the exit chain is still an exit — so the emitter stops there
    /// rather than trailing statements no path can reach.
    pub(super) fn push_entry(
        &mut self,
        out: &mut Vec<HirStmt>,
        entry: CleanupEntry,
        span: Span,
    ) -> bool {
        match entry {
            CleanupEntry::Release(local)
            | CleanupEntry::ReleaseAfterTasks(local)
            | CleanupEntry::ReleaseOnRaise(local) => {
                let dec = self.mk_dec_stmt(local, span);
                // The one door every exit, jump and unwind edge emits a release
                // through, so a name handed on some paths reads its flag at all of
                // them.
                let dec = self.guarded_by_drop_flag(local, dec, span);
                out.push(dec);
                false
            }
            CleanupEntry::Defer(body) => {
                let mut body = *body;
                // One registration, one copy per exit it reaches. Each copy
                // takes fresh node ids: a fact keyed by `HirNodeId` must name
                // one statement, and two copies sharing an id would have the
                // same entry answer for both.
                build::refresh_stmt_ids(&mut body, self.ids);
                let exits = terminates::stmt_exits(&body);
                out.push(body);
                exits
            }
            CleanupEntry::ReleaseWrittenField(mut release) => {
                // One template, one copy per unwind edge: each copy takes
                // fresh node ids so a fact keyed by `HirNodeId` names one
                // statement.
                for stmt in &mut release {
                    build::refresh_stmt_ids(stmt, self.ids);
                }
                out.extend(release);
                false
            }
        }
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
        let chain = self.return_chain(skip);
        self.emit_chain(out, chain, span);
    }

    /// What a `return` runs: every open frame, sparing the bindings of `skip`.
    pub(super) fn return_chain(&self, skip: &HashSet<LocalId>) -> ExitChain {
        ExitChain::sparing(self.exits.leaving_body(), skip, ExitEdge::Normal)
    }

    /// The scope-exit cleanups active at a site raising `raised`, down to the
    /// floor of the `try` that receives it, built rather than emitted. Codegen
    /// replays them on the post-call unwind edge, which either dispatches into
    /// a `try` of this frame or propagates out of it — the floor is what makes
    /// the one list right for both.
    ///
    /// Each call mints fresh node ids, so two sites get independent statement
    /// copies.
    ///
    /// `ran` is the chain the exit has already emitted ahead of the site: what
    /// it released is gone, so the edge leaves it out and replays only what is
    /// still owned.
    fn active_unwind_decs(&mut self, raised: &Raised, span: Span, ran: &ExitChain) -> ActiveUnwind {
        let mut raise = self.raise_of(raised);
        raise.released.retain(|entry| !ran.has_run(entry));
        let set = self.cleanup_set_of(&raise.released);
        ActiveUnwind {
            stmts: self.release_batch(raise.released, span),
            set,
            withheld: raise.withheld,
        }
    }

    /// Stamp each `Call` in `expr` with the owned-local cleanups active
    /// here (keyed by the call's `HirNodeId`) so codegen's post-call
    /// unwind edge can re-run them, into this frame's `try` or out of it.
    ///
    /// The first reading of a site decides it, and an empty list is a
    /// decision too.
    ///
    /// A value-position block is rewritten before the statement holding it, so
    /// a call inside `f() catch _ { … }` is read first under its `try`'s floor
    /// and again as part of the enclosing initialiser. Letting the second
    /// reading fill an empty first one stamps the call at the frame's floor,
    /// and the edge into the `catch` releases a local the scope exit releases
    /// again.
    pub(in super::super) fn stamp_throwing_calls(&mut self, expr: &HirExpr, span: Span) {
        self.stamp_throwing_calls_past(expr, span, &ExitChain::default());
    }

    /// [`Self::stamp_throwing_calls`] for a value an exit evaluates after
    /// `ran`: the one door that stamps a site against a chain already
    /// emitted, so a `return` and a `throw` replay only what the chain left.
    pub(super) fn stamp_throwing_calls_past(
        &mut self,
        expr: &HirExpr,
        span: Span,
        ran: &ExitChain,
    ) {
        for (id, target) in CallIdCollector::of(expr).ids {
            if self.unwind_stamps.contains_key(&id) {
                continue;
            }
            let is_call = target.is_some();
            let raised = self.raised_at(target);
            let active = self.active_unwind_decs(&raised, span, ran);
            let withheld = match is_call {
                true => self.withheld_unwind_decs(active.withheld, span),
                false => Vec::new(),
            };
            self.unwind_stamps.insert(
                id,
                UnwindCleanups {
                    stmts: active.stmts,
                    id: active.set,
                    withheld,
                },
            );
        }
    }

    /// The statements that release `entries` in order, up to the first that
    /// leaves the function.
    pub(in super::super) fn release_batch(
        &mut self,
        entries: Vec<CleanupEntry>,
        span: Span,
    ) -> Vec<HirStmt> {
        let mut out = Vec::new();
        self.emit_entries(&mut out, entries, ExitEdge::Raising, span);
        out
    }

    /// What a collected site can raise: a call's callee declares it, and every
    /// other raising shape — a constructor, an `await`, a `spawn` — names
    /// nothing.
    pub(super) fn raised_at(&self, target: Option<HirCallTarget>) -> Raised {
        target
            .and_then(|t| self.tables.exit_retention.facts.resolve(&t))
            .and_then(|fid| self.tables.declared_throws.get(fid as usize))
            .cloned()
            .unwrap_or(Raised::Unknown)
    }

    /// Walk a loop body : push the current scope depth so any `Break` /
    /// `Continue` inside the body knows where the loop frame starts, then walk
    /// normally.
    ///
    /// The pop runs even if the walk short-circuits because each loop kind owns
    /// its own `walk_loop_body` call.
    pub(super) fn walk_loop_body(&mut self, body: &mut HirBlock) {
        self.exits.enter_loop();
        self.rewrite_block(body);
        if self.exits.leave_loop().is_err() {
            self.report_drift();
        }
    }

    /// Emit decs for every binding registered inside the enclosing
    /// loop body before a `Break` / `Continue` branches out. The
    /// floor is the scope depth recorded by `walk_loop_body` at
    /// loop entry ; bindings declared in outer scopes are released
    /// by their own scope's fall-through or by the function-exit
    /// chain on `Return` / `Throw`.
    ///
    /// A jump with no loop around it releases nothing and reports nothing
    /// here: `flow::check` runs after this pass and refuses it for the user
    /// (E0008), so a drift report would put an internal error beside theirs.
    pub(super) fn emit_loop_exit_decs(&mut self, out: &mut Vec<HirStmt>, span: Span) {
        let Ok(entries) = self.exits.leaving_loop() else {
            return;
        };
        self.emit_entries(out, entries, ExitEdge::Normal, span);
    }

    /// Mint a fresh local of type `ty`, registering it for append to the
    /// function's `locals`. Used to hoist an exit's value before the
    /// scope-exit frees.
    pub(super) fn fresh_local(&mut self, ty: HirType, span: Span) -> LocalId {
        let id = self.minter.fresh(ret_temp_name, ty.clone(), span);
        // Keep the type table in sync so a later emit that looks the
        // temp up resolves its type.
        self.local_tys.insert(id, ty);
        id
    }

    /// Mint a fresh temp of `init`'s type and return its id together with
    /// a `VariableDecl` statement binding the temp to `init`. The temp's
    /// name is assigned once, by [`Self::fresh_local`]; the decl reuses it
    /// rather than re-spelling the `__ret{n}` convention. Shared by the
    /// exit-value hoist of a `return` and a `throw` (`walk::exit_value`) and
    /// the block-result hoist (`walk::walker::Walker::rewrite_block`).
    pub(in super::super) fn hoist_into_temp(
        &mut self,
        init: HirExpr,
        span: Span,
    ) -> (LocalId, HirStmt) {
        let ty = init.ty.clone();
        let tmp = self.fresh_local(ty.clone(), span);
        // The same convention `fresh_local` minted the temp under.
        let name = ret_temp_name(tmp);
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: tmp,
                name,
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            span,
        );
        (tmp, decl)
    }

    /// `true` when at least one owning binding is registered for
    /// scope-exit cleanup.
    ///
    /// A returnable-POD return value is a scalar copy, so hoisting it into a
    /// temp before those frees is always sound — and necessary when the value
    /// reads through a local that *borrow-aliases* an owning binding's heap
    /// storage (`let p = b.get(); return p.x;`), an aliasing relation this
    /// conservative pass does not track. Drives the return-value POD hoist.
    pub(super) fn has_owning_binding_in_scope(&self) -> bool {
        self.exits
            .entries()
            .any(|entry| entry.released_local().is_some())
    }

    /// `true` when `expr` reads an owning binding that does **not** alias
    /// the value it produces (`escaping`) — a scratch passed borrowed into
    /// the returned call. Such a binding is freeable, but only once the
    /// value is evaluated, so its presence drives the return-value hoist.
    ///
    /// A net-zero alias counts as a read of the binding it stands for, and so
    /// does a borrow alias of the owner it points into: the read set closes
    /// over the same relation `escaping` was closed over, so a scratch reached
    /// through `bufferPtr(store)` is seen here as it is spared there.
    pub(super) fn reads_freeable_owning_binding(
        &self,
        expr: &HirExpr,
        escaping: &HashSet<LocalId>,
    ) -> bool {
        let read = self.held_with(self.reads_through(expr));
        self.exits
            .entries()
            .filter_map(CleanupEntry::released_local)
            .any(|id| read.contains(&id) && !escaping.contains(&id))
    }

    /// `true` when `init` is a `Call` to a function that provably returns
    /// a freshly-allocated owned object (`returns_owned_fresh`).
    ///
    /// Gates the `Call`-init `DropOwnedObject` registration: a callee returning
    /// an alias (`return this` builder chaining, a returned parameter) is
    /// `false`, so its binding is never registered — registering it would
    /// double-free the shared backing (or `libc::free` a stack-promoted
    /// receiver).
    pub(in super::super) fn call_returns_fresh_owned(&self, init: Option<&HirExpr>) -> bool {
        let Some(init) = init else {
            return false;
        };
        let HirExprKind::Call(call) = &init.kind else {
            return false;
        };
        self.callee_returns().hands_over(&call.target)
    }

    /// What the callees of the program hand their callers, over the tables this
    /// walk holds.
    pub(in super::super) fn callee_returns(&self) -> CalleeReturns<'_> {
        CalleeReturns {
            facts: self.tables.exit_retention.facts,
            proven: self.tables.returns_owned_fresh,
            dispatch: self.tables.trait_dispatch,
        }
    }

    /// `true` when `init` is a `Call` to a function that provably returns a
    /// fresh heap-env closure (`returns_owned_closure`). Gates the
    /// `Call`-init `DropClosureEnv` registration — the mirror of
    /// [`Self::call_returns_fresh_owned`] for closure environments.
    pub(in super::super) fn call_returns_owned_closure(&self, init: Option<&HirExpr>) -> bool {
        self.closure_env_drop_of(init).is_some()
    }

    /// The env-teardown layout of the heap-env closure `init`'s callee
    /// returns, or `None` when `init` is not such a call.
    ///
    /// Resolves the callee through `facts` and reads its stamped
    /// `returns_owned_closure` entry so the caller's `DropClosureEnv` releases
    /// the exact co-owned `Shared<T>` fields.
    pub(super) fn closure_env_drop_of(
        &self,
        init: Option<&HirExpr>,
    ) -> Option<crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop>
    {
        let HirExprKind::Call(call) = &init?.kind else {
            return None;
        };
        let fid = self.tables.exit_retention.facts.resolve(&call.target)?;
        self.tables.returns_owned_closure.get(fid as usize)?.clone()
    }
}

/// Collect the `HirNodeId` of every `Call` expression in a subtree.
/// Used by [`Walker::stamp_throwing_calls`] to stamp the unwind-cleanup
/// snapshot on each raising site.
///
/// Descends through every expression node and block, but not a lambda: its body
/// raises into its own frame, so [`HirExprKind::Lambda`] is a leaf.
///
/// Over-collection is harmless: an extra stamp is read only on a throwing
/// call's unwind edge, and at worst carries an outer-scope cleanup list (a
/// leak, never a double-free; see [`Walker::stamp_throwing_calls`]).
pub(super) struct CallIdCollector {
    /// Each site, with the call target that names what it raises — `None` for
    /// the raising shapes that name nothing (a constructor, an `await`, a
    /// `spawn`).
    pub(super) ids: Vec<(HirNodeId, Option<HirCallTarget>)>,
}

impl CallIdCollector {
    /// The raising sites of `expr`.
    pub(super) fn of(expr: &HirExpr) -> Self {
        let mut collector = Self { ids: Vec::new() };
        collector.visit_expr(expr);
        collector
    }
}

impl HirVisit for CallIdCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Every raising shape `axle_hir_facts::cfg::unwind` names carries the
        // cleanup stamp a throwing call does, or its live locals leak.
        if unwind::carries_unwind_edge(expr) {
            let target = match &expr.kind {
                HirExprKind::Call(c) => Some(c.target.clone()),
                _ => None,
            };
            self.ids.push((expr.id, target));
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir::{
        ArraySize, CallEffect, FunctionId, HirAllocStrategy, HirAllocation, HirAwait, HirCallExpr,
        HirCallTarget, HirCatchClause, LastDrop, TypeId, WithheldLevel,
    };

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::Fixture;
    use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::{Finally, TryFrame};
    use crate::hir_passes::memory::drop_insertion::walk::exit_value::{ValueOrder, ValueReach};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    fn call_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: sp(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn heap_alloc_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        )
    }

    fn await_expr(id: u32, future: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(future),
                unwind: Default::default(),
            }),
        )
    }

    /// A `Call` expression is a may-throw site: its node id keys the
    /// per-call-site unwind-cleanup snapshot.
    #[test]
    fn test_call_id_collector_collects_call_site() {
        let call = call_expr(7);
        let mut c = CallIdCollector { ids: Vec::new() };
        c.visit_expr(&call);
        assert_eq!(collected_ids(&c), vec![HirNodeId::new(7)]);
    }

    /// A `HeapAlloc` invokes a constructor, so a throwing ctor unwinds
    /// exactly like a throwing call — the alloc's node id is collected.
    #[test]
    fn test_call_id_collector_collects_heap_alloc_site() {
        let alloc = heap_alloc_expr(3);
        let mut c = CallIdCollector { ids: Vec::new() };
        c.visit_expr(&alloc);
        assert_eq!(collected_ids(&c), vec![HirNodeId::new(3)]);
    }

    /// An `Await` polls for a coroutine throw after the runtime consume,
    /// so its node id is collected — and the descent reaches a `Call`
    /// nested in the awaited future, collecting both sites.
    #[test]
    fn test_call_id_collector_collects_await_and_descends_into_future() {
        let awaited = await_expr(4, call_expr(9));
        let mut c = CallIdCollector { ids: Vec::new() };
        c.visit_expr(&awaited);
        let ids = collected_ids(&c);
        assert_eq!(ids.len(), 2, "both the await and the nested call sites");
        assert!(ids.contains(&HirNodeId::new(4)));
        assert!(ids.contains(&HirNodeId::new(9)));
    }

    /// The node ids a collector gathered, dropping the targets.
    fn collected_ids(c: &CallIdCollector) -> Vec<HirNodeId> {
        c.ids.iter().map(|(id, _)| *id).collect()
    }

    /// A call carries the target that names what it raises; every other
    /// raising shape carries none.
    ///
    /// The distinction is what lets a site ask which enclosing `try` receives
    /// it: a callee's declared `throws` answers for a call, and a constructor
    /// or an `await` names nothing, which reads as "every `try` receives it" —
    /// the leaking direction. Collecting the id alone would make every site
    /// the second kind, and the floor would never move.
    #[test]
    fn test_call_id_collector_carries_the_target_only_for_a_call() {
        let mut c = CallIdCollector { ids: Vec::new() };
        c.visit_expr(&call_expr(7));
        c.visit_expr(&heap_alloc_expr(3));
        c.visit_expr(&await_expr(
            4,
            HirExpr::new(
                HirNodeId::new(5),
                sp(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            ),
        ));

        let targets: Vec<bool> = c.ids.iter().map(|(_, t)| t.is_some()).collect();
        assert_eq!(
            targets,
            vec![true, false, false],
            "the call names its callee; the allocation and the await do not"
        );
    }

    /// An expression with no may-throw site (a bare local read, a
    /// literal) collects nothing — no spurious unwind stamp key.
    #[test]
    fn test_call_id_collector_ignores_non_throwing_expr() {
        let read = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let lit = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let mut c = CallIdCollector { ids: Vec::new() };
        c.visit_expr(&read);
        c.visit_expr(&lit);
        assert!(
            c.ids.is_empty(),
            "an expression without a may-throw site must stamp nothing"
        );
    }

    /// A `try` entered once `entered_at` scopes are open.
    struct TryAt {
        entered_at: usize,
        frame: TryFrame,
    }

    /// A `try` carrying a `finally`, which receives every class.
    fn try_with_finally(entered_at: usize) -> TryAt {
        TryAt {
            entered_at,
            frame: TryFrame::open(&[], Finally::Present),
        }
    }

    /// A walker over `fx` with `scopes` open, innermost last, each owing a
    /// release for its locals and entered under the `tries` of its depth, and
    /// `local_tys` typed — the state a throwing site is reached in.
    fn walker_under(
        fx: &mut Fixture,
        scopes: Vec<Vec<LocalId>>,
        tries: Vec<TryAt>,
        local_tys: Vec<(LocalId, HirType)>,
    ) -> Walker<'_> {
        let mut w = Fixture::walker(fx);
        for (depth, locals) in scopes.into_iter().enumerate() {
            for entered in tries.iter().filter(|t| t.entered_at == depth) {
                w.exits.enter_handler(entered.frame.clone());
            }
            w.exits.open().expect("a serial is available");
            for local in locals {
                w.register_cleanup(local);
            }
        }
        w.local_tys = local_tys.into_iter().collect();
        w
    }

    /// [`walker_under`] with no `try` around any scope.
    fn walker_with(
        fx: &mut Fixture,
        scopes: Vec<Vec<LocalId>>,
        local_tys: Vec<(LocalId, HirType)>,
    ) -> Walker<'_> {
        walker_under(fx, scopes, Vec::new(), local_tys)
    }

    /// Three scopes, one `Shared` local each, under `tries`.
    fn three_scopes_under(fx: &mut Fixture, tries: Vec<TryAt>) -> Walker<'_> {
        let locals: Vec<LocalId> = (0..3).map(LocalId::new).collect();
        walker_under(
            fx,
            locals.iter().map(|local| vec![*local]).collect(),
            tries,
            locals.iter().map(|local| (*local, shared_ty())).collect(),
        )
    }

    /// Three scopes under two nested `try`s: the outer opened with one scope
    /// already open, the inner with two. What a leaving exception owes is the
    /// locals declared before the **outermost** `try` — the only ones whose
    /// definition reaches the point codegen replays them at.
    fn scopes_under_two_nested_tries(fx: &mut Fixture) -> Walker<'_> {
        three_scopes_under(fx, vec![try_with_finally(1), try_with_finally(2)])
    }

    /// The withheld levels of a site the innermost `try` receives.
    fn withheld_at_a_received_site(w: &mut Walker<'_>) -> Vec<WithheldLevel> {
        let withheld = w.exits.raising(|_| true).withheld;
        w.withheld_unwind_decs(withheld, sp())
    }

    /// The locals each level releases, innermost `try` first.
    fn released_per_level(levels: &[WithheldLevel]) -> Vec<Vec<LocalId>> {
        levels
            .iter()
            .map(|level| released_locals(&level.stmts))
            .collect()
    }

    fn released_locals(stmts: &[HirStmt]) -> Vec<LocalId> {
        stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                HirStmtKind::Expression(e) => match &e.kind {
                    HirExprKind::RefcountDec { inner, .. } => match inner.kind {
                        HirExprKind::Local(local) => Some(local),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn test_withheld_unwind_decs_stops_at_the_outermost_try() {
        let mut fx = Fixture::new();
        let mut w = scopes_under_two_nested_tries(&mut fx);
        let withheld = withheld_at_a_received_site(&mut w);
        assert_eq!(
            released_per_level(&withheld),
            vec![vec![LocalId::new(1)], vec![LocalId::new(0)]],
            "the local between the two `try`s is owed when the inner one is left"
        );
    }

    /// A site no `try` receives has floor `0`: its own list already releases
    /// every scope, so a withheld list would release the locals before the `try`
    /// twice.
    #[test]
    fn test_withheld_unwind_decs_for_a_site_no_try_receives_is_empty() {
        let mut fx = Fixture::new();
        let mut w = scopes_under_two_nested_tries(&mut fx);
        let withheld = w.exits.raising(|_| false).withheld;
        assert!(w.withheld_unwind_decs(withheld, sp()).is_empty());
    }

    /// With no `try` in the frame nothing is owed after the fact: the site's own
    /// list already covers every scope.
    #[test]
    fn test_withheld_unwind_decs_without_a_try_is_empty() {
        let mut fx = Fixture::new();
        let mut w = three_scopes_under(&mut fx, Vec::new());
        assert!(withheld_at_a_received_site(&mut w).is_empty());
    }

    /// An `async fn`'s locals move into the coroutine frame after this pass, so a
    /// list naming them would address storage that no longer exists.
    #[test]
    fn test_withheld_unwind_decs_in_an_async_body_is_empty() {
        let mut fx = Fixture::new();
        let mut w = scopes_under_two_nested_tries(&mut fx);
        w.in_async_body = true;
        assert!(withheld_at_a_received_site(&mut w).is_empty());
    }

    /// A catch clause accepting exactly the class `class`.
    fn catch_clause(class: TypeId) -> HirCatchClause {
        HirCatchClause {
            exception_types: vec![HirType::User(class)],
            variable: LocalId::new(0),
            variable_name: "e".to_string(),
            body: HirBlock::new(Vec::new(), sp()),
            span: sp(),
            frame_field: None,
            binding_owned: false,
        }
    }

    /// The `try` receives `B` and the call declares `A`, which no clause names:
    /// the site leaves the frame, its own list releases every scope, and the
    /// withheld list must release none of them again.
    #[test]
    fn test_stamp_throwing_calls_never_withholds_what_the_site_already_releases() {
        const RAISED: TypeId = TypeId::new(1);
        const CAUGHT: TypeId = TypeId::new(2);
        let mut fx = Fixture::new();
        fx.declared_throws = vec![Raised::Declared(vec![RAISED])];
        let narrow_try = TryAt {
            entered_at: 1,
            frame: TryFrame::open(&[catch_clause(CAUGHT)], Finally::Absent),
        };
        let mut w = three_scopes_under(&mut fx, vec![narrow_try]);
        w.stamp_throwing_calls(&call_expr(7), sp());
        let stamp = &fx.unwind_stamps[&HirNodeId::new(7)];
        assert_eq!(released_locals(&stamp.stmts).len(), 3);
        assert!(
            stamp.withheld.is_empty(),
            "a site the try does not receive releases the whole frame itself"
        );
    }

    /// A call stamps its withheld list; a node that is not a call does not.
    #[test]
    fn test_stamp_throwing_calls_stamps_withheld_on_a_call_only() {
        let mut fx = Fixture::new();
        let mut w = scopes_under_two_nested_tries(&mut fx);
        w.stamp_throwing_calls(&call_expr(7), sp());
        w.stamp_throwing_calls(&heap_alloc_expr(8), sp());
        let call = &fx.unwind_stamps[&HirNodeId::new(7)];
        let alloc = &fx.unwind_stamps[&HirNodeId::new(8)];
        assert_eq!(
            released_per_level(&call.withheld),
            vec![vec![LocalId::new(1)], vec![LocalId::new(0)]]
        );
        assert!(alloc.withheld.is_empty());
    }

    /// A `Call` executed while an owned (`Shared`) binding is in scope is
    /// stamped: its node id keys the active cleanup snapshot, and the
    /// snapshot holds that binding's `RefcountDec`.
    #[test]
    fn test_stamp_throwing_calls_stamps_live_owned_cleanup() {
        let mut fx = Fixture::new();
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0)]],
            vec![(LocalId::new(0), shared_ty())],
        );
        let call = call_expr(7);
        w.stamp_throwing_calls(&call, sp());
        let stamped = fx
            .unwind_stamps
            .get(&HirNodeId::new(7))
            .expect("a call with a live owned binding must be stamped");
        assert_eq!(stamped.stmts.len(), 1, "one cleanup per live owned binding");
        assert!(
            matches!(&stamped.stmts[0].kind, HirStmtKind::Expression(e)
                if matches!(e.kind, HirExprKind::RefcountDec { .. })),
            "the stamped cleanup must be the Shared binding's RefcountDec"
        );
    }

    /// A call with nothing to release is decided with an empty list, so a
    /// later reading of the same site from an enclosing statement cannot
    /// stamp it at a shallower floor. `run` drops the empty entries before the
    /// map reaches the program.
    #[test]
    fn test_stamp_throwing_calls_without_owned_binding_stamps_nothing() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![Vec::new()], Vec::new());
        let call = call_expr(7);
        w.stamp_throwing_calls(&call, sp());
        assert_eq!(
            fx.unwind_stamps
                .get(&HirNodeId::new(7))
                .map(|s| s.stmts.len()),
            Some(0),
            "a call with no live owned binding is decided with nothing to release"
        );
    }

    /// `count` `Shared<T>` locals, numbered from zero.
    fn shared_locals(count: u32) -> Vec<(LocalId, HirType)> {
        (0..count).map(|i| (LocalId::new(i), shared_ty())).collect()
    }

    /// A quiet value that is recognisable, so a test can tell it from the
    /// releases around it.
    fn marker_value() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(90),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        )
    }

    /// A `defer` body that is one recognisable statement.
    fn marker_stmt() -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(marker_value()), sp())
    }

    fn is_marker(stmt: &HirStmt) -> bool {
        matches!(&stmt.kind, HirStmtKind::Expression(e)
            if matches!(e.kind, HirExprKind::IntLiteral(7)))
    }

    /// The local and the verdict of each `RefcountDec` in `stmts`, in order.
    fn refcount_verdicts(stmts: &[HirStmt]) -> Vec<(LocalId, bool)> {
        stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                HirStmtKind::Expression(e) => match &e.kind {
                    HirExprKind::RefcountDec {
                        inner, last_drop, ..
                    } => match inner.kind {
                        HirExprKind::Local(local) => {
                            Some((local, matches!(last_drop, LastDrop::RuledOut)))
                        }
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// The releases of a `return` run last-registered-first, so a binding is
    /// released before the one declared above it.
    #[test]
    fn test_release_batch_of_three_shared_locals_runs_last_registered_first() {
        let mut fx = Fixture::new();
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0), LocalId::new(1), LocalId::new(2)]],
            shared_locals(3),
        );
        let entries = w.exits.leaving_body();
        let stmts = w.release_batch(entries, sp());
        assert_eq!(
            released_locals(&stmts),
            vec![LocalId::new(2), LocalId::new(1), LocalId::new(0)]
        );
    }

    /// A value that aliases one binding keeps that binding alive: the skip set
    /// removes exactly that release and leaves the order of the others.
    #[test]
    fn test_emit_exit_decs_skips_the_named_binding_and_keeps_the_order_of_the_rest() {
        let mut fx = Fixture::new();
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0), LocalId::new(1), LocalId::new(2)]],
            shared_locals(3),
        );
        let skip: HashSet<LocalId> = [LocalId::new(1)].into_iter().collect();
        let mut out = Vec::new();
        w.emit_exit_decs(&mut out, &skip, sp());
        assert_eq!(
            released_locals(&out),
            vec![LocalId::new(2), LocalId::new(0)]
        );
    }

    /// A binding in an inner block is released before one in the block around it,
    /// so an exit from the inner block never frees storage the outer one reads.
    #[test]
    fn test_emit_exit_decs_releases_an_inner_scope_before_the_outer_one() {
        let mut fx = Fixture::new();
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0)], vec![LocalId::new(1)]],
            shared_locals(2),
        );
        let mut out = Vec::new();
        w.emit_exit_decs(&mut out, &HashSet::new(), sp());
        assert_eq!(
            released_locals(&out),
            vec![LocalId::new(1), LocalId::new(0)]
        );
    }

    /// A jump out of a loop releases the frames its body opened, not the block
    /// the loop sits in.
    #[test]
    fn test_emit_loop_exit_decs_releases_only_the_loop_body_frames() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.local_tys = shared_locals(2).into_iter().collect();
        w.exits.open().expect("a serial is available");
        w.register_cleanup(LocalId::new(0));
        w.exits.enter_loop();
        w.exits.open().expect("a serial is available");
        w.register_cleanup(LocalId::new(1));
        let mut out = Vec::new();
        w.emit_loop_exit_decs(&mut out, sp());
        assert_eq!(released_locals(&out), vec![LocalId::new(1)]);
    }

    /// A loop body that owns nothing lets a jump out of it release nothing, even
    /// with an owner live in the block around the loop.
    #[test]
    fn test_emit_loop_exit_decs_with_no_body_owner_releases_nothing_outside_the_loop() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.local_tys = shared_locals(1).into_iter().collect();
        w.exits.open().expect("a serial is available");
        w.register_cleanup(LocalId::new(0));
        w.exits.enter_loop();
        w.exits.open().expect("a serial is available");
        let mut out = Vec::new();
        w.emit_loop_exit_decs(&mut out, sp());
        assert!(
            out.is_empty(),
            "the outer owner belongs to the function's exit"
        );
    }

    /// A `break` or `continue` outside any loop has no frames to release, and the
    /// owners of the block around it are left to the exit that owns them.
    #[test]
    fn test_emit_loop_exit_decs_outside_any_loop_releases_nothing() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![vec![LocalId::new(0)]], shared_locals(1));
        let mut out = Vec::new();
        w.emit_loop_exit_decs(&mut out, sp());
        assert!(out.is_empty());
    }

    /// Under nested loops a jump releases only the innermost loop's frames.
    #[test]
    fn test_emit_loop_exit_decs_under_nested_loops_releases_only_the_innermost() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.local_tys = shared_locals(3).into_iter().collect();
        w.exits.open().expect("a serial is available");
        w.register_cleanup(LocalId::new(0));
        w.exits.enter_loop();
        w.exits.open().expect("a serial is available");
        w.register_cleanup(LocalId::new(1));
        w.exits.enter_loop();
        w.exits.open().expect("a serial is available");
        w.register_cleanup(LocalId::new(2));
        let mut out = Vec::new();
        w.emit_loop_exit_decs(&mut out, sp());
        assert_eq!(released_locals(&out), vec![LocalId::new(2)]);
    }

    /// A value that aliases every binding in scope keeps all of them: the exit
    /// emits nothing and the value is returned over intact.
    #[test]
    fn test_emit_exit_decs_skipping_every_binding_emits_nothing() {
        let mut fx = Fixture::new();
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0), LocalId::new(1)]],
            shared_locals(2),
        );
        let skip: HashSet<LocalId> = [LocalId::new(0), LocalId::new(1)].into_iter().collect();
        let mut out = Vec::new();
        w.emit_exit_decs(&mut out, &skip, sp());
        assert!(out.is_empty());
    }

    /// A return has something to release only when a binding is registered in an
    /// open frame; an empty block registers nothing.
    #[test]
    fn test_has_owning_binding_in_scope_follows_the_registered_bindings() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![Vec::new()], Vec::new());
        assert!(!w.has_owning_binding_in_scope());
        w.register_cleanup(LocalId::new(0));
        assert!(w.has_owning_binding_in_scope());
    }

    /// A `defer` in an open frame is owed at every `return`, which is what makes
    /// a `return` carrying a value compute that value first.
    #[test]
    fn test_return_chain_carries_a_defer_registered_in_an_open_frame() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![Vec::new()], Vec::new());
        assert_eq!(
            w.return_chain(&HashSet::new())
                .value_order(ValueReach::Quiet),
            ValueOrder::InTerminator
        );
        w.exits
            .register(CleanupEntry::Defer(Box::new(marker_stmt())))
            .expect("a frame is open");
        assert_eq!(
            w.return_chain(&HashSet::new())
                .value_order(ValueReach::Quiet),
            ValueOrder::BeforeChain
        );
    }

    /// A `defer` written after a binding runs before that binding's release: it
    /// may read what was declared, so it must run while the binding is whole.
    #[test]
    fn test_emit_exit_decs_runs_a_defer_registered_after_a_release_first() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![vec![LocalId::new(0)]], shared_locals(1));
        w.exits
            .register(CleanupEntry::Defer(Box::new(marker_stmt())))
            .expect("a frame is open");
        let mut out = Vec::new();
        w.emit_exit_decs(&mut out, &HashSet::new(), sp());
        assert!(out.first().is_some_and(is_marker));
        assert_eq!(released_locals(&out), vec![LocalId::new(0)]);
    }

    /// A `defer` written before a binding runs after that binding's release, the
    /// binding being the later declaration and so the first to run.
    #[test]
    fn test_emit_exit_decs_runs_a_defer_registered_before_a_release_last() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![Vec::new()], shared_locals(1));
        w.exits
            .register(CleanupEntry::Defer(Box::new(marker_stmt())))
            .expect("a frame is open");
        w.register_cleanup(LocalId::new(0));
        let mut out = Vec::new();
        w.emit_exit_decs(&mut out, &HashSet::new(), sp());
        assert_eq!(released_locals(&out), vec![LocalId::new(0)]);
        assert!(out.last().is_some_and(is_marker));
    }

    /// A call's stamp is decided by its first reading: a later reading of the same
    /// site, with another owner now live, keeps the list it was given first.
    #[test]
    fn test_stamp_throwing_calls_keeps_the_first_reading_when_more_owners_are_live() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![vec![LocalId::new(0)]], shared_locals(2));
        w.stamp_throwing_calls(&call_expr(7), sp());
        w.register_cleanup(LocalId::new(1));
        w.stamp_throwing_calls(&call_expr(7), sp());
        let stamp = &fx.unwind_stamps[&HirNodeId::new(7)];
        assert_eq!(
            released_locals(&stamp.stmts),
            vec![LocalId::new(0)],
            "the second reading must not widen the first reading's list"
        );
    }

    /// A call after its inner block has closed replays only the owners still
    /// open: the block's own binding is no longer live at the call.
    #[test]
    fn test_stamp_throwing_calls_after_a_closed_scope_replays_only_the_open_one() {
        let mut fx = Fixture::new();
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0)], vec![LocalId::new(1)]],
            shared_locals(2),
        );
        w.exits.close().expect("the inner frame is open");
        w.stamp_throwing_calls(&call_expr(7), sp());
        let stamp = &fx.unwind_stamps[&HirNodeId::new(7)];
        assert_eq!(released_locals(&stamp.stmts), vec![LocalId::new(0)]);
    }

    /// A live `T[]` is released in a call's replayed list by `FreeArray`, so the
    /// unwind edge frees the buffer rather than leaking it.
    #[test]
    fn test_stamp_throwing_calls_replays_a_live_array_as_free_array() {
        let mut fx = Fixture::new();
        let array = HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        };
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0)]],
            vec![(LocalId::new(0), array)],
        );
        w.stamp_throwing_calls(&call_expr(7), sp());
        let stamp = &fx.unwind_stamps[&HirNodeId::new(7)];
        assert!(
            matches!(stamp.stmts.first().map(|s| &s.kind),
                Some(HirStmtKind::FreeArray { ptr, .. })
                    if matches!(ptr.kind, HirExprKind::Local(id) if id == LocalId::new(0))),
            "the unwind edge must free the live buffer"
        );
    }

    /// A site with no may-throw shape stamps nothing: the table holds only the
    /// sites a call or an allocation can raise from.
    #[test]
    fn test_stamp_throwing_calls_on_a_literal_stamps_nothing() {
        let mut fx = Fixture::new();
        let mut w = walker_with(&mut fx, vec![vec![LocalId::new(0)]], shared_locals(1));
        let literal = HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        w.stamp_throwing_calls(&literal, sp());
        assert!(fx.unwind_stamps.is_empty());
    }

    /// Two aliased shares live at one call: the one released first is ruled out
    /// and the last keeps its test, in the order the unwind edge replays them.
    #[test]
    fn test_stamp_throwing_calls_marks_the_first_of_two_aliased_shares_ruled_out() {
        let mut fx = Fixture::new();
        let mut w = walker_with(
            &mut fx,
            vec![vec![LocalId::new(0), LocalId::new(1)]],
            shared_locals(2),
        );
        w.shared_roots.insert(LocalId::new(0), LocalId::new(1));
        w.stamp_throwing_calls(&call_expr(7), sp());
        let stamp = &fx.unwind_stamps[&HirNodeId::new(7)];
        assert_eq!(
            refcount_verdicts(&stamp.stmts),
            vec![(LocalId::new(1), true), (LocalId::new(0), false)]
        );
    }
}
