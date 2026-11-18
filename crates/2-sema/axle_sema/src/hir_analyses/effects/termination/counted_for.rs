//! The counted-`for` termination proof — the one loop shape
//! [`super`] can prove makes forward progress.
//!
//! Entry: one [`HirForLoopStmt`] header plus the address-taken bindings of the
//! enclosing body. Exit: `true` only when the loop is a **proven-bounded
//! counted `for`**.
//!
//! The shape is [`axle_hir_facts::loops::counted`]'s, the one recogniser every
//! counted-loop consumer reads: an induction stepped toward its limit under a
//! strict `<` or `>`, written by nothing but its own step, its address never
//! taken ([`counted::of_for_either_way`], either direction). This proof adds
//! the rigour a `mustprogress` claim needs on top of the shape:
//!
//!   * the induction is **loop-owned** — declared in `init` — so no enclosing
//!     binding is reused as a counter;
//!   * the step is exactly **one**, and the header compares in the
//!     **induction's own type**. With a strict test, the value one step past
//!     the last iteration is the limit itself, which that type holds, so the
//!     induction reaches the limit before it can wrap. A step of two can jump
//!     past the type's maximum, and a comparison in a wider type can name a
//!     limit the induction never reaches;
//!   * the **limit is invariant**: a literal, or a scalar binding that is
//!     neither address-taken nor rebound in the body.
//!
//! Every answer is one-sided: `false` only forfeits an optimisation,
//! `true` is a claim codegen turns into `mustprogress`.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForLoopStmt, HirLValue, HirStmtKind, LocalId, ParamId,
};

use axle_hir_facts::loops::counted::{self, CountedFor};
use axle_hir_facts::place::addr_taken::AddressTaken;

/// A scalar binding root — the only lvalues whose whole value a plain
/// `x = …` / `x++` rebinds. `Field` / `Index` / `Deref` writes reach
/// *through* a pointer and never rebind an integer bound, so they are
/// irrelevant to the counted-loop proof.
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
enum Root {
    Local(LocalId),
    Param(ParamId),
}

impl Root {
    /// The binding a bare `Local` / `Param` read names.
    fn of_value(expr: &HirExpr) -> Option<Self> {
        if let HirExprKind::Local(l) = &expr.kind {
            return Some(Self::Local(*l));
        }
        if let HirExprKind::Param(p) = &expr.kind {
            return Some(Self::Param(*p));
        }
        None
    }

    /// Whether the body hands out this binding's address — a store channel a
    /// structural check cannot follow.
    fn is_address_taken(self, addr_taken: &AddressTaken) -> bool {
        match self {
            Self::Local(l) => addr_taken.locals.contains(&l),
            Self::Param(p) => addr_taken.params.contains(&p),
        }
    }
}

fn lvalue_root(lv: &HirLValue) -> Option<Root> {
    match lv {
        HirLValue::Local(id) => Some(Root::Local(*id)),
        HirLValue::Param(id) => Some(Root::Param(*id)),
        HirLValue::Field { .. }
        | HirLValue::Index { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => None,
    }
}

/// `true` when `fl` is a counted `for` proven to terminate: the shared counted
/// shape, plus the rigour the module `//!` lists.
pub(super) fn is_bounded_counted_for(fl: &HirForLoopStmt, addr_taken: &AddressTaken) -> bool {
    let Some(CountedFor { shape, .. }) = counted::of_for_either_way(fl, addr_taken) else {
        return false;
    };
    is_loop_owned(fl, shape.induction)
        && shape.step == 1
        && shape.compare_ty == shape.induction_ty
        && limit_is_invariant(shape.limit, addr_taken, &collect_written_roots(&fl.body))
}

/// The induction is declared by the header itself: `for (let i = …; …)`. A
/// header that reuses an enclosing binding (`for (i = 0; …)`) is refused — its
/// induction is not provably confined to the loop.
fn is_loop_owned(fl: &HirForLoopStmt, induction: LocalId) -> bool {
    match fl.init.as_deref().map(|init| &init.kind) {
        Some(HirStmtKind::VariableDecl(vd)) => vd.local == induction,
        _ => false,
    }
}

/// `true` when the limit cannot move while the loop runs: a literal, or a
/// scalar binding that is neither address-taken nor rebound in the body.
/// A moving limit (`for (…; i < n; …) { n = n + 1; }`) would outrun the
/// induction and never terminate.
fn limit_is_invariant(limit: &HirExpr, addr_taken: &AddressTaken, written: &HashSet<Root>) -> bool {
    if matches!(limit.kind, HirExprKind::IntLiteral(_)) {
        return true;
    }
    Root::of_value(limit)
        .is_some_and(|root| !root.is_address_taken(addr_taken) && !written.contains(&root))
}

/// Every scalar binding directly rebound (`x = …` / `x += …` / `x++`)
/// anywhere in `body`. Writes *through* a `Field` / `Index` lvalue root
/// are ignored — they cannot rebind an integer bound.
fn collect_written_roots(body: &HirBlock) -> HashSet<Root> {
    let mut c = WriteCollector {
        roots: HashSet::new(),
    };
    c.visit_block(body);
    c.roots
}

struct WriteCollector {
    roots: HashSet<Root>,
}

impl HirVisit for WriteCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(lv) = expr.lvalue_write_target() {
            if let Some(root) = lvalue_root(lv) {
                self.roots.insert(root);
            }
        }
        walk_hir_expr(self, expr);
    }
}
