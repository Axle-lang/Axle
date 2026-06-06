//! Walk the HIR and stamp [`HirAllocStrategy`] on every allocation
//! site. The decision lives entirely in sema so codegen becomes a
//! transcripteur — for each `HeapAlloc` / `SharedAlloc` /
//! `ArenaAlloc` / `MallocArray` / `ArrayRepeat` site it reads the
//! strategy and dispatches to the matching emission path.
//!
//! Pre-condition : `transforms::uninit_alloc` has already flipped
//! `ArrayRepeat.uninit_ok` where applicable so the classifier sees
//! the final shape.
//!
//! Post-condition : every reachable allocation site has a non-default
//! `strategy` (and, for `MallocArray`, a finalised `runtime_check`).

mod strategy;
#[cfg(test)]
mod tests;

pub(crate) use strategy::{classify_array_buffer_init, ArrayBufferDrop};

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirAllocStrategy, HirExpr, HirExprKind, HirProgram};

/// Top-level entry point: visit every function body, stamping each
/// allocation site with its finalised strategy.
pub(crate) fn run(program: &mut HirProgram) {
    let mut router = AllocRouter;
    for f in program.functions.iter_mut() {
        router.visit_block(&mut f.body);
    }
}

struct AllocRouter;

impl HirVisitMut for AllocRouter {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Stamp at this node (no child borrow held), then recurse via
        // the canonical exhaustive walk so every nested allocation —
        // including those in lvalue targets / deep expression
        // positions the previous hand-rolled walk skipped — is reached.
        match &mut expr.kind {
            HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => {
                // Stdlib FFI-handle classes are short-circuited by
                // codegen before any malloc/calloc path, so the libc
                // strategy is the correct default for every other
                // heap/stack alloc.
                a.strategy = HirAllocStrategy::LibcMalloc;
            }
            HirExprKind::SharedAlloc(a) => {
                a.strategy = HirAllocStrategy::SharedAlloc;
            }
            HirExprKind::ArenaAlloc(a) => {
                a.strategy = HirAllocStrategy::ArenaBump;
            }
            HirExprKind::MallocArray(m) => {
                let (strat, check) = strategy::decide_malloc_array(m);
                m.strategy = strat;
                m.runtime_check = check;
            }
            HirExprKind::ArrayRepeat {
                value,
                count,
                uninit_ok,
                strategy: strat,
            } => {
                *strat = strategy::decide_array_repeat(value, count, *uninit_ok);
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}
