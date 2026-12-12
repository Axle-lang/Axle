//! An allocation whose constant element count describes no buffer (E0762).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR. `new T[count]` requests
//! `header + count * sizeof(T)` bytes; for a constant count that is a *number*
//! codegen folds to one literal (LLVM rejects `mul` / `add` constant expressions
//! in bitcode), so a count the arithmetic cannot carry has nowhere to decline to
//! and reaches [`array_total_bytes`] as an internal error.
//!
//! Entry: the type table is final, so an element's storage size resolves. Exit:
//! unchanged program; one E0762 per refused count.
//!
//! # Which way it errs
//!
//! Only a **provable** count is refused, from what codegen itself reads (the fold
//! over the count node and [`HirType::storage_size_bytes`]), so a refusal is a
//! fold that would have overflowed there. A count the fold cannot name, or an
//! element whose size needs the LLVM data layout (a `User`, an array, a `string`),
//! declines to the runtime trap. The check is narrower than the hazard on purpose.
//!
//! # Still accepted
//!
//! A count of `0` (the header alone, a valid empty buffer); a *dynamic* count,
//! however negative at run time ([`ArrayCountCheck::RequireNonNegative`]
//! aborts ahead of the allocation); and every other allocation node (an
//! `ArrayRepeat` count is already refused if negative, a heap array literal's
//! count is its own element list).

use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use axle_sema_facts::int::const_eval::const_int;

use axle_hir::pretty;

use super::harness;
use crate::error::SemanticError;

/// Walk every user function and refuse each allocation count that cannot
/// describe a buffer.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        let mut visitor = AllocationCount { program, errors };
        walk_hir_block(&mut visitor, &f.body);
    });
}

struct AllocationCount<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl<'hir> HirVisit for AllocationCount<'hir> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::NewArray(m) = &expr.kind {
            self.check_count(&m.count, &m.elem);
        }
        walk_hir_expr(self, expr);
    }
}

impl AllocationCount<'_> {
    /// Refuse the count when it is provably negative, or provably too large
    /// for the total the allocator is asked for.
    fn check_count(&mut self, count: &HirExpr, elem: &HirType) {
        let Some(n) = const_int(&self.program.globals, count) else {
            return;
        };
        if n < 0 {
            self.errors
                .push(SemanticError::allocation_count_negative(n, count.span));
            return;
        }
        // The HIR storage size is what codegen folds with; a composite element has none.
        let Some(elem_size) = elem.storage_size_bytes() else {
            return;
        };
        let total = u128::try_from(n)
            .ok()
            .and_then(|n| n.checked_mul(u128::from(elem_size)))
            .and_then(|data| data.checked_add(u128::from(ARRAY_HEADER_SIZE)));
        if total.is_some_and(|total| total <= u128::from(u64::MAX)) {
            return;
        }
        let elem_pretty = pretty::pretty_type(&self.program.types, elem);
        self.errors.push(SemanticError::allocation_count_overflows(
            n,
            &elem_pretty,
            elem_size,
            count.span,
        ));
    }
}
