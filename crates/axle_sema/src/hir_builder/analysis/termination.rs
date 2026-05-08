//! Per-function termination analysis.
//!
//! Audit items 3.2.17 (`willreturn`), 3.2.18 (`mustprogress`).
//! Populates [`HirProgram::termination`] with a [`TerminationInfo`]
//! per function so codegen can attach the matching LLVM attribute.
//!
//! ## Classification rule (today)
//!
//! Conservative will-return detector — a function maps to
//! `will_return = true` iff its body contains:
//!
//!   * no `while` / `do-while` / `for-loop` / `for-of` / `for-in`
//!     statement (any loop is potentially infinite without a
//!     trip-count proof we don't run yet),
//!   * no recursive call to its own `FunctionId` (direct recursion
//!     can be unbounded; mutual recursion is conservatively
//!     accepted because chasing it requires a fixed-point pass).
//!
//! `must_progress` is `true` whenever `will_return` is — Axle's
//! semantics don't admit observable non-progress short of an
//! infinite loop, so the two flags coincide.
//!
//! Loops with a const-bounded `for i in 0..N` shape are obvious
//! candidates for a `will_return = true` lift; that lives in a
//! follow-up paired with [`super::super::bounds::infer`].

use axle_hir::analysis::TerminationInfo;
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt,
    HirStmtKind,
};

pub fn run(program: &mut HirProgram) {
    let mut entries = Vec::new();
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        let info = classify(f);
        if info != TerminationInfo::default() {
            entries.push((f.id, info));
        }
    }
    for (id, info) in entries {
        program.termination.insert(id, info);
    }
}

fn classify(f: &HirFunction) -> TerminationInfo {
    let mut walker = TerminationWalker {
        own_id: f.id,
        has_loop: false,
        has_self_call: false,
    };
    walker.visit_block(&f.body);
    let will_return = !walker.has_loop && !walker.has_self_call;
    TerminationInfo {
        will_return,
        must_progress: will_return,
    }
}

struct TerminationWalker {
    own_id: FunctionId,
    has_loop: bool,
    has_self_call: bool,
}

impl TerminationWalker {
    fn visit_block(&mut self, block: &HirBlock) {
        for s in &block.stmts {
            self.visit_stmt(s);
        }
        if let Some(r) = &block.result {
            self.visit_expr(r);
        }
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::ForIn(_) => self.has_loop = true,
            HirStmtKind::VariableDecl(d) => {
                if let Some(e) = &d.init {
                    self.visit_expr(e);
                }
            }
            HirStmtKind::Expression(e) | HirStmtKind::Throw(e) | HirStmtKind::Free(e) => {
                self.visit_expr(e);
            }
            HirStmtKind::Return(Some(e)) => {
                self.visit_expr(e);
            }
            HirStmtKind::Return(None) => {}
            HirStmtKind::If(s) => {
                self.visit_expr(&s.condition);
                self.visit_block(&s.then_block);
                if let Some(b) = &s.else_block {
                    self.visit_block(b);
                }
                if let Some(ei) = &s.else_if {
                    self.visit_stmt(ei);
                }
            }
            HirStmtKind::Block(b) | HirStmtKind::Synchronized(axle_hir::HirSynchronizedStmt {
                body: b,
                ..
            }) => {
                self.visit_block(b);
            }
            HirStmtKind::Switch(s) => {
                self.visit_expr(&s.value);
                for case in &s.cases {
                    for v in &case.values {
                        self.visit_expr(v);
                    }
                    self.visit_block(&case.body);
                }
                if let Some(d) = &s.default {
                    self.visit_block(d);
                }
            }
            HirStmtKind::TryCatch(s) => {
                self.visit_block(&s.try_block);
                for c in &s.catches {
                    self.visit_block(&c.body);
                }
            }
            HirStmtKind::TryResources(s) => self.visit_block(&s.body),
            HirStmtKind::Defer(inner) => self.visit_stmt(inner),
            _ => {}
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Function(fid) = &c.target {
                if *fid == self.own_id {
                    self.has_self_call = true;
                }
            }
            for a in &c.args {
                self.visit_expr(a);
            }
            return;
        }
        // Recurse into any sub-expressions that may themselves contain
        // a Call. The `trivial_leaf_children` walker only descends
        // arith/cmp/logic/bit/unary; that's enough for self-call
        // detection because `Call` itself is matched above.
        if let Some(children) = expr.trivial_leaf_children() {
            for c in children {
                self.visit_expr(c);
            }
        }
    }
}
