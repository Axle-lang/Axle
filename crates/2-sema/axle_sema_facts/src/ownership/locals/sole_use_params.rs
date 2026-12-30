//! The parameters a body can move into a place without a second holder.
//!
//! A parameter the caller gives up holds a value nothing else owns, provided the
//! body names it only once. A second mention (`a.f = r; b.g = r;`, or a read
//! after the store) is a second holder of one buffer, and releasing what a later
//! store displaces would free storage the other still reads.
//!
//! Entry: one function. Exit: the ids of its surrendered parameters mentioned
//! exactly once, which errs towards a leak for every other shape.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::ParamId;
use axle_hir_core::verdict::ContainerMove;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, HirVisit};

/// The parameters of one body its caller gave up and it names exactly once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoleUseParams {
    ids: HashSet<ParamId>,
}

impl SoleUseParams {
    /// Among the `own` parameters of `function`.
    pub fn owned(function: &HirFunction) -> Self {
        Self::named_once(function, function.own_params())
    }

    /// Among those and the ones a container's body consumes by contract.
    pub fn owned_or_consumed(function: &HirFunction) -> Self {
        let consumed = function
            .params
            .iter()
            .filter(|param| param.container_move == ContainerMove::Consumes);
        Self::named_once(function, function.own_params().chain(consumed))
    }

    fn named_once<'f>(
        function: &HirFunction,
        surrendered: impl Iterator<Item = &'f HirParameter>,
    ) -> Self {
        let mut mentions = Mentions::default();
        walk_hir_function(&mut mentions, function);
        let ids = surrendered
            .map(|param| param.id)
            .filter(|id| mentions.counts.get(id) == Some(&1))
            .collect();
        Self { ids }
    }

    /// The parameters, by id.
    pub fn ids(&self) -> &HashSet<ParamId> {
        &self.ids
    }
}

#[derive(Default)]
struct Mentions {
    counts: HashMap<ParamId, u32>,
}

impl HirVisit for Mentions {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = &expr.kind {
            *self.counts.entry(*id).or_insert(0) += 1;
        }
        walk_hir_expr(self, expr);
    }
}
