//! Which parameters a callee **stores somewhere that outlives the call**.
//!
//! `OwnershipFacts::retains_arg` answered retention from one fact: the
//! declared convention. `own` retains, `borrowed` and `mut` do not — which is
//! true of the *right to release* and false of what actually happens to the
//! value. A callee that writes a borrowed parameter into a field keeps it,
//! says nothing, and the caller's teardown releases a buffer the callee's
//! object still points at:
//!
//! ```axle
//! class Box { data : i64[]; }
//! fn keep(bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
//! ```
//!
//! The HIR is unambiguous about it — `keep`'s whole body is
//! `param#0.field#0 = param#1` — so the fact is derivable, and this module
//! derives it.
//!
//! **Which way this runs conservative.** Answering `true` makes the caller
//! keep the value alive: at worst a leak, and at worst a heap-resident
//! allocation the escape pass could have promoted. Answering `false` makes
//! the caller release a block the callee still holds: a double free, landing
//! in the caller on a line that did nothing wrong. The two failures are not
//! symmetric, so an unrecognised store shape must widen the set, never
//! narrow it — hence the store target below is matched by *what it is not*
//! (a plain local) rather than by an enumeration of the escaping shapes.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirProgram};

/// `FunctionId.0` → parameter index → "this parameter is written into a
/// location that outlives the call".
pub(crate) type StoreAwayTable = Vec<Vec<bool>>;

/// Scan every function body once.
pub(crate) fn build(program: &HirProgram) -> StoreAwayTable {
    program
        .functions
        .iter()
        .map(|f| {
            let mut scan = Scan {
                stored: vec![false; f.params.len()],
            };
            walk_hir_block(&mut scan, &f.body);
            scan.stored
        })
        .collect()
}

struct Scan {
    stored: Vec<bool>,
}

impl Scan {
    /// Record a store of `value` into `target`, when both halves match:
    /// the value is a parameter read, and the target outlives the call.
    fn note(&mut self, target: &HirLValue, value: &HirExpr) {
        if !outlives_the_call(target) {
            return;
        }
        let HirExprKind::Param(id) = &value.kind else {
            return;
        };
        if let Some(slot) = self.stored.get_mut(id.0 as usize) {
            *slot = true;
        }
    }
}

impl HirVisit for Scan {
    fn visit_expr(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Assign(a) => self.note(&a.target, &a.value),
            HirExprKind::Compound(c) => self.note(&c.target, &c.value),
            _ => {}
        }
        walk_hir_expr(self, e);
    }
}

/// Does a write to this place survive the call?
///
/// A write to the callee's own `Local` or `Param` slot dies with the frame.
/// **Everything else is assumed to survive** — a field, an array element, a
/// global, a deref through a pointer, and any lvalue shape added later. The
/// default is deliberate: a store shape this function does not recognise
/// must read as "escapes", because the cost of guessing wrong the other way
/// is a double free rather than a missed optimisation.
fn outlives_the_call(target: &HirLValue) -> bool {
    !matches!(target, HirLValue::Local(_) | HirLValue::Param(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirType, LocalId, ParamId, TypeId};

    fn param(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I64,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn field_target() -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(param(0)),
            index: 0,
            origin: TypeId::new(1),
        }
    }

    #[test]
    fn test_outlives_the_call_rejects_a_callee_local() {
        assert!(!outlives_the_call(&HirLValue::Local(LocalId::new(0))));
    }

    #[test]
    fn test_outlives_the_call_rejects_a_parameter_slot() {
        assert!(!outlives_the_call(&HirLValue::Param(ParamId::new(0))));
    }

    #[test]
    fn test_outlives_the_call_accepts_a_field_store() {
        assert!(outlives_the_call(&field_target()));
    }

    #[test]
    fn test_scan_marks_a_parameter_written_into_a_field() {
        let mut scan = Scan {
            stored: vec![false, false],
        };
        scan.note(&field_target(), &param(1));
        assert_eq!(scan.stored, vec![false, true]);
    }

    #[test]
    fn test_scan_leaves_a_parameter_written_into_a_local_unmarked() {
        let mut scan = Scan {
            stored: vec![false, false],
        };
        scan.note(&HirLValue::Local(LocalId::new(0)), &param(1));
        assert_eq!(scan.stored, vec![false, false]);
    }

    #[test]
    fn test_scan_ignores_a_store_whose_value_is_not_a_parameter() {
        let mut scan = Scan {
            stored: vec![false],
        };
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I64,
            HirExprKind::Local(LocalId::new(0)),
        );
        scan.note(&field_target(), &local);
        assert_eq!(scan.stored, vec![false]);
    }
}
