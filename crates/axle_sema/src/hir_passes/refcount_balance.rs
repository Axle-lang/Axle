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
//! touch `this`'s count): the skip here stays paired with the identical
//! skip in `drop_insertion`, so inc and dec see the same function set.
//!
//! Runs after `ownership::check` (the walker observes the
//! user-visible binding shape) and before `cleanup` (the inserted
//! incs are paired with the cleanup-emitted decs at scope exit).

use crate::hir_shared::node_builder::NodeBuilder;
use axle_diagnostics::Span;
use axle_hir::visitor::{
    rewrite_value_blocks, rewrite_value_blocks_in_stmt, walk_block_rewrite, walk_stmt_rewrite,
    HirStmtRewrite,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId, NodeIdAllocator,
};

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
    matches!(ty, HirType::HeapShared(_))
        || matches!(ty, HirType::Nullable(inner) if matches!(inner.as_ref(), HirType::HeapShared(_)))
}

/// Re-stamp a fresh `HirNodeId` on every node of a cloned aliased
/// expression so the synthesised `RefcountInc` operand does not reuse
/// the original read's ids (a duplicate id would confuse later analyses
/// keyed on node identity). Recurses through the same pure projection
/// chain `resolve_shared_source` accepts.
fn refresh_ids(expr: &mut HirExpr, ids: &mut NodeIdAllocator) {
    expr.id = ids.fresh();
    match &mut expr.kind {
        HirExprKind::Local(_) => {}
        HirExprKind::Cast(c) => refresh_ids(&mut c.expr, ids),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => refresh_ids(&mut f.receiver, ids),
        HirExprKind::Index(i) => {
            refresh_ids(&mut i.receiver, ids);
            refresh_ids(&mut i.idx, ids);
        }
        HirExprKind::Deref(inner) => refresh_ids(inner, ids),
        // `resolve_shared_source` never returns any other shape.
        _ => {}
    }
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
    let local_tys: Vec<(LocalId, HirType)> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    let mut walker = Walker {
        ids,
        local_tys: &local_tys,
    };
    walker.rewrite_block(&mut f.body);
}

struct Walker<'a> {
    ids: &'a mut NodeIdAllocator,
    local_tys: &'a [(LocalId, HirType)],
}

impl crate::hir_shared::node_builder::NodeBuilder for Walker<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl<'a> Walker<'a> {
    fn lookup_type(&self, local: LocalId) -> Option<&HirType> {
        self.local_tys
            .iter()
            .find(|(id, _)| *id == local)
            .map(|(_, ty)| ty)
    }

    /// Build a `RefcountInc` over an aliased `HeapShared` *source
    /// expression* — a bare `Local`, or a pure `Field` / `Index` /
    /// `Deref` projection chain (`obj.shared`, `arr[i]`, `*p`). The
    /// operand is cloned and its node ids refreshed so it does not
    /// collide with the original read.
    fn mk_inc_stmt(&mut self, source: &HirExpr, span: Span) -> HirStmt {
        let class_id = source.ty.peel_class_id();
        let mut inner = source.clone();
        refresh_ids(&mut inner, self.ids);
        let inc = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountInc {
                class_id,
                inner: Box::new(inner),
            },
        );
        HirStmt::new(HirStmtKind::Expression(inc), span)
    }

    fn mk_dec_stmt(&mut self, local: LocalId, local_ty: HirType, span: Span) -> HirStmt {
        let class_id = local_ty.peel_class_id();
        let inner = self.build_expr(span, local_ty, HirExprKind::Local(local));
        let dec = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::RefcountDec {
                class_id,
                inner: Box::new(inner),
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
}

impl HirStmtRewrite for Walker<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
        // `walk_block_rewrite` leaves `block.result` untouched; a tail `match`
        // / block expression there still needs its arm-body aliases balanced.
        if let Some(result) = block.result.as_mut() {
            rewrite_value_blocks(self, result);
        }
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Prepend a `RefcountInc` before any `let q = p` that aliases an
        // existing strong-refcount binding (`HeapShared` or
        // `Nullable<HeapShared>`, per `is_inc_balanced_shared`). Everything
        // else — nested control-flow descent, verbatim re-emit — is the
        // exhaustive default walk.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if is_inc_balanced_shared(&decl.ty) {
                if let Some(init) = &decl.init {
                    if let Some(src) = self.aliased_shared_source(init) {
                        let inc = self.mk_inc_stmt(src, stmt.span);
                        out.push(inc);
                    }
                }
            }
        } else if let HirStmtKind::Expression(e) = &stmt.kind {
            // `q = p` rebinds a strong-refcount local (`HeapShared` or
            // `Nullable<HeapShared>`): the old referent of `q` loses a
            // reference and the new one gains one. The
            // `let`-alias branch above only covers the binding site, so
            // the reassignment is balanced here. Emit the inc of the
            // NEW referent before the dec of the OLD so a self-assign
            // (`q = q`, where `src == dst`) never drops the count to
            // zero transiently — which would free and dtor the object
            // mid-statement.
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Local(dst) = a.target {
                    if let Some(dst_ty) = self.lookup_type(dst).cloned() {
                        if is_inc_balanced_shared(&dst_ty) {
                            if let Some(src) = self.aliased_shared_source(&a.value) {
                                let inc = self.mk_inc_stmt(src, stmt.span);
                                out.push(inc);
                                out.push(self.mk_dec_stmt(dst, dst_ty, stmt.span));
                            }
                        }
                    }
                }
                // `arr[i] = shared_val` — storing a `Shared<U>` into a backing
                // slot is co-ownership: the slot becomes a new strong
                // reference, released by the container's per-element
                // `FreeArray { RefcountDec }` at scope exit. Balance that dec
                // with an inc here. The source keeps its own dec (co-own, not
                // a move), so N stores of one `Shared` raise the count by N
                // and the N slot decs plus the source dec bring it to zero
                // exactly once. The OLD slot referent is not dec'd: the
                // owning-element buffer is zero-initialised (`zero_data`), so
                // a fresh slot is null; overwriting an initialised slot
                // conservatively leaks the prior referent (memory-safe).
                if matches!(a.target, HirLValue::Index { .. })
                    && is_inc_balanced_shared(&a.value.ty)
                {
                    if let Some(src) = self.aliased_shared_source(&a.value) {
                        out.push(self.mk_inc_stmt(src, stmt.span));
                    }
                }
            }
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
}
