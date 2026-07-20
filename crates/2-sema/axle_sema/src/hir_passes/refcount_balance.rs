//! Insert `RefcountInc` at every alias site of a `HeapShared`
//! binding so the strong count stays consistent with the live
//! reference set.
//!
//! Without this pass, `let q = p` on a `Shared<T>` binding produces
//! two independently-cleaned bindings : `transforms::cleanup` emits
//! a `RefcountDec` for each at scope exit, dropping the count from
//! 1 (the actual live count) to -1 and double-freeing the
//! allocation. The pass walks each function body and prepends
//! `Expression(RefcountInc(<aliased source>))` before any
//! `VariableDecl` whose init aliases an existing live `HeapShared`
//! reference.
//!
//! The aliased source is not only a bare local read : a `HeapShared`
//! reached through a pure projection chain — `let q = obj.shared`
//! (`Field`), `let q = arr[i]` (`Index`), `let q = *p` (`Deref`),
//! and `Cast` / re-bind wrappers over any of those — is a fresh
//! strong reference that `drop_insertion` will `RefcountDec` at scope
//! exit. Each such binding therefore needs its own matching inc, or
//! the dec runs against a count that was never raised and frees the
//! object out from under the field / element it still lives in
//! (premature free / use-after-free). The chain is required to be
//! side-effect-free (no `Call`) so re-evaluating it for the inc
//! cannot run an effect twice ; an impure init produces no alias inc
//! and is left to the fresh-allocation accounting (`SharedAlloc` /
//! a `Shared`-returning call already start the count at 1).
//!
//! Reassignment `q = p` between two `HeapShared` locals is balanced
//! the same way: the new referent is inc'd and the old referent `q`
//! held is dec'd, both at the assignment site (inc before dec, so a
//! self-assign never frees the object transiently). Without it the
//! old object leaks (lost referent, no dec) and the new object is
//! dec'd twice at scope exit (via both `q` and `p`).
//!
//! Constructing a `Shared` reference into an enum payload — `Cell::Full(s)`
//! — is co-ownership too: `collect_enum_ctor_incs` prepends a `RefcountInc`
//! for each strong-refcounted `EnumCtor` payload the construction aliases,
//! matched by the enum's scope-exit `DropEnumPayload` `RefcountDec`. The
//! source keeps its own dec (`drop_insertion::MovedOutCollector` excludes
//! strong-refcounted enum payloads from the move set), so the pair balances
//! exactly like a field / array-slot store. A fresh-allocation payload gets
//! no inc — its count already starts at 1.
//!
//! The set of binding types this pass increments is kept exactly equal
//! to the set of strong-refcount bindings `drop_insertion` decrements:
//! a strict `HeapShared<T>` and a `Nullable<HeapShared<T>>` (the value
//! `Weak.upgrade` recovers). Both share one runtime path — the
//! `RefcountInc` / `RefcountDec` nodes lower to the null-safe
//! `axle_refcount_{increment,decrement}` calls, so the `Nullable` alias
//! needs the same matching inc as the strict one or its scope-exit dec
//! runs against a count that was never raised and frees the object
//! out from under its other live alias (double-free). `HeapWeak<T>` is
//! decremented (a `WeakDec`) but has no `WeakInc` in the HIR: its
//! alias-balancing is owned by `drop_insertion` (alias collapse on the
//! weak slot), not by this pass — this pass never increments it.
//!
//! `Destructor` functions are skipped on both sides (a dtor must not
//! touch `self`'s count): the skip here stays paired with the identical
//! skip in `drop_insertion`, so inc and dec see the same function set.
//!
//! Runs after `ownership::check` (the walker observes the
//! user-visible binding shape) and before `cleanup` (the inserted
//! incs are paired with the cleanup-emitted decs at scope exit).

use axle_diagnostics::Span;
use axle_hir::visitor::{
    rewrite_value_blocks, rewrite_value_blocks_in_stmt, walk_block_rewrite, walk_stmt_rewrite,
    HirStmtRewrite,
};
use axle_hir::NodeBuilder;
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue,
    HirProgram, HirStmt, HirStmtKind, HirType, LocalId, NodeIdAllocator, ParamId,
    ParamRcConvention,
};
use std::collections::{HashMap, HashSet};

/// The single classifier of "a binding whose strong refcount this pass
/// balances with a `RefcountInc`". It must stay exactly equal to the
/// strong-refcount subset of `drop_insertion`'s `is_shared_like`: a
/// strict `HeapShared<T>` and a `Nullable<HeapShared<T>>`. `HeapWeak<T>`
/// is deliberately excluded — it is released with a `WeakDec` that has
/// no `WeakInc` counterpart, so its alias-balancing is `drop_insertion`'s
/// (weak-slot collapse), never this pass's. Both inc and dec lower to
/// the null-safe runtime calls, so the `Nullable` form is handled by the
/// same `RefcountInc` node as the strict one.
fn is_inc_balanced_shared(ty: &HirType) -> bool {
    ty.is_strong_refcounted()
}

/// Prepend a `RefcountInc` before every `VariableDecl` whose init aliases
/// a live `HeapShared`, so each alias's scope-exit `RefcountDec` balances.
pub fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in &mut program.functions {
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        // A reconstructed generic stdlib body already carries its refcount
        // statements from the stdlib build — see `HirFunction::carried_body`.
        if f.carried_body {
            continue;
        }
        rewrite_function(f, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

fn rewrite_function(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    let local_tys: HashMap<LocalId, HirType> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    // Parameters stamped `Borrows` by `param_rc_convention`: proven
    // non-retaining (they escape through no channel — no field/element store
    // among them) and caller-dominated, so their would-be co-ownership inc is
    // net-zero and elided here. The non-retention proof guarantees such a
    // parameter never reaches a store / alias source below, so this set only
    // ever *confirms* the elision — it pairs one-for-one with the identical
    // skip the codegen refcount emitter applies to a `Borrows`-param operand.
    let borrows_params: HashSet<ParamId> = f
        .params
        .iter()
        .filter(|p| p.rc_convention == ParamRcConvention::Borrows)
        .map(|p| p.id)
        .collect();
    let mut walker = Walker {
        ids,
        local_tys: &local_tys,
        borrows_params: &borrows_params,
    };
    walker.rewrite_block(&mut f.body);
}

struct Walker<'a> {
    ids: &'a mut NodeIdAllocator,
    /// `LocalId → type` lookup for the alias/reassign balancing. A map so
    /// the per-`VariableDecl`/`Assign` lookup is O(1), not a linear scan.
    local_tys: &'a HashMap<LocalId, HirType>,
    /// Parameters stamped `Borrows` (proven non-retaining + caller-dominated),
    /// whose co-ownership inc is elided. See [`rewrite_function`].
    borrows_params: &'a HashSet<ParamId>,
}

impl axle_hir::NodeBuilder for Walker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl<'a> Walker<'a> {
    fn lookup_type(&self, local: LocalId) -> Option<&HirType> {
        self.local_tys.get(&local)
    }

    /// Build a `RefcountInc` over an aliased `HeapShared` *source
    /// expression* — a bare `Local`, or a pure `Field` / `Index` /
    /// `Deref` projection chain (`obj.shared`, `arr[i]`, `*p`). The
    /// operand is cloned and its node ids refreshed so it does not
    /// collide with the original read.
    fn mk_inc_stmt(&mut self, source: &HirExpr, span: Span) -> HirStmt {
        let class_id = source.ty.peel_class_id();
        let mut inner = source.clone();
        axle_hir::refresh_subtree_ids(&mut inner, self.ids);
        let inc = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountInc {
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(inc), span)
    }

    /// Forge a bare `RefcountDec` over the OLD referent a `q = p` reassign
    /// drops. Distinct from `emit_dec::mk_dec_stmt`, which *selects* the
    /// cleanup shape (array / weak / enum / owned-object / refcount) — this
    /// one only ever produces a `RefcountDec`.
    fn mk_refcount_dec_stmt(&mut self, local: LocalId, local_ty: HirType, span: Span) -> HirStmt {
        let class_id = local_ty.peel_class_id();
        let inner = self.build_expr(span, local_ty, HirExprKind::Local(local));
        let dec = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                class_id,
                inner: Box::new(inner),
                atomicity: Default::default(),
            },
        );
        HirStmt::new(HirStmtKind::Expression(dec), span)
    }

    /// Return the `HeapShared` source expression `init` aliases — a
    /// bare local read, or a pure `Field` / `Index` / `Deref`
    /// projection chain rooted at one — when that aliasing creates a
    /// fresh strong reference the dec side will release. Returns `None`
    /// for a fresh allocation (`SharedAlloc` / a `Shared`-returning
    /// `Call`, count already 1) and for any chain carrying a side
    /// effect (a `Call`), which must not be duplicated for the inc.
    fn aliased_shared_source<'e>(&self, init: &'e HirExpr) -> Option<&'e HirExpr> {
        let src = resolve_pure_shared_source(init)?;
        // The chosen source is cloned and re-emitted for the inc, so
        // every node it covers must be side-effect-free (a `Field`
        // receiver, an `Index` subscript, …). A `Call` or other
        // effectful node anywhere inside bars the alias inc — leaving
        // a fresh-count init untouched (correct) or, in the rare
        // effectful-alias case, a leak rather than a double-free.
        if !src.is_read_only_expr() {
            return None;
        }
        // A `Borrows` parameter is proven non-retaining: the callee never
        // co-owns it, so its would-be store inc is net-zero and elided. The
        // non-retention proof guarantees a `Borrows` parameter never reaches
        // a store / alias source, so this only *confirms* the elision; the
        // codegen refcount emitter applies the identical skip to a bare
        // `Borrows`-param operand, keeping the two sides in lockstep.
        if let HirExprKind::Param(id) = &src.kind {
            if self.borrows_params.contains(id) {
                return None;
            }
        }
        // The leaf local must itself be a strong-refcount binding this
        // pass balances (`HeapShared` or `Nullable<HeapShared>`); a
        // projection's own `.ty` is already the field / element type,
        // checked below. The criterion is the shared `is_inc_balanced_shared`
        // so the inc set never drifts from the dec set.
        match &src.kind {
            HirExprKind::Local(id) => self
                .lookup_type(*id)
                .is_some_and(is_inc_balanced_shared)
                .then_some(src),
            // A `Field` / `Index` / `Deref` projection: its `.ty` is
            // the projected value type — accept only when that value is
            // itself a balanced shared reference (a shared field / element).
            _ => is_inc_balanced_shared(&src.ty).then_some(src),
        }
    }

    /// The refcount-balancing statements to run **before** the assignment
    /// `a` executes, so a `Shared` (or `Nullable<Shared>`) reference the
    /// assignment aliases is matched by a `RefcountInc` against the dec the
    /// scope-exit teardown will emit:
    ///
    /// - `q = p` — a strong-refcount **local** rebind: inc the NEW referent
    ///   and dec the OLD one. Inc first so a self-assign (`q = q`, where
    ///   `src == dst`) never drops the count to zero transiently — which
    ///   would free + dtor the object mid-statement.
    /// - `obj.field = p` / `arr[i] = p` — co-ownership into a **class field**
    ///   or an **array slot**: inc the stored reference. The field's
    ///   `synth_dtor` `RefcountDec` (class field) or the container's
    ///   per-element `FreeArray { RefcountDec }` (array element) releases it
    ///   at scope exit. The source keeps its own dec (co-own, not a move), so
    ///   N stores of one `Shared` raise the count by N and the N field / slot
    ///   decs plus the source dec bring it to zero exactly once. The OLD
    ///   referent is not dec'd: a constructor's field starts null and an
    ///   owning-element buffer is zero-initialised (`zero_data`), so a fresh
    ///   slot is null; overwriting an already-initialised field / slot
    ///   conservatively leaks the prior referent (memory-safe).
    ///
    /// Called for both a statement assignment and a block's tail **result**
    /// assignment: a single-expression constructor / method body lowers
    /// `self.field = p` to the block result, not a statement, so the result
    /// path must balance it too or the co-own inc is silently dropped
    /// (double-free at teardown).
    fn balance_assign(&mut self, a: &HirAssignExpr, span: Span) -> Vec<HirStmt> {
        let mut pre = Vec::new();
        match &a.target {
            HirLValue::Local(dst) => {
                let dst = *dst;
                if let Some(dst_ty) = self.lookup_type(dst).cloned() {
                    if is_inc_balanced_shared(&dst_ty) {
                        if let Some(src) = self.aliased_shared_source(&a.value) {
                            pre.push(self.mk_inc_stmt(src, span));
                            pre.push(self.mk_refcount_dec_stmt(dst, dst_ty, span));
                        }
                    }
                }
            }
            HirLValue::Index { .. } | HirLValue::Field { .. } => {
                if is_inc_balanced_shared(&a.value.ty) {
                    if let Some(src) = self.aliased_shared_source(&a.value) {
                        pre.push(self.mk_inc_stmt(src, span));
                    }
                }
            }
            // A `Param` rebind, a `*p` store, and an `Error` lvalue carry no
            // strong-refcount binding this pass balances.
            HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {}
        }
        pre
    }

    /// Emit a co-ownership `RefcountInc` for every strong-refcounted
    /// (`Shared` / `Nullable<Shared>`) payload an `EnumCtor` reachable in
    /// `expr` **aliases** — the enum takes a new strong reference the
    /// scope-exit `DropEnumPayload` will `RefcountDec`, so the inc balances
    /// the pair (`MovedOutCollector` excludes strong-refcounted enum
    /// payloads from the move set, so the source keeps its own dec — co-own,
    /// not a move). A fresh-allocation payload (`new shared T()` /
    /// `Shared`-returning call) gets none: its strong count already starts
    /// at 1 and *is* the enum's ownership, exactly like a fresh
    /// `SharedAlloc` binding.
    ///
    /// Descends through `Cast`, an `Assign` value, and the value-out
    /// conditional branches (`match` / `?:` / `??` arms — the positions a
    /// bound enum local can be constructed at through a runtime branch) via
    /// the shared [`axle_hir::HirExpr::as_control_flow`] projection. It does
    /// **not** descend into a nested block's statements (re-emitted by the
    /// statement walk) nor a hoisted-scope body, so no site is counted
    /// twice.
    fn collect_enum_ctor_incs(&mut self, expr: &HirExpr, out: &mut Vec<HirStmt>) {
        if let HirExprKind::EnumCtor { payload, .. } = &expr.kind {
            for arg in payload {
                if is_inc_balanced_shared(&arg.ty) {
                    if let Some(src) = self.aliased_shared_source(arg) {
                        let inc = self.mk_inc_stmt(src, expr.span);
                        out.push(inc);
                    }
                }
            }
        } else if let HirExprKind::Cast(c) = &expr.kind {
            self.collect_enum_ctor_incs(&c.expr, out);
        } else if let HirExprKind::Assign(a) = &expr.kind {
            self.collect_enum_ctor_incs(&a.value, out);
        } else if let Some(cf) = expr.as_control_flow() {
            // Value-out conditional branches (`match` / `?:` / `??` arms).
            cf.for_each_branch(|b| self.collect_enum_ctor_incs(b, out));
        }
    }
}

impl HirStmtRewrite for Walker<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
        // A tail **result** assignment — `self.field = p` from a
        // single-expression constructor / method body lowers to the block
        // result, not a statement, so `walk_block_rewrite` (statements only)
        // never balances it. Append its inc to `block.stmts`: statements run
        // before the result, so the inc lands before the co-own store.
        let mut tail_pre = match block.result.as_ref().map(|r| (&r.kind, r.span)) {
            Some((HirExprKind::Assign(a), span)) => self.balance_assign(a, span),
            _ => Vec::new(),
        };
        // A tail-**result** `EnumCtor` — `fn make() : Cell { Cell::Full(s) }`
        // lowers the construction to the block result — co-owns its `Shared`
        // payload; its inc is appended to `stmts` so it runs before the tail
        // construction, matching the caller-side `DropEnumPayload` dec.
        if let Some(result) = block.result.as_deref() {
            self.collect_enum_ctor_incs(result, &mut tail_pre);
        }
        block.stmts.extend(tail_pre);
        // `walk_block_rewrite` leaves `block.result` untouched; a tail `match`
        // / block expression there still needs its arm-body aliases balanced.
        if let Some(result) = block.result.as_mut() {
            rewrite_value_blocks(self, result);
        }
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Prepend a `RefcountInc` before any `let q = p` that aliases an
        // existing strong-refcount binding (`HeapShared` or
        // `Nullable<HeapShared>`, per `is_inc_balanced_shared`). An
        // assignment (`q = p`, `obj.field = p`, `arr[i] = p`) is balanced by
        // `balance_assign` (shared with the tail-result path in
        // `rewrite_block`). Everything else — nested control-flow descent,
        // verbatim re-emit — is the exhaustive default walk.
        // Each arm also scans its statement's own leading value expression for
        // a `Shared` payload constructed into an enum (`let c = V(s)`,
        // `c = V(s)`, `return V(s)`) via `collect_enum_ctor_incs`, which
        // co-owns the payload with a `RefcountInc`. Scanning only the leading
        // value expression keeps it disjoint from the nested-statement walk
        // below (`walk_stmt_rewrite`) and the value-block walk
        // (`rewrite_value_blocks`, which also covers a block-result
        // construction), so no `EnumCtor` is balanced twice.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if is_inc_balanced_shared(&decl.ty) {
                if let Some(init) = &decl.init {
                    if let Some(src) = self.aliased_shared_source(init) {
                        let inc = self.mk_inc_stmt(src, stmt.span);
                        out.push(inc);
                    }
                }
            }
            if let Some(init) = &decl.init {
                self.collect_enum_ctor_incs(init, out);
            }
        } else if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                let pre = self.balance_assign(a, stmt.span);
                out.extend(pre);
            }
            self.collect_enum_ctor_incs(e, out);
        } else if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.collect_enum_ctor_incs(e, out);
        }
        // Balance shared aliases inside value-position blocks (a `match` arm
        // body `=> { let q = p; q }`) that `walk_stmt_rewrite` does not reach.
        rewrite_value_blocks_in_stmt(self, &mut stmt);
        walk_stmt_rewrite(self, stmt, out);
    }
}

/// Resolve `expr` to the `HeapShared` source expression it aliases,
/// peeling `Cast` / `Local`-rebind / `Field` / `SafeField` / `Index` /
/// `Deref` projections. Bails to `None` the moment the chain hits a
/// node that is not a pure read (a `Call`, an allocation, an
/// arithmetic expression, …): such an init either starts a fresh
/// count or cannot be re-evaluated for the inc without re-running a
/// side effect. The returned reference is the innermost expression
/// whose value is the aliased reference — cloned by `mk_inc_stmt`.
fn resolve_pure_shared_source(expr: &HirExpr) -> Option<&HirExpr> {
    match &expr.kind {
        HirExprKind::Local(_) => Some(expr),
        // A parameter read is a pure alias of a strong reference the caller
        // owns — e.g. `add(value : Shared<U>)` storing `value` into a slot.
        HirExprKind::Param(_) => Some(expr),
        HirExprKind::Cast(c) => resolve_pure_shared_source(&c.expr),
        // A shared field / element / deref read aliases the reference
        // stored there. Stop at this node: its `.ty` carries the
        // projected `HeapShared` type the caller checks, and re-reading
        // it for the inc is a pure load.
        HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::Deref(_) => Some(expr),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_hir::{
        HirAllocStrategy, HirAllocation, HirAssignExpr, HirBlock, HirFieldExpr, HirLocal,
        HirNodeId, HirVariableDecl, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
    }

    fn nullable_shared_ty() -> HirType {
        HirType::Nullable(Box::new(HirType::HeapShared(Box::new(HirType::I32))))
    }

    fn local_expr(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn assign_stmt(dst: u32, value: HirExpr) -> HirStmt {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(dst)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn local(id: u32, ty: HirType) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("l{id}"),
            ty,
            span: sp(),
            ..Default::default()
        }
    }

    fn shared_alloc() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(HirAllocation {
                ty: TypeId::new(1),
                args: vec![],
                strategy: HirAllocStrategy::default(),
            }),
        )
    }

    fn decl(local_id: u32, ty: HirType, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local_id),
                name: format!("l{local_id}"),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn count_incs(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| {
                matches!(&s.kind, HirStmtKind::Expression(e)
                    if matches!(e.kind, HirExprKind::RefcountInc { .. }))
            })
            .count()
    }

    fn count_decs(block: &HirBlock) -> usize {
        block
            .stmts
            .iter()
            .filter(|s| {
                matches!(&s.kind, HirStmtKind::Expression(e)
                    if matches!(e.kind, HirExprKind::RefcountDec { .. }))
            })
            .count()
    }

    /// Index of the first `RefcountInc` / `RefcountDec` expression
    /// statement, used to assert their relative order.
    fn first_inc_then_dec(block: &HirBlock) -> (Option<usize>, Option<usize>) {
        let mut inc = None;
        let mut dec = None;
        for (i, s) in block.stmts.iter().enumerate() {
            if let HirStmtKind::Expression(e) = &s.kind {
                match &e.kind {
                    HirExprKind::RefcountInc { .. } if inc.is_none() => inc = Some(i),
                    HirExprKind::RefcountDec { .. } if dec.is_none() => dec = Some(i),
                    _ => {}
                }
            }
        }
        (inc, dec)
    }

    fn run_on(locals: Vec<HirLocal>, stmts: Vec<HirStmt>) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            locals,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// `let p = SharedAlloc; let q = p;` — the bare-local alias gets one
    /// inc paired with `q`'s scope-exit dec (the original supported case).
    #[test]
    fn test_balance_local_alias_emits_one_inc() {
        let p = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Local(LocalId::new(0)),
        );
        let prog = run_on(
            vec![local(0, shared_ty()), local(1, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                decl(1, shared_ty(), p),
            ],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 1);
    }

    /// RC-01: `let q = obj.shared;` where the field is a `HeapShared` must
    /// emit a `RefcountInc` over the field read — without it the
    /// scope-exit `RefcountDec` runs against a count that was never
    /// raised and frees the object out from under `obj` (premature free).
    #[test]
    fn test_balance_shared_field_alias_emits_inc() {
        let obj = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            // A user object holding a shared field; its concrete type is
            // irrelevant to the pass, only the field read's `.ty` matters.
            HirType::HeapOwned(Box::new(HirType::Unit)),
            HirExprKind::Local(LocalId::new(0)),
        );
        let field = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(obj),
                index: 0,
                origin: TypeId::new(2),
                load_attrs: Default::default(),
            }),
        );
        let prog = run_on(
            vec![
                local(0, HirType::HeapOwned(Box::new(HirType::Unit))),
                local(1, shared_ty()),
            ],
            vec![decl(1, shared_ty(), field)],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a shared-field alias must be ref-incremented to balance its scope-exit dec"
        );
    }

    /// A fresh `SharedAlloc` init starts the strong count at 1, so its
    /// scope-exit dec is already balanced — no alias inc may be added.
    #[test]
    fn test_balance_fresh_alloc_emits_no_inc() {
        let prog = run_on(
            vec![local(0, shared_ty())],
            vec![decl(0, shared_ty(), shared_alloc())],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 0);
    }

    /// `let r2 = r;` where both are `Nullable<Shared<T>>` (the value
    /// `Weak.upgrade` recovers) must emit a `RefcountInc` over the alias
    /// — `drop_insertion` emits a strong `RefcountDec` for each such
    /// binding, so without the matching inc the second dec runs against a
    /// count never raised and double-frees the payload. Guards the S1
    /// `Nullable<Shared>`-alias double-free.
    #[test]
    fn test_balance_nullable_shared_alias_emits_inc() {
        let prog = run_on(
            vec![
                local(0, nullable_shared_ty()),
                local(1, nullable_shared_ty()),
            ],
            vec![
                decl(0, nullable_shared_ty(), shared_alloc()),
                decl(1, nullable_shared_ty(), local_expr(0, nullable_shared_ty())),
            ],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Nullable<Shared> alias must be ref-incremented to balance \
             its scope-exit RefcountDec — else a double-free"
        );
    }

    /// `let r2 = r;` between two `HeapWeak` locals must NOT emit a
    /// `RefcountInc`: a weak binding is released with a `WeakDec` that has
    /// no strong-inc counterpart, so incrementing the strong count here
    /// would corrupt it. Weak alias balancing is `drop_insertion`'s.
    #[test]
    fn test_balance_weak_alias_emits_no_strong_inc() {
        let weak_ty = HirType::HeapWeak(Box::new(HirType::I32));
        let prog = run_on(
            vec![local(0, weak_ty.clone()), local(1, weak_ty.clone())],
            vec![
                decl(0, weak_ty.clone(), shared_alloc()),
                decl(1, weak_ty.clone(), local_expr(0, weak_ty)),
            ],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            0,
            "a Weak alias must not raise the strong count — it has no WeakInc"
        );
    }

    /// `q = p;` between two live `Shared` locals: the new referent `p` is
    /// inc'd and the old referent `q` held is dec'd, in that order, both
    /// at the assignment site. Locks the reassignment balancing.
    #[test]
    fn test_reassign_shared_alias_emits_inc_then_dec() {
        let prog = run_on(
            vec![local(0, shared_ty()), local(1, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                decl(1, shared_ty(), shared_alloc()),
                assign_stmt(1, local_expr(0, shared_ty())),
            ],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 1);
        assert_eq!(count_decs(&prog.functions[0].body), 1);
        let (inc, dec) = first_inc_then_dec(&prog.functions[0].body);
        assert!(
            matches!((inc, dec), (Some(i), Some(d)) if i < d),
            "reassignment must emit the inc (of the new referent) before \
             the dec (of the old) so a self-assign never frees transiently"
        );
    }

    /// `q = q;` (self-assign of a `Shared`) must emit the inc before the
    /// dec so the count is never dropped to zero transiently (which would
    /// dtor + free the object mid-statement).
    #[test]
    fn test_reassign_self_emits_inc_before_dec() {
        let prog = run_on(
            vec![local(0, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                assign_stmt(0, local_expr(0, shared_ty())),
            ],
        );
        let (inc, dec) = first_inc_then_dec(&prog.functions[0].body);
        assert!(
            matches!((inc, dec), (Some(i), Some(d)) if i < d),
            "self-assign q = q must inc before dec to avoid a transient free"
        );
    }

    /// `q = SharedAlloc;` (RHS is a fresh allocation, not a pure alias)
    /// emits no balancing — the fresh count starts at 1 and the old
    /// referent leaks by design (overwrite-without-drop, memory-safe).
    #[test]
    fn test_reassign_fresh_alloc_emits_no_balance() {
        let prog = run_on(
            vec![local(0, shared_ty())],
            vec![
                decl(0, shared_ty(), shared_alloc()),
                assign_stmt(0, shared_alloc()),
            ],
        );
        assert_eq!(count_incs(&prog.functions[0].body), 0);
        assert_eq!(count_decs(&prog.functions[0].body), 0);
    }

    /// `obj.field#0 = value` — a co-ownership store into a class field.
    /// `local#0` is the owning object; `value` is the stored `Shared`.
    fn field_store_assign(value: HirExpr) -> HirExpr {
        let obj = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::Unit)),
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(obj),
                    index: 0,
                    origin: TypeId::new(2),
                },
                value: Box::new(value),
            }),
        )
    }

    /// Run the pass on a function whose body is a bare tail-**result**
    /// expression (no statements) — the shape a single-expression
    /// constructor / method body lowers to.
    fn run_on_result(locals: Vec<HirLocal>, result: HirExpr) -> HirProgram {
        let mut prog = HirProgram::new();
        let mut body = HirBlock::new(vec![], sp());
        body.result = Some(Box::new(result));
        prog.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body,
            locals,
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// `obj.field = p;` as a **statement** — a `Shared` stored into a class
    /// field is co-ownership; the field's `synth_dtor` scope-exit
    /// `RefcountDec` must be balanced by a `RefcountInc` at the store.
    #[test]
    fn test_balance_shared_field_store_stmt_emits_inc() {
        let store = field_store_assign(local_expr(1, shared_ty()));
        let prog = run_on(
            vec![
                local(0, HirType::HeapOwned(Box::new(HirType::Unit))),
                local(1, shared_ty()),
            ],
            vec![HirStmt::new(HirStmtKind::Expression(store), sp())],
        );
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Shared field store must be ref-incremented to balance the \
             owner's scope-exit RefcountDec"
        );
    }

    /// The 0xC0000409 regression: the SAME `obj.field = p` co-ownership
    /// store in tail-**result** position — a single-expression constructor
    /// body (`constructor(p){ self.item = p; }`) lowers the field store to
    /// the block result, not a statement. `refcount_balance` must balance
    /// the result too, or the co-own inc is dropped while `synth_dtor`
    /// still emits the field dec → premature free → the owner's later
    /// `axle_refcount_decrement` hits an already-zero count and aborts.
    #[test]
    fn test_balance_shared_field_store_as_block_result_emits_inc() {
        let store = field_store_assign(local_expr(1, shared_ty()));
        let prog = run_on_result(
            vec![
                local(0, HirType::HeapOwned(Box::new(HirType::Unit))),
                local(1, shared_ty()),
            ],
            store,
        );
        // The inc is appended to `stmts` so it runs before the tail store.
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Shared field store in tail-result position must still be \
             ref-incremented — else a double-free at teardown"
        );
        // The store itself remains the block's result.
        assert!(matches!(
            prog.functions[0].body.result.as_ref().map(|r| &r.kind),
            Some(HirExprKind::Assign(_))
        ));
    }

    fn shared_param(id: u32, conv: ParamRcConvention) -> axle_hir::HirParameter {
        let mut p = axle_hir::HirParameter::new(
            ParamId::new(id),
            format!("p{id}"),
            shared_ty(),
            axle_common::OwnershipKind::Borrowed,
            sp(),
        );
        p.rc_convention = conv;
        p
    }

    fn param_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    /// Run the pass on a one-function program with a single `Shared`
    /// parameter and a `local#0.field = param` co-ownership store.
    fn run_on_param_store(conv: ParamRcConvention) -> HirProgram {
        let store = field_store_assign(param_expr(1));
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            name: "f".into(),
            params: vec![shared_param(1, conv)],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(store), sp())],
                sp(),
            ),
            locals: vec![local(0, HirType::HeapOwned(Box::new(HirType::Unit)))],
            span: sp(),
            ..Default::default()
        });
        run(&mut prog);
        prog
    }

    /// A `Consumes` `Shared` parameter co-owned into a field is
    /// ref-incremented — the field's `synth_dtor` decrements it, so the
    /// store inc balances the teardown dec (the default, unchanged path).
    #[test]
    fn test_balance_consumes_param_field_store_emits_inc() {
        let prog = run_on_param_store(ParamRcConvention::Consumes);
        assert_eq!(
            count_incs(&prog.functions[0].body),
            1,
            "a Consumes Shared param co-owned into a field must be ref-incremented"
        );
    }

    /// A `Borrows` `Shared` parameter's co-ownership inc is elided: the
    /// stamp proves it non-retaining, so `refcount_balance` reads the
    /// convention and skips the inc it would otherwise emit at the store.
    #[test]
    fn test_balance_borrows_param_field_store_skips_inc() {
        let prog = run_on_param_store(ParamRcConvention::Borrows);
        assert_eq!(
            count_incs(&prog.functions[0].body),
            0,
            "a Borrows Shared param must not be ref-incremented — the pair is net-zero"
        );
    }
}
