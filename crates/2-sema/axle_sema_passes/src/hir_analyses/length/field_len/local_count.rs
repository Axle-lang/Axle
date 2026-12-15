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

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirGlobal};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_facts::place::counts::{BufferCount, BufferCounts};

use super::count::allocation_count;

/// What the function being scanned declared its locals with, read on demand.
pub(super) struct LocalCounts<'a> {
    globals: &'a [HirGlobal],
    function: Option<&'a HirFunction>,
    counts: Option<BufferCounts>,
}

impl<'a> LocalCounts<'a> {
    /// No function entered yet: every local answers `None`.
    pub(super) fn outside_any_function(globals: &'a [HirGlobal]) -> Self {
        Self {
            globals,
            function: None,
            counts: None,
        }
    }

    /// The scan walks the body of `function` next.
    pub(super) fn enter(&mut self, function: &'a HirFunction) {
        self.function = Some(function);
        self.counts = None;
    }

    /// The scan walks a body whose locals this table does not hold.
    pub(super) fn leave(&mut self) {
        self.function = None;
        self.counts = None;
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
    let mut declarations = Declarations {
        globals,
        declared: Vec::new(),
    };
    declarations.visit_block(&function.body);
    BufferCounts::with_declarations(&function.body, &function.locals, declarations.declared)
}

/// Collects `(local, count)` for each declaration whose initialiser allocates a
/// compile-time count.
struct Declarations<'a> {
    globals: &'a [HirGlobal],
    declared: Vec<(LocalId, u64)>,
}

impl HirVisit for Declarations<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let count = decl
                .init
                .as_ref()
                .and_then(|init| allocation_count(self.globals, None, init));
            if let Some(count) = count {
                self.declared.push((decl.local, count));
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
