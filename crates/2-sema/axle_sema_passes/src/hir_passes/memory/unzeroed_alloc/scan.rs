//! The pass itself: walk every block, find a buffer declaration followed by a
//! fill loop that writes every cell, and stamp the declaration so the
//! allocation skips its zeroing.

use axle_hir::program::{HirFunction, HirLambda, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{
    walk_hir_block_mut, walk_hir_function_mut, walk_hir_lambda_mut, HirVisitMut,
};

use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use super::local_uses::{stmt_can_divert, stmt_references_local, stmts_mutate_binding};
use super::quiet_callees::QuietCallees;
use super::single_loop::ZeroedLocals;
use super::target::FillTarget;

/// Public entry: scan every function body and stamp every buffer declaration a
/// following fill loop overwrites in full.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut pass = UnzeroedAllocPass {
        quiet: QuietCallees::collect(program),
        ..UnzeroedAllocPass::default()
    };
    pass.visit_program(program);
}

/// The pass state: the bindings whose address the body being walked takes, and
/// the callees a fill's store may call. The address set is the whole body's, not
/// the block's, because a pointer taken before the allocation, in an enclosing
/// block, writes through to a count read after it. The callee set is the whole
/// program's, collected before the first rewrite: this pass changes no
/// function's exceptions, so it stays true throughout.
#[derive(Default)]
struct UnzeroedAllocPass {
    addr_taken: AddressTaken,
    quiet: QuietCallees,
}

impl HirVisitMut for UnzeroedAllocPass {
    fn visit_function(&mut self, function: &mut HirFunction) {
        self.addr_taken = addr_taken::collect(&function.body);
        walk_hir_function_mut(self, function);
    }

    fn visit_lambda(&mut self, lambda: &mut HirLambda) {
        self.addr_taken = addr_taken::collect(&lambda.body);
        walk_hir_lambda_mut(self, lambda);
    }

    fn visit_block(&mut self, block: &mut HirBlock) {
        // The pattern is local: a declaration and its fill at this same nesting
        // level, never one split across a nested block.
        walk_hir_block_mut(self, block);
        scan_block(block, &self.addr_taken, &self.quiet);
    }
}

/// Stamps every declaration of `block` whose buffer a later statement of the
/// same block fills in full.
pub(super) fn scan_block(block: &mut HirBlock, addr_taken: &AddressTaken, quiet: &QuietCallees) {
    // Collect first, stamp second: the scan reads the statements after each
    // declaration while the stamp writes the declaration itself.
    let filled: Vec<usize> = block
        .stmts
        .iter()
        .enumerate()
        .filter_map(|(at, stmt)| {
            let buffer = FillTarget::declared_by(stmt)?;
            let after = &block.stmts[at + 1..];
            buffer
                .is_filled_by_a_following_loop(after, addr_taken, quiet)
                .then_some(at)
        })
        .collect();
    for at in filled {
        block.stmts[at].set_declared_array_uninit_ok();
    }
}

impl FillTarget {
    /// `true` when the exhaustive fill loop for this buffer appears in `rest`,
    /// reachable across statements that provably leave the buffer alone.
    ///
    /// `let buf = i32[N]; let total = 0; for (i of 0..N) { buf[i] = … }` is a
    /// routine shape, and demanding the declaration and the loop be adjacent
    /// lost it to a single accumulator. Scanning forward is safe as long as
    /// nothing in between can observe the buffer's raw bytes or skip the fill:
    ///
    /// * a statement referencing the buffer at all — a read, a write, an
    ///   `&buffer` — sees elements the fill has not reached;
    /// * a statement that can `return` / `throw` — the fill never runs;
    /// * a statement that writes the count read from a binding — the loop then
    ///   covers a different number of slots than the buffer holds.
    ///
    /// Any of them ends the search, keeping the (always sound) zeroing.
    fn is_filled_by_a_following_loop(
        self,
        rest: &[HirStmt],
        addr_taken: &AddressTaken,
        quiet: &QuietCallees,
    ) -> bool {
        // A count whose address is taken anywhere can change behind the scan's
        // back, through a pointer it does not follow, so it is not the length.
        if self
            .count
            .binding()
            .is_some_and(|bound| addr_taken.holds(bound))
        {
            return false;
        }
        let mut zeroed = ZeroedLocals::default();
        for stmt in rest {
            let fills = self.is_filled_by_for_loop(stmt, quiet)
                || self.is_filled_by_nest(stmt, quiet)
                || self.is_filled_by_while_loop(stmt, &zeroed, addr_taken, quiet);
            if fills {
                return true;
            }
            let rewrites_count = self
                .count
                .binding()
                .is_some_and(|bound| stmts_mutate_binding(std::slice::from_ref(stmt), bound));
            if stmt_references_local(stmt, self.local) || stmt_can_divert(stmt) || rewrites_count {
                return false;
            }
            zeroed.step_over(stmt);
        }
        false
    }
}
