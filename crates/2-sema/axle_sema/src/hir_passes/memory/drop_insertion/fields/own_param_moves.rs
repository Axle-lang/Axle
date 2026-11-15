//! The `own` parameters a body can move into a field without a second holder.
//!
//! An `own` parameter is handed over by the caller, so a store of it into a
//! field moves in a value nothing else owns — provided the body names it only
//! once. A second mention (`a.f = r; b.g = r;`, or a read after the store) is a
//! second holder of one buffer, and releasing the displaced value would free
//! storage the other still reads.
//!
//! Entry: one function. Exit: the ids of its `own` parameters mentioned exactly
//! once, which errs towards a leak for every other shape.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction};

/// The `own` parameters of one body that it names exactly once.
pub(super) struct OwnParamMoves {
    once: HashSet<u32>,
}

impl OwnParamMoves {
    /// The single-mention `own` parameters of `function`.
    pub(super) fn of(function: &HirFunction) -> Self {
        let mut mentions = Mentions::default();
        walk_hir_function(&mut mentions, function);
        let once = function
            .params
            .iter()
            .filter(|param| param.ownership == OwnershipKind::Owned)
            .filter(|param| mentions.counts.get(&param.id.0) == Some(&1))
            .map(|param| param.id.0)
            .collect();
        OwnParamMoves { once }
    }

    /// `true` when `param` is an `own` parameter named once in the body.
    pub(super) fn contains(&self, param: u32) -> bool {
        self.once.contains(&param)
    }
}

#[derive(Default)]
struct Mentions {
    counts: HashMap<u32, u32>,
}

impl HirVisit for Mentions {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = &expr.kind {
            *self.counts.entry(id.0).or_insert(0) += 1;
        }
        walk_hir_expr(self, expr);
    }
}
