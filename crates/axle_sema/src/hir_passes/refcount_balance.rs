//! Insert `RefcountInc` at every alias site of a `HeapShared`
//! binding so the strong count stays consistent with the live
//! reference set.
//!
//! Without this pass, `let q = p` on a `Shared<T>` binding produces
//! two independently-cleaned bindings : `transforms::cleanup` emits
//! a `RefcountDec` for each at scope exit, dropping the count from
//! 1 (the actual live count) to -1 and double-freeing the
//! allocation. The pass walks each function body and prepends
//! `Expression(RefcountInc(Local(src)))` before any `VariableDecl`
//! whose init aliases an existing `HeapShared` binding.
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
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId, NodeIdAllocator,
};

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

    fn mk_inc_stmt(&mut self, local: LocalId, local_ty: HirType, span: Span) -> HirStmt {
        let class_id = local_ty.peel_class_id();
        let inner = HirExpr::new(self.fresh_id(), span, local_ty, HirExprKind::Local(local));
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
}

impl HirStmtRewrite for Walker<'_> {
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Prepend a `RefcountInc` before any `let q = p` that aliases
        // an existing `HeapShared` binding. Everything else — nested
        // control-flow descent, verbatim re-emit — is the exhaustive
        // default walk.
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if matches!(decl.ty, HirType::HeapShared(_)) {
                if let Some(init) = &decl.init {
                    if let Some(src) = resolve_shared_source(init) {
                        if let Some(src_ty) = self.lookup_type(src) {
                            if matches!(src_ty, HirType::HeapShared(_)) {
                                let inc = self.mk_inc_stmt(src, src_ty.clone(), stmt.span);
                                out.push(inc);
                            }
                        }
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
                            if let Some(src) = resolve_shared_source(&a.value) {
                                if let Some(src_ty) = self.lookup_type(src).cloned() {
                                    if matches!(src_ty, HirType::HeapShared(_)) {
                                        out.push(self.mk_inc_stmt(src, src_ty, stmt.span));
                                        out.push(self.mk_dec_stmt(dst, dst_ty, stmt.span));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

/// Resolve `expr` to the `LocalId` of a `HeapShared` binding it
/// aliases, peeling `Cast` wrappers transparently. Returns `None`
/// for any expression that isn't a direct local read (or a cast of
/// one) — every other init shape is either a fresh allocation
/// (`SharedAlloc` — count already starts at 1) or an unrelated
/// value that does not need an alias inc.
fn resolve_shared_source(expr: &HirExpr) -> Option<LocalId> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(*id),
        HirExprKind::Cast(c) => resolve_shared_source(&c.expr),
        _ => None,
    }
}
