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
//! Runs after `ownership::check` (the walker observes the
//! user-visible binding shape) and before `cleanup` (the inserted
//! incs are paired with the cleanup-emitted decs at scope exit).

use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId,
};

pub fn run(program: &mut HirProgram) {
    let mut cursor = program.next_node_id;
    for f in &mut program.functions {
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) {
            continue;
        }
        rewrite_function(f, &mut cursor);
    }
    program.next_node_id = cursor;
}

fn rewrite_function(f: &mut HirFunction, cursor: &mut u32) {
    let local_tys: Vec<(LocalId, HirType)> =
        f.locals.iter().map(|l| (l.id, l.ty.clone())).collect();
    let mut walker = Walker {
        cursor,
        local_tys: &local_tys,
    };
    walker.walk_block(&mut f.body);
}

struct Walker<'a> {
    cursor: &'a mut u32,
    local_tys: &'a [(LocalId, HirType)],
}

impl<'a> Walker<'a> {
    fn fresh_id(&mut self) -> HirNodeId {
        let id = HirNodeId::new(*self.cursor);
        *self.cursor += 1;
        id
    }

    fn lookup_type(&self, local: LocalId) -> Option<&HirType> {
        self.local_tys
            .iter()
            .find(|(id, _)| *id == local)
            .map(|(_, ty)| ty)
    }

    fn walk_block(&mut self, block: &mut HirBlock) {
        let stmts = std::mem::take(&mut block.stmts);
        let mut out: Vec<HirStmt> = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            self.handle_stmt(stmt, &mut out);
        }
        block.stmts = out;
    }

    fn handle_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Nested control-flow recurses into its sub-blocks so a
        // `let q = p` buried inside an `if` body still gets the
        // matching `RefcountInc` prepended in the right place.
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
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
                out.push(stmt);
            }
            HirStmtKind::If(s) => {
                self.walk_block(&mut s.then_block);
                if let Some(b) = s.else_block.as_mut() {
                    self.walk_block(b);
                }
                if let Some(else_if) = s.else_if.as_mut() {
                    let inner = std::mem::replace(
                        else_if.as_mut(),
                        HirStmt::new(HirStmtKind::Error, stmt.span),
                    );
                    let mut scratch: Vec<HirStmt> = Vec::new();
                    self.handle_stmt(inner, &mut scratch);
                    if let Some(first) = scratch.into_iter().next() {
                        *else_if.as_mut() = first;
                    }
                }
                out.push(stmt);
            }
            HirStmtKind::While(s) => {
                self.walk_block(&mut s.body);
                out.push(stmt);
            }
            HirStmtKind::DoWhile(s) => {
                self.walk_block(&mut s.body);
                out.push(stmt);
            }
            HirStmtKind::ForLoop(s) => {
                self.walk_block(&mut s.body);
                out.push(stmt);
            }
            HirStmtKind::ForOf(s) => {
                self.walk_block(&mut s.body);
                out.push(stmt);
            }
            HirStmtKind::ForIn(s) => {
                self.walk_block(&mut s.body);
                out.push(stmt);
            }
            HirStmtKind::Switch(s) => {
                for case in &mut s.cases {
                    self.walk_block(&mut case.body);
                }
                if let Some(b) = s.default.as_mut() {
                    self.walk_block(b);
                }
                out.push(stmt);
            }
            HirStmtKind::Block(b) => {
                self.walk_block(b);
                out.push(stmt);
            }
            HirStmtKind::TryCatch(s) => {
                self.walk_block(&mut s.try_block);
                for c in &mut s.catches {
                    self.walk_block(&mut c.body);
                }
                out.push(stmt);
            }
            HirStmtKind::Synchronized(s) => {
                self.walk_block(&mut s.body);
                out.push(stmt);
            }
            _ => out.push(stmt),
        }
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
