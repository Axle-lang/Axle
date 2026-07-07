//! Per-function purity / memory-effect classification.
//!
//! Targets `memory(...)` LLVM attributes, `nofree`, `nosync`.
//! Populates [`HirProgram::purity`] with a [`PurityInfo`] per
//! function that codegen can consume to attach the matching
//! attribute.
//!
//! ## Classification rule
//!
//! A flat body (variable declarations + expression statements +
//! `Return`) over a whitelist of effect-free expression shapes maps to
//! one of two refined effects; anything else is `Unknown` (the
//! conservative attribute LLVM treats as full r/w):
//!
//! - `MemoryEffect::None` — the body is built exclusively from
//!   arithmetic / bit / cmp / unary operations over locals + params +
//!   literals + `self`. No memory is touched (`memory(none)`).
//! - `MemoryEffect::ReadOnly` — the body additionally reads memory
//!   (a field / index / deref) but never writes, calls, allocates, or
//!   throws (`memory(read)`).
//!
//! Anything that assigns, calls, indexes for write, allocates, throws,
//! or branches via `if`/loop/`switch`/`try`/`defer` falls back to
//! `Unknown`. The two refined effects ride
//! [`HirExpr::is_pure_arith_leaf`] / [`HirExpr::is_read_only_expr`],
//! which are sound over-approximations: a body classified `None` /
//! `ReadOnly` provably performs no more than the named effect.
//!
//! `no_free` is set when the body holds no `Free` statement and no
//! `HeapShared` / `HeapOwned` drop site.
//!
//! `no_sync` is set when the body holds no `Synchronized` block and
//! no spawn (a future flag — `synchronized` is the only signal).
//!
//! [`HirExpr::is_pure_arith_leaf`]: axle_hir::HirExpr::is_pure_arith_leaf
//! [`HirExpr::is_read_only_expr`]: axle_hir::HirExpr::is_read_only_expr

use axle_hir::analysis::{MemoryEffect, PurityInfo};
use axle_hir::{HirBlock, HirExpr, HirFunction, HirProgram, HirStmt, HirStmtKind};

pub(crate) fn run(program: &mut HirProgram) {
    let mut entries = Vec::new();
    for f in program.iter_user_functions() {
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
    } else if walker.observed_memory_read {
        // No write / call / alloc / throw seen, but the body reads
        // memory (a field / index / deref) — `memory(read)`.
        MemoryEffect::ReadOnly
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
    /// `true` once any expression / statement beyond a read-only shape
    /// is observed (a write, call, allocation, throw, branch, …).
    observed_side_effect: bool,
    /// `true` once a read-only memory access (field / index / deref) is
    /// observed. Only meaningful while `observed_side_effect` is false.
    observed_memory_read: bool,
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
        // Both predicates are themselves recursive, so a single
        // top-level test settles the whole sub-tree: a pure-arith leaf
        // touches no memory; a read-only tree reads but never writes;
        // anything else taints the function as side-effecting.
        if expr.is_pure_arith_leaf() {
            return;
        }
        if expr.is_read_only_expr() {
            self.observed_memory_read = true;
        } else {
            self.observed_side_effect = true;
        }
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
                signedness: axle_hir::ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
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
    fn deref_read_body_is_classified_read_only() {
        // `return *p;` — reads memory, writes nothing → ReadOnly.
        let param = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(0)),
        );
        let deref = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Deref(Box::new(param)),
        );
        let body = make_block(vec![HirStmt::new(
            HirStmtKind::Return(Some(deref)),
            Span::dummy(),
        )]);
        let mut walker = PurityWalker::default();
        walker.visit_block(&body);
        assert!(!walker.observed_side_effect);
        assert!(walker.observed_memory_read);
    }

    #[test]
    fn free_stmt_taints_function() {
        let dummy = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let body = make_block(vec![HirStmt::new(HirStmtKind::Free(dummy), Span::dummy())]);
        let mut walker = PurityWalker::default();
        walker.visit_block(&body);
        assert!(walker.observed_side_effect);
        assert!(walker.has_free);
    }
}
