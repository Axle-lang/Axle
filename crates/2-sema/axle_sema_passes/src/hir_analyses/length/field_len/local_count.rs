//! The element count of a local that a field is assigned from.
//!
//! `self.grad = table` hands the field the buffer `table` was declared with, so
//! the field has the count of that declaration, provided the body never
//! re-binds the local. The declaration is read here, the re-binding refusal is
//! [`BufferCounts`]'s: a local that holds a second buffer by the time it is
//! stored answers [`BufferCount::Rebound`] and the field keeps its header.
//!
//! A function's counts are read at the first field assignment from a local, not
//! on entering the function: most bodies assign no field from a local, and the
//! scan already walks each of them once.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirGlobal};

use axle_sema_facts::place::counts::{BufferCount, BufferCounts};

use super::count::allocation_count;
use crate::hir_analyses::length::declarations;

/// What the body being scanned declared its locals with, read on demand.
///
/// Built for one body, so the counts it answers from are the counts of the
/// function the scan is walking: no state to carry from one body to the next.
pub(super) struct LocalCounts<'a> {
    globals: &'a [HirGlobal],
    function: Option<&'a HirFunction>,
    counts: Option<BufferCounts>,
}

impl<'a> LocalCounts<'a> {
    /// The counts of `function`'s own locals.
    pub(super) fn of_function(globals: &'a [HirGlobal], function: &'a HirFunction) -> Self {
        Self {
            globals,
            function: Some(function),
            counts: None,
        }
    }

    /// A lambda body: its locals are numbered apart from any function's, so no
    /// local of it has a declared count to read.
    pub(super) fn of_lambda_body(globals: &'a [HirGlobal]) -> Self {
        Self {
            globals,
            function: None,
            counts: None,
        }
    }

    /// The count of the buffer `value` reads out of a local that still holds
    /// the one it was declared with, or `None` for any other expression.
    pub(super) fn of_value(&mut self, value: &HirExpr) -> Option<u64> {
        let HirExprKind::Local(local) = value.kind else {
            return None;
        };
        let function = self.function?;
        let globals = self.globals;
        let counts = self
            .counts
            .get_or_insert_with(|| declared_counts(function, globals));
        match counts.count(local)? {
            BufferCount::Trusted(count) => Some(count),
            BufferCount::Rebound => None,
        }
    }
}

/// The counts of the allocations `function`'s `let`s are declared with, against
/// what its body re-binds.
fn declared_counts(function: &HirFunction, globals: &[HirGlobal]) -> BufferCounts {
    let mut declared = Vec::new();
    declarations::for_each_declaration(&function.body, |decl| {
        let Some(init) = decl.init.as_ref() else {
            return;
        };
        if let Some(count) = allocation_count(globals, None, init) {
            declared.push((decl.local, count));
        }
    });
    BufferCounts::with_declarations(&function.body, &function.locals, declared)
}
