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
//! Runs after `ownership::check` (the walker observes the
//! user-visible binding shape) and before `cleanup` (the inserted
//! incs are paired with the cleanup-emitted decs at scope exit).

use axle_diagnostics::Span;
use axle_hir::visitor::{
    rewrite_value_blocks, rewrite_value_blocks_in_stmt, walk_block_rewrite, walk_stmt_rewrite,
    HirStmtRewrite,
};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue, HirNodeId, HirProgram,
    HirStmt, HirStmtKind, HirType, LocalId, NodeIdAllocator,
};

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

impl<'a> Walker<'a> {
    fn fresh_id(&mut self) -> HirNodeId {
        self.ids.fresh()
    }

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
        let inc = HirExpr::new(
            self.fresh_id(),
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
        let inner = HirExpr::new(self.fresh_id(), span, local_ty, HirExprKind::Local(local));
        let dec = HirExpr::new(
            self.fresh_id(),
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
        // The leaf local must itself be a tracked `HeapShared`
        // binding; a projection's own `.ty` is already the field /
        // element type, checked below.
        match &src.kind {
            HirExprKind::Local(id) => {
                matches!(self.lookup_type(*id), Some(HirType::HeapShared(_))).then_some(src)
            }
            // A `Field` / `Index` / `Deref` projection: its `.ty` is
            // the projected value type — accept only when that value
            // is itself a `HeapShared` (a shared field / element).
            _ => matches!(src.ty, HirType::HeapShared(_)).then_some(src),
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
        // Prepend a `RefcountInc` before any `let q = p` that aliases
        // an existing `HeapShared` binding. Everything else — nested
        // control-flow descent, verbatim re-emit — is the exhaustive
        // default walk.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if matches!(decl.ty, HirType::HeapShared(_)) {
                if let Some(init) = &decl.init {
                    if let Some(src) = self.aliased_shared_source(init) {
                        let inc = self.mk_inc_stmt(src, stmt.span);
                        out.push(inc);
                    }
                }
            }
        } else if let HirStmtKind::Expression(e) = &stmt.kind {
            // `q = p` rebinds a `HeapShared` local: the old referent of
            // `q` loses a reference and the new one gains one. The
            // `let`-alias branch above only covers the binding site, so
            // the reassignment is balanced here. Emit the inc of the
            // NEW referent before the dec of the OLD so a self-assign
            // (`q = q`, where `src == dst`) never drops the count to
            // zero transiently — which would free and dtor the object
            // mid-statement.
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Local(dst) = a.target {
                    if let Some(dst_ty) = self.lookup_type(dst).cloned() {
                        if matches!(dst_ty, HirType::HeapShared(_)) {
                            if let Some(src) = self.aliased_shared_source(&a.value) {
                                let inc = self.mk_inc_stmt(src, stmt.span);
                                out.push(inc);
                                out.push(self.mk_dec_stmt(dst, dst_ty, stmt.span));
                            }
                        }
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
        HirAllocStrategy, HirAllocation, HirBlock, HirFieldExpr, HirLocal, HirVariableDecl, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::I32))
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
}
