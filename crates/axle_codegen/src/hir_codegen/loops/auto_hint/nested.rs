//! Nested-loop detector — used to cap unroll on small-trip outer
//! loops whose body holds an inner loop.

use axle_hir::{HirBlock, HirStmt, HirStmtKind};

/// `true` when `body` contains any nested loop. The threshold is
/// deliberately lax: even a single-statement inner loop replicated
/// `K` times for a `K`-trip outer loop is wasted IR on a memory-
/// bound workload (the dominant cost is the inner loop's DRAM
/// traffic, not the outer branch).
///
/// Walks recursively into `if` / `while` / `do-while` / nested
/// blocks so `for pass { if cond { for i { … } } }` still triggers.
/// Loop-as-expression is rare (Block-expressions host loops via
/// statements, which `stmt` already covers); the recursive `expr`
/// arm stays a conservative `false` — false negatives just leave a
/// heavy outer-loop fully unrolled, no soundness impact.
pub(in crate::hir_codegen) fn contains_heavy_inner_loop(body: &HirBlock) -> bool {
    fn block(b: &HirBlock) -> bool {
        for s in &b.stmts {
            if stmt(s) {
                return true;
            }
        }
        false
    }
    fn stmt(s: &HirStmt) -> bool {
        match &s.kind {
            HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::ForIn(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_) => true,
            HirStmtKind::If(i) => {
                block(&i.then_block)
                    || i.else_block.as_ref().map(block).unwrap_or(false)
                    || i.else_if.as_deref().map(stmt).unwrap_or(false)
            }
            HirStmtKind::Block(b) => block(b),
            _ => false,
        }
    }
    block(body)
}
