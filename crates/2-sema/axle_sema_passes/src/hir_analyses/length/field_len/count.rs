//! Premise 2 — every write's count is the same constant.
//!
//! `new T[N]`, `T[N](v)` and a heap array literal all write
//! `length = N` into the buffer's `[capacity | length]` header at allocation,
//! which is the very word the `Header` guard would have loaded. A count that is
//! not compile-time at the writing site reads as `None` and disqualifies the
//! field rather than being skipped.
//!
//! Two spellings of `N` reach here: a count the write computes itself (a
//! literal, a named constant, a product), and one that arrives as a constructor
//! parameter — answered by [`super::constructors`] only when every construction
//! site passes the same constant, and read for a write in the class's own
//! constructor alone (a `ParamId` is per-function and the ids collide).

use std::collections::HashMap;

use axle_hir_core::ids::ParamId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirGlobal;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::int::const_eval::const_int;

use super::constructors::CtorSites;

/// The element count an allocation expression writes into its buffer's header,
/// or `None` when the value is not an allocation with a compile-time count.
///
/// `ctor` is the construction-site facts of the class whose own constructor is
/// being scanned, and only there; `None` everywhere else, so a count that reads
/// a parameter outside that constructor never resolves.
pub(super) fn allocation_count(
    globals: &[HirGlobal],
    ctor: Option<&CtorSites>,
    value: &HirExpr,
) -> Option<u64> {
    let count_expr = match &value.kind {
        HirExprKind::NewArray(m) => &m.count,
        HirExprKind::ArrayRepeat { count, .. } => count,
        HirExprKind::HeapArrayInit { elements, .. } => {
            return u64::try_from(elements.len()).ok().filter(|n| *n > 0)
        }
        _ => return None,
    };
    let n = const_int(globals, count_expr)
        .or_else(|| ctor.and_then(|sites| parameter_count(globals, sites, count_expr)))?;
    // A count above `u32::MAX` has no LLVM array type to be addressed
    // through, and codegen refuses one rather than truncating; leaving it
    // `Header` keeps that door shut.
    u64::try_from(n)
        .ok()
        .filter(|n| *n > 0 && *n <= u64::from(u32::MAX))
}

/// The count an expression has once every constructor parameter it reads is
/// replaced by the value the construction sites agree on.
fn parameter_count(globals: &[HirGlobal], sites: &CtorSites, count_expr: &HirExpr) -> Option<i128> {
    let values = sites.values_for(count_expr)?;
    // The clone is the substitution: `const_int` is the single evaluator of an
    // integer tree, and threading a parameter environment through it would
    // restate its operator table. The copy is a count expression, evaluated
    // once and discarded.
    let mut substituted = count_expr.clone();
    Substituted { values: &values }.visit_expr(&mut substituted);
    const_int(globals, &substituted)
}

/// Replaces each `Param` with the constant its construction sites agree on.
/// A parameter left unreplaced is one no site pinned, and `const_int` then
/// declines the whole tree — the conservative answer.
struct Substituted<'a> {
    values: &'a HashMap<ParamId, i128>,
}

impl HirVisitMut for Substituted<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Param(id) = expr.kind {
            if let Some(&value) = self.values.get(&id) {
                expr.kind = HirExprKind::IntLiteral(value);
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}
