//! An allocation whose constant element count describes no buffer (E0762).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR. `malloc<T>(count)` becomes one
//! request for `header + count * sizeof(T)` bytes, and when the count is a
//! compile-time constant that request is a *number* the compiler computes
//! rather than observes: codegen folds it to a single literal — LLVM rejects
//! `mul` / `add` constant expressions in bitcode — so a count the arithmetic
//! cannot carry has nowhere to decline to. It reaches
//! [`array_total_bytes`] and the internal invariant fires: an internal error
//! where the user should read a diagnostic.
//!
//! # Entry / exit invariants
//!
//! Entry: the type table is final, so an element type's storage size is
//! resolvable. Exit: the program is unchanged; one E0762 per refused count.
//! Codegen may then treat a total it cannot compute as the internal invariant
//! breach it is.
//!
//! # Direction of conservatism
//!
//! Only a **provable** count is refused, and the facts are read off the two
//! things codegen itself reads — the fold over the count node, and the
//! element's [`HirType::storage_size_bytes`] — so a refusal here is a fold
//! that would have overflowed there and nothing else. A count the fold cannot
//! name, or an element whose size needs the LLVM data layout (a `User`, an
//! array, a `string`), declines and is left to the runtime: codegen emits a
//! genuine instruction for those and its trap covers them. The check is
//! therefore narrower than the hazard, deliberately — a count it cannot read
//! is not a count it may invent a verdict for.
//!
//! # What is deliberately still accepted
//!
//! A count of `0`, which folds to the header alone — a valid empty buffer. A
//! *dynamic* count, however negative it can be at run time: sema carries
//! [`MallocRuntimeCheck::RequireNonNegative`] for exactly that case, and the
//! guard aborts ahead of the allocation. And every other allocation node: an
//! `ArrayRepeat` count is a literal sema already refused if negative
//! (`array_repeat_non_const`), and a heap array literal's count is its own
//! element list, which fits by construction.

use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirType};

use axle_hir_facts::int::const_eval::const_int;

use super::harness;
use crate::error::SemanticError;
use crate::pretty;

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
        if let HirExprKind::MallocArray(m) = &expr.kind {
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
        // Measured on the element's HIR storage size, which is the number
        // codegen folds with — a composite element has none, and its request
        // is a runtime instruction that traps on its own.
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
