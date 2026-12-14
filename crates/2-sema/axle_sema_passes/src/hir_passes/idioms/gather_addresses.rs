//! A literal vector list whose every lane reads one scalar through a raw
//! address becomes one [`VectorOp::GatherAddresses`], and codegen lowers it to
//! the target's gather instruction where the function's tier has one.
//!
//! Entry: the post-check order, after `gather_literal`, before the passes that
//! plan a body for each level (`simd_multiversion`), so a wide copy inherits the
//! rewritten list. Exit: each list [`HirExpr::raw_gather_addresses`] accepts is a
//! `GatherAddresses` over the lane addresses, its type unchanged.
//!
//! ## What stays the same
//!
//! A raw read has no guard to keep, and the lane's callee is dropped with its
//! call: what the callee did is exactly one read of that element at that address,
//! which is the shape the classifier admits and nothing else. The addresses read
//! no memory, call nothing and cannot trap, so computing all of them before the
//! first read changes no fault and no value.
//!
//! ## Which lists it does not reach
//!
//! A lane whose callee does anything besides the one read, a lane reading through
//! an address another lane produced, and a list mixing elements stay the insert
//! chain they were.

use axle_hir_core::vector::VectorOp;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::query::raw_reader::RawReaders;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Rewrite every raw-gather-shaped literal list in every body of `program`.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let readers = RawReaders::found_in(program);
    if readers.is_empty() {
        return;
    }

    let mut pass = GatherAddresses { readers: &readers };
    for function in program.iter_rewritable_functions_mut() {
        pass.visit_block(&mut function.body);
    }

    for lambda in &mut program.lambdas {
        pass.visit_block(&mut lambda.body);
    }
}

struct GatherAddresses<'r> {
    readers: &'r RawReaders,
}

impl GatherAddresses<'_> {
    /// `expr` as the gather over `addresses`: same type, the list's call node
    /// kept so its span and stamps carry over.
    fn rewrite(expr: &mut HirExpr, addresses: Vec<HirExpr>) {
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };

        let HirCallTarget::VectorBuiltin { op, .. } = &mut call.target else {
            return;
        };
        *op = VectorOp::GatherAddresses;
        call.args = addresses;
    }
}

impl HirVisitMut for GatherAddresses<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let Some(addresses) = expr.raw_gather_addresses(self.readers) {
            Self::rewrite(expr, addresses);
        }
    }
}

#[cfg(test)]
mod tests;
