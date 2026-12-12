//! The counted-`for` termination proof — the one loop shape
//! [`super`] can prove makes forward progress.
//!
//! Entry: one [`HirForLoopStmt`] header plus the address-taken bindings of the
//! enclosing body. Exit: `true` only when the loop is a **proven-bounded
//! counted `for`**.
//!
//! The shape is [`axle_sema_facts::loops::counted`]'s, the one recogniser every
//! counted-loop consumer reads: an induction stepped toward its limit under a
//! strict `<` or `>`, written by nothing but its own step, its address never
//! taken ([`counted::of_for_either_way`], either direction). This proof adds
//! the rigour a `mustprogress` claim needs on top of the shape:
//!
//!   * the induction is **loop-owned** — declared in `init` — so no enclosing
//!     binding is reused as a counter;
//!   * the induction **reaches its limit before it can wrap**: a unit step and
//!     a header compared in its own type
//!     ([`counted::CountedShape::reaches_limit_before_wrapping`]);
//!   * the **limit is invariant**: a literal, or a scalar binding that is
//!     neither address-taken nor rebound in the body.
//!
//! Every answer is one-sided: `false` only forfeits an optimisation,
//! `true` is a claim codegen turns into `mustprogress`.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{ExprWrite, HirExpr, HirExprKind, RootBinding, WriteReach};
use axle_hir::stmt::{HirBlock, HirForLoopStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_facts::loops::counted::{self, CountedFor};
use axle_sema_facts::place::addr_taken::AddressTaken;

/// `true` when `fl` is a counted `for` proven to terminate: the shared counted
/// shape, plus the rigour the module `//!` lists.
pub(super) fn is_bounded_counted_for(fl: &HirForLoopStmt, addr_taken: &AddressTaken) -> bool {
    let Some(CountedFor { shape, .. }) = counted::of_for_either_way(fl, addr_taken) else {
        return false;
    };
    is_loop_owned(fl, shape.induction)
        && shape.reaches_limit_before_wrapping()
        && limit_is_invariant(shape.limit, addr_taken, &collect_written_roots(&fl.body))
}

/// The induction is declared by the header itself: `for (let i = …; …)`. A
/// header that reuses an enclosing binding (`for (i = 0; …)`) is refused — its
/// induction is not provably confined to the loop.
fn is_loop_owned(fl: &HirForLoopStmt, induction: LocalId) -> bool {
    matches!(
        fl.init.as_deref().map(|init| &init.kind),
        Some(HirStmtKind::VariableDecl(vd)) if vd.local == induction
    )
}

/// `true` when the limit cannot move while the loop runs: a literal, or a
/// scalar binding that is neither address-taken nor rebound in the body.
/// A moving limit (`for (…; i < n; …) { n = n + 1; }`) would outrun the
/// induction and never terminate.
fn limit_is_invariant(
    limit: &HirExpr,
    addr_taken: &AddressTaken,
    written: &HashSet<RootBinding>,
) -> bool {
    if matches!(limit.kind, HirExprKind::IntLiteral(_)) {
        return true;
    }
    RootBinding::named_by(limit)
        .is_some_and(|root| !addr_taken.holds(root) && !written.contains(&root))
}

/// Every scalar binding directly rebound (`x = …` / `x += …` / `x++`)
/// anywhere in `body`. Writes *through* a `Field` / `Index` / `Deref`
/// destination are ignored — they reach through a pointer and cannot rebind
/// an integer bound.
fn collect_written_roots(body: &HirBlock) -> HashSet<RootBinding> {
    let mut c = WriteCollector {
        roots: HashSet::new(),
    };
    c.visit_block(body);
    c.roots
}

struct WriteCollector {
    roots: HashSet<RootBinding>,
}

impl HirVisit for WriteCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(lv) = expr.lvalue_write_target() {
            if let Some(root) = ExprWrite::Place(lv).binding(WriteReach::Rebinding) {
                self.roots.insert(root);
            }
        }
        walk_hir_expr(self, expr);
    }
}
