//! [`Walker`] helper operations shared by the statement dispatcher
//! ([`super::handle_stmt`]) and the per-binding emitter
//! ([`super::emit_dec`]): scope-exit dec emission (function exit, loop
//! exit), loop-body scope tracking, and the return-value temp minter.
//! Deciding *which* cleanup a binding owes is [`super::classify`].
//!
//! These are the cleanup-mechanics of the pass; the block-walk driver
//! and the owning-type predicates stay in [`super`].

use std::collections::HashSet;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, HirStmtRewrite, HirVisit};
use axle_hir::{
    build, naming, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind,
    HirType, HirVariableDecl, LocalId,
};

use axle_hir_facts::cfg::unwind;

use super::collectors::collect_locals;
use super::unwind_reach::{self, Raised};
use super::{terminates, CleanupEntry, Walker};

/// The id-derived name a hoisted return-value temp carries. Single-sourced
/// so [`Walker::hoist_into_temp`] reconstructs it from the id alone instead
/// of reading the just-minted local back out of the minter.
fn ret_temp_name(id: LocalId) -> String {
    naming::return_temp_name(id.0)
}

impl Walker<'_> {
    /// What runs at a scope exit, in LIFO order (innermost scope first,
    /// reverse registration within each scope), across scopes `[from..]`.
    ///
    /// `keep` filters the *releases* only. A deferred body always runs: it
    /// is source the user wrote for this exit, and the escape analysis that
    /// spares a binding the exit value aliases has nothing to say about it.
    /// Shared core of the three scope-exit emitters.
    fn entries_to_emit(&self, from: usize, keep: impl Fn(LocalId) -> bool) -> Vec<CleanupEntry> {
        self.scopes[from..]
            .iter()
            .rev()
            .flat_map(|s| s.entries.iter().rev().cloned())
            .filter(|e| match e {
                CleanupEntry::Release(id) => keep(*id),
                CleanupEntry::Defer(_) => true,
            })
            .collect()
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
            CleanupEntry::Release(local) => {
                let dec = self.mk_dec_stmt(local, span);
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
        self.emit_decs_from(0, out, skip, span);
    }

    /// [`Self::emit_exit_decs`] for a `throw`: an exception a `try` in this
    /// frame receives is handled here, so only the bindings that body
    /// registered are released — the handler reads the rest. One no `try`
    /// receives leaves the function, and every binding goes.
    pub(super) fn emit_throw_exit_decs(
        &mut self,
        out: &mut Vec<HirStmt>,
        skip: &HashSet<LocalId>,
        raised: &Raised,
        span: Span,
    ) {
        let floor = unwind_reach::floor_for(&self.try_frames, raised, self.types);
        self.emit_decs_from(floor, out, skip, span);
    }

    /// The decs of scopes `[floor..]`, skipping the bindings in `skip`, until
    /// one entry leaves the function.
    fn emit_decs_from(
        &mut self,
        floor: usize,
        out: &mut Vec<HirStmt>,
        skip: &HashSet<LocalId>,
        span: Span,
    ) {
        for entry in self.entries_to_emit(floor, |id| !skip.contains(&id)) {
            if self.push_entry(out, entry, span) {
                return;
            }
        }
    }

    /// The scope-exit cleanups active at a site raising `raised`, down to the
    /// floor [`super::unwind_reach::floor_for`] gives it, built rather than
    /// emitted. Codegen replays them on the post-call unwind edge, which
    /// either dispatches into a `try` of this frame or propagates out of it —
    /// the floor is what makes the one list right for both. Each call mints
    /// fresh node ids, so two sites get independent statement copies.
    fn active_unwind_decs(&mut self, raised: &Raised, span: Span) -> Vec<HirStmt> {
        let floor = unwind_reach::floor_for(&self.try_frames, raised, self.types);
        let mut out = Vec::new();
        for entry in self.entries_to_emit(floor, |_| true) {
            if self.push_entry(&mut out, entry, span) {
                break;
            }
        }
        out
    }

    /// Stamp each `Call` in `expr` with the owned-local cleanups active
    /// here (keyed by the call's `HirNodeId`) so codegen's post-call
    /// unwind edge can re-run them, into this frame's `try` or out of it.
    ///
    /// The first reading of a site decides it, and an empty list is a
    /// decision too. A value-position block is rewritten before the statement
    /// holding it, so a call inside `f() catch _ { … }` is read first under its
    /// `try`'s floor and again as part of the enclosing initialiser. Letting
    /// the second reading fill an empty first one stamps the call at the
    /// frame's floor, and the edge into the `catch` releases a local the scope
    /// exit releases again.
    pub(super) fn stamp_throwing_calls(&mut self, expr: &HirExpr, span: Span) {
        let mut collector = CallIdCollector { ids: Vec::new() };
        collector.visit_expr(expr);
        for (id, raised) in collector.ids {
            if self.unwind_stamps.contains_key(&id) {
                continue;
            }
            let raised = self.raised_at(raised);
            let decs = self.active_unwind_decs(&raised, span);
            self.unwind_stamps.insert(id, decs);
        }
    }

    /// What a collected site can raise: a call's callee declares it, and every
    /// other raising shape — a constructor, an `await` — names nothing.
    fn raised_at(&self, target: Option<HirCallTarget>) -> Raised {
        target
            .and_then(|t| self.facts.resolve(&t))
            .and_then(|fid| self.declared_throws.get(fid as usize))
            .cloned()
            .unwrap_or(Raised::Unknown)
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
        for entry in self.entries_to_emit(floor, |_| true) {
            if self.push_entry(out, entry, span) {
                return;
            }
        }
    }
    /// Mint a fresh local of type `ty`, registering it for append to the
    /// function's `locals`. Used to hoist a return value before the
    /// scope-exit frees (F3).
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
    /// `Return` POD-hoist ([`super::handle_stmt`]) and the block-result
    /// hoist ([`super::Walker::rewrite_block`]).
    pub(super) fn hoist_into_temp(&mut self, init: HirExpr, span: Span) -> (LocalId, HirStmt) {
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
    /// scope-exit cleanup. A returnable-POD return value is a scalar copy,
    /// so hoisting it into a temp before those frees is always sound — and
    /// necessary when the value reads through a local that *borrow-aliases*
    /// an owning binding's heap storage (`let p = b.get(); return p.x;`),
    /// an aliasing relation this conservative pass does not track. Drives
    /// the return-value POD hoist.
    pub(super) fn has_owning_binding_in_scope(&self) -> bool {
        self.scopes
            .iter()
            .flat_map(|s| s.releases())
            .next()
            .is_some()
    }

    /// `true` when some open frame still owes a deferred body at this exit.
    ///
    /// The exits that carry a value ask this before deciding where that
    /// value is computed: a deferred body is user code that runs as part of
    /// the exit chain, so an expression left in the terminator would be
    /// evaluated after it, and `return x` would report what the deferred
    /// body wrote rather than what the source read.
    pub(super) fn has_pending_defer(&self) -> bool {
        self.scopes
            .iter()
            .flat_map(|s| s.entries.iter())
            .any(|e| matches!(e, CleanupEntry::Defer(_)))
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
            .flat_map(|s| s.releases())
            .any(|id| read.contains(&id) && !escaping.contains(&id))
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
        let fid = self.facts.resolve(&call.target);
        fid.is_some_and(|f| {
            self.returns_owned_fresh
                .get(f as usize)
                .is_some_and(|s| s.caller_solely_owns())
        })
    }

    /// `true` when `init` is a `Call` to a function that provably returns a
    /// fresh heap-env closure (`returns_owned_closure`). Gates the
    /// `Call`-init `DropClosureEnv` registration — the mirror of
    /// [`Self::call_returns_fresh_owned`] for closure environments.
    pub(super) fn call_returns_owned_closure(&self, init: Option<&HirExpr>) -> bool {
        self.closure_env_drop_of(init).is_some()
    }

    /// The env-teardown layout of the heap-env closure `init`'s callee
    /// returns, or `None` when `init` is not such a call. Resolves the
    /// callee through `facts` and reads its stamped `returns_owned_closure`
    /// entry so the caller's `DropClosureEnv` releases the exact co-owned
    /// `Shared<T>` fields.
    pub(super) fn closure_env_drop_of(
        &self,
        init: Option<&HirExpr>,
    ) -> Option<super::ClosureEnvDrop> {
        let HirExprKind::Call(call) = &init?.kind else {
            return None;
        };
        let fid = self.facts.resolve(&call.target)?;
        self.returns_owned_closure.get(fid as usize)?.clone()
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
    /// Each site, with the call target that names what it raises — `None` for
    /// the raising shapes that name nothing (a constructor, an `await`).
    ids: Vec<(HirNodeId, Option<HirCallTarget>)>,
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
        // The set of raising shapes is the one
        // `axle_hir_facts::cfg::unwind` names, so the table's keys and
        // the node-borne carriers can never cover different sites.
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

/// The node ids of every throwing site in `block` that
/// [`Walker::stamp_throwing_calls`] may have keyed in
/// `HirProgram::call_site_unwind_cleanups` — the exact same predicate
/// [`CallIdCollector`] applies, exposed read-only for a later pass that
/// must scope its own rewrite of that side table to **this function's**
/// entries alone.
///
/// `HirNodeId` is unique program-wide, but `LocalId` is scoped per
/// function (each function's locals start again from 0), so a stamped
/// cleanup statement's `Local` references are only meaningful against the
/// function that originally owned the call site. A caller that walked
/// the WHOLE `call_site_unwind_cleanups` table against one function's
/// frame layout could misidentify an unrelated function's `LocalId(0)`
/// as its own and rewrite that function's cleanup onto its own frame — a
/// cross-function corruption. Filtering to this set first keeps the
/// rewrite scoped to the ids that can actually appear.
pub(crate) fn collect_throwing_site_ids(block: &HirBlock) -> HashSet<HirNodeId> {
    let mut collector = CallIdCollector { ids: Vec::new() };
    collector.visit_block(block);
    collector.ids.into_iter().map(|(id, _)| id).collect()
}

#[cfg(test)]
mod tests {
    use axle_hir::{
        AwaitRuntime, CallEffect, FunctionId, HirAllocStrategy, HirAllocation, HirAwait,
        HirCallExpr, HirCallTarget, TypeId,
    };

    use super::super::ScopeSerial;
    use super::*;
    use crate::hir_passes::drop_insertion::test_support::Fixture;
    use crate::hir_passes::drop_insertion::CleanupScope;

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
                runtime: AwaitRuntime::Coro,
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

    /// `collect_throwing_site_ids` — the read-only driver
    /// `async_lowering` reuses to scope its own rewrite of
    /// `call_site_unwind_cleanups` — must return exactly the same node ids
    /// `CallIdCollector` finds, over a real statement/block shape (not just
    /// a bare expression).
    #[test]
    fn test_collect_throwing_site_ids_matches_call_id_collector() {
        let stmt = HirStmt::new(HirStmtKind::Expression(await_expr(4, call_expr(9))), sp());
        let block = HirBlock::new(vec![stmt], sp());
        let ids = collect_throwing_site_ids(&block);
        assert_eq!(ids.len(), 2, "both the await and the nested call sites");
        assert!(ids.contains(&HirNodeId::new(4)));
        assert!(ids.contains(&HirNodeId::new(9)));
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

    /// A walker over `fx` with `scopes` open, innermost last, each owing a
    /// release for its locals, and `local_tys` typed — the state a throwing
    /// site is reached in.
    fn walker_with(
        fx: &mut Fixture,
        scopes: Vec<Vec<LocalId>>,
        local_tys: Vec<(LocalId, HirType)>,
    ) -> Walker<'_> {
        let mut w = Fixture::walker(fx);
        w.scopes = scopes
            .into_iter()
            .enumerate()
            .map(|(i, entries)| CleanupScope {
                serial: ScopeSerial(i as u32),
                entries: entries.into_iter().map(CleanupEntry::Release).collect(),
            })
            .collect();
        w.next_scope_serial = ScopeSerial(w.scopes.len() as u32);
        w.local_tys = local_tys.into_iter().collect();
        w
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
        assert_eq!(stamped.len(), 1, "one cleanup per live owned binding");
        assert!(
            matches!(&stamped[0].kind, HirStmtKind::Expression(e)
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
            fx.unwind_stamps.get(&HirNodeId::new(7)).map(Vec::len),
            Some(0),
            "a call with no live owned binding is decided with nothing to release"
        );
    }
}
