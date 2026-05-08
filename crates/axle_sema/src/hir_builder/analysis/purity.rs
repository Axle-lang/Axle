//! Per-function purity / memory-effect classification.
//!
//! Audit items 3.2.12-16 (`memory(...)` LLVM attributes), 3.2.19
//! (`nofree`), 3.2.20 (`nosync`). The goal is to populate
//! [`HirProgram::purity`] with a [`PurityInfo`] per function that
//! codegen can consume to attach the matching attribute.
//!
//! ## Classification rule (today)
//!
//! Conservative pure detector — a function maps to `MemoryEffect::None`
//! iff its entire body consists of arithmetic / bit / cmp / unary
//! operations over locals + params + literals + `this`, plus
//! `Return(maybe_pure_expr)`. Anything that calls, indexes, fields,
//! allocates, throws, or branches via `if`/loop/`switch`/`try`/`defer`
//! falls back to `Unknown` (the conservative attribute LLVM treats
//! as full r/w).
//!
//! `no_free` is set when the body holds no `Free` statement and no
//! `HeapShared` / `HeapOwned` drop site.
//!
//! `no_sync` is set when the body holds no `Synchronized` block and
//! no spawn (a future flag — today `synchronized` is the only signal).
//!
//! ## Why this conservative
//!
//! A real purity walker would also classify "reads via param pointers
//! only" (`ArgMemRead`) and "writes via param pointers only"
//! (`ArgMemWrite`) and chase through callees. Those land in P4.1
//! follow-ups. The bare `None` detector is enough to start emitting
//! `memory(none)` on user-defined `fn add(a, b: i32) : i32 { return
//! a + b; }`-shape helpers, which is the most common LLVM-attr win
//! the audit calls out.

use axle_hir::{HirBlock, HirExpr, HirFunction, HirProgram, HirStmt, HirStmtKind};
use axle_hir::analysis::{MemoryEffect, PurityInfo};

pub fn run(program: &mut HirProgram) {
    let mut entries = Vec::new();
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        let info = classify_function(f);
        if info != PurityInfo::default() {
            entries.push((f.id, info));
        }
    }
    for (id, info) in entries {
        program.purity.insert(id, info);
    }
}

fn classify_function(f: &HirFunction) -> PurityInfo {
    let mut walker = PurityWalker::default();
    walker.visit_block(&f.body);
    let memory_effect = if walker.observed_side_effect {
        MemoryEffect::Unknown
    } else {
        MemoryEffect::None
    };
    PurityInfo {
        memory_effect,
        no_free: !walker.has_free,
        no_sync: !walker.has_sync,
    }
}

#[derive(Default)]
struct PurityWalker {
    /// `true` once any non-pure expression / statement is observed.
    observed_side_effect: bool,
    has_free: bool,
    has_sync: bool,
}

impl PurityWalker {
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
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    self.visit_expr(init);
                }
            }
            HirStmtKind::Expression(e) => self.visit_expr(e),
            HirStmtKind::Return(opt) => {
                if let Some(e) = opt {
                    self.visit_expr(e);
                }
            }
            HirStmtKind::Free(_) => {
                self.has_free = true;
                self.observed_side_effect = true;
            }
            HirStmtKind::Synchronized(s) => {
                self.has_sync = true;
                self.observed_side_effect = true;
                self.visit_block(&s.body);
            }
            // Anything that branches / loops / throws / defers / nests
            // is conservatively impure: classifying purely arithmetic
            // bodies is enough for the headline `memory(none)` win.
            _ => {
                self.observed_side_effect = true;
            }
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if !expr.is_pure_arith_leaf() {
            self.observed_side_effect = true;
        }
        // No need to walk children: `is_pure_arith_leaf` is itself
        // recursive and a `false` answer already taints the function.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, HirArithBinary, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirType, ParamId,
    };

    fn make_block(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn pure_arith_block() -> HirBlock {
        let lhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let rhs = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(1)),
        );
        let sum = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }),
        );
        let ret = HirStmt::new(HirStmtKind::Return(Some(sum)), Span::dummy());
        make_block(vec![ret])
    }

    #[test]
    fn pure_arith_body_is_classified_pure() {
        let mut walker = PurityWalker::default();
        walker.visit_block(&pure_arith_block());
        assert!(!walker.observed_side_effect);
        assert!(!walker.has_free);
        assert!(!walker.has_sync);
    }

    #[test]
    fn free_stmt_taints_function() {
        let dummy = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let body = make_block(vec![HirStmt::new(
            HirStmtKind::Free(dummy),
            Span::dummy(),
        )]);
        let mut walker = PurityWalker::default();
        walker.visit_block(&body);
        assert!(walker.observed_side_effect);
        assert!(walker.has_free);
    }
}
