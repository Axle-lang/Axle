//! Function-level LLVM attributes beyond the existing `alwaysinline`.
//!
//! P1.7 ships the cost-based `inlinehint` deriver (audit 3.2.22): the
//! existing [`inline_hint::apply_if_trivial`] keeps stamping
//! `alwaysinline` on the narrow "single-return-leaf" shape, and this
//! module layers `inlinehint` over the slightly-bigger functions
//! whose bodies are still short enough that inlining is usually a
//! win. LLVM treats the attribute as a soft suggestion: it raises the
//! inliner's threshold at `-O1+` without forcing the call.
//!
//! `noinline` (audit 3.2.23) is gated on a future `@noinline` HIR
//! annotation. The plumbing is here as a stub so the call site in
//! `functions::declare` doesn't churn when the annotation lands.
//!
//! `cold` / `hot` (audit 3.2.21) and `willreturn` / `mustprogress`
//! (audit 3.2.17 / 3.2.18) come from analyses that ship in P1.6 +
//! P4 — left out of this commit on purpose.
//!
//! [`inline_hint::apply_if_trivial`]: super::super::inline_hint::apply_if_trivial

use axle_hir::{HirBlock, HirFunction, HirStmt, HirStmtKind};
use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Body-statement count above which `inlinehint` is **not** emitted.
/// Picked at the low end of clang's typical "small function" range —
/// generous enough to cover the bulk of getters / one-liners /
/// short helpers, conservative enough that LLVM's own cost model
/// picks up the slack on bigger bodies.
const INLINE_HINT_STMT_THRESHOLD: usize = 5;

/// Apply `inlinehint` (and, in the future, `noinline`) when the
/// function body matches the corresponding heuristic.
///
/// No-op for native / async / trivial functions:
///   - native bodies are FFI declarations, no body to inline;
///   - async lowerings are state machines whose hot path lives in
///     the resume thunk, not the entry function;
///   - trivial functions already carry `alwaysinline` (a strict
///     superset of `inlinehint`).
pub(crate) fn apply<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    f: &HirFunction,
) {
    if f.is_native || f.is_async {
        return;
    }
    if is_trivial_single_return(&f.body) {
        // `alwaysinline` already lives there; `inlinehint` would be
        // redundant + potentially confuse the inliner cost model.
        return;
    }
    if body_stmt_count(&f.body) <= INLINE_HINT_STMT_THRESHOLD {
        add_function_enum_attribute(context, llvm_fn, "inlinehint");
    }
}

/// Mirror of `inline_hint::is_trivial`'s shape detector — kept local
/// to avoid pulling that whole module into a public surface for one
/// predicate. The two heuristics MUST agree on what "trivial" means
/// so we don't both stamp `alwaysinline` and `inlinehint` on the
/// same fn.
fn is_trivial_single_return(body: &HirBlock) -> bool {
    if body.stmts.len() != 1 || body.result.is_some() {
        return false;
    }
    matches!(
        &body.stmts[0],
        HirStmt {
            kind: HirStmtKind::Return(Some(_)),
            ..
        }
    )
}

/// Approximate body size — top-level statements only. A nested block
/// counts as one statement; recursing inside would mis-classify
/// short outer bodies whose inner block is large. The audit's later
/// cost-model phase (P6.2) replaces this with a real instruction
/// count.
fn body_stmt_count(body: &HirBlock) -> usize {
    body.stmts.len() + usize::from(body.result.is_some())
}

fn add_function_enum_attribute<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    name: &str,
) {
    let kind = inkwell::attributes::Attribute::get_named_enum_kind_id(name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirType};

    fn empty_block() -> HirBlock {
        HirBlock::new(Vec::new(), Span::dummy())
    }

    fn one_stmt_block() -> HirBlock {
        let expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(expr)), Span::dummy())],
            Span::dummy(),
        )
    }

    fn n_stmt_block(n: usize) -> HirBlock {
        let stmts: Vec<HirStmt> = (0..n)
            .map(|i| {
                let e = HirExpr::new(
                    HirNodeId::new(i as u32),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::IntLiteral(i as i64),
                );
                HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
            })
            .collect();
        HirBlock::new(stmts, Span::dummy())
    }

    #[test]
    fn trivial_single_return_detected() {
        assert!(is_trivial_single_return(&one_stmt_block()));
    }

    #[test]
    fn empty_body_not_trivial() {
        assert!(!is_trivial_single_return(&empty_block()));
    }

    #[test]
    fn body_stmt_count_basic() {
        assert_eq!(body_stmt_count(&empty_block()), 0);
        assert_eq!(body_stmt_count(&one_stmt_block()), 1);
        assert_eq!(body_stmt_count(&n_stmt_block(4)), 4);
    }
}
