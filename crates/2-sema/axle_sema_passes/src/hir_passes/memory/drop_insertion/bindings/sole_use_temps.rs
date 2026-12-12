//! The temps a lowering puts between a producer and the place that takes it over.
//!
//! Built once per function, consulted by `ledger::acquisition` when it asks
//! whether a struct literal was built from storage this body obtained, and by
//! `program::returns_fresh` when the literal is what a function returns — one
//! answer for the two, or a returned struct is released by a caller its callee
//! never handed it to.
//!
//! Nothing hands a producer straight to its owning field: lowering parks it
//! first (`let t = concat(a, b);` or `let t = name(i);`, then `S { t: t }`), so
//! the field reads a local. A class's constructor *assigns* and carries the
//! producer; a struct literal meets the question always.
//!
//! The producer is a concatenation or a call proven to mint its `string` —
//! the same producers `materialize_temps` parks and the field-ownership scan
//! (`synth_destructors::owned_string_fields`) follows a temp to, so a field the
//! destructor releases is one the literal is credited with.
//!
//! The set is narrow and must stay so: a qualifying local owes **no release of
//! its own**. A `T[]` temp does — `drop_insertion` files one at its declaration —
//! and letting a literal take its value over would put two releases on one buffer,
//! since the literal's claim joins the backing the *literal* reaches and not the
//! temp's. That is a double free traded for a leak, the wrong direction of the
//! two. So only `string` temps qualify — the shape the question was raised for,
//! and the one this pass files nothing for: its release, when owed, is
//! `hir_analyses::ffi_string_ownership`'s and is withheld the moment the value is
//! stored into a field.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::reclaim::{is_fresh_owned_alloc, FreshTemps};
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The `string` locals of one function that a literal may take the value of.
pub(in crate::hir_passes) struct SoleUseTemps<'a> {
    ids: HashSet<u32>,
    /// The type definitions a literal's fields are read against.
    types: &'a OwnershipFacts,
}

impl<'a> SoleUseTemps<'a> {
    /// The set for a function nothing was scanned in: no local is a temp, and
    /// a literal's fields are still read against `types`.
    #[cfg(test)]
    pub(in crate::hir_passes) fn without_temps(types: &'a OwnershipFacts) -> SoleUseTemps<'a> {
        SoleUseTemps {
            ids: HashSet::new(),
            types,
        }
    }

    /// Scan `f` for them: a `string` binding whose initialiser is a fresh
    /// owned allocation — or a call `strings` proves mints one — and which the
    /// body reads exactly once.
    ///
    /// Exactly once, not at most once: a local nothing reads is not a temp
    /// anything took over, and counting it would say a literal obtained
    /// storage no expression in it mentions.
    pub(in crate::hir_passes) fn of(
        f: &HirFunction,
        ownership: &'a OwnershipFacts,
        strings: &OwnedStringProducers,
    ) -> SoleUseTemps<'a> {
        let mut scan = Scan {
            ownership,
            strings,
            fresh: HashSet::new(),
            reads: HashMap::new(),
        };
        walk_hir_function(&mut scan, f);
        SoleUseTemps {
            ids: scan
                .fresh
                .iter()
                .copied()
                .filter(|id| scan.reads.get(id).copied() == Some(1))
                .collect(),
            types: ownership,
        }
    }
}

impl FreshTemps for SoleUseTemps<'_> {
    fn is_sole_use_fresh(&self, local: u32) -> bool {
        self.ids.contains(&local)
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.types.store_holds_nothing(ty)
    }
}

/// What one body knows when it asks whether a struct literal takes a value
/// over: the temps lowering parked producers in, and what each callee hands
/// back.
///
/// The one [`FreshTemps`] the walker, the positions and the return paths ask a
/// literal with, so a field the release of a `let` credits to the literal is
/// the field its position sends into it. A return path adds only the buffers a
/// returned literal carries out, which no `let` literal can name
/// (`path_verdict::ReturnSources`).
#[derive(Clone, Copy)]
pub(in crate::hir_passes) struct LiteralSources<'a> {
    /// The `string` temps a literal may take a buffer over from.
    pub(in crate::hir_passes) temps: &'a SoleUseTemps<'a>,
    /// What a call sitting in a field hands its caller.
    pub(in crate::hir_passes) callees: CalleeReturns<'a>,
}

impl FreshTemps for LiteralSources<'_> {
    fn is_sole_use_fresh(&self, local: u32) -> bool {
        self.temps.is_sole_use_fresh(local)
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.temps.owns_nothing(ty)
    }

    fn call_hands_over(&self, target: &HirCallTarget) -> bool {
        self.callees.hands_over(target)
    }
}

/// One walk: which `string` locals hold a fresh producer, and how many times
/// each is read.
struct Scan<'a> {
    ownership: &'a OwnershipFacts,
    strings: &'a OwnedStringProducers,
    fresh: HashSet<u32>,
    reads: HashMap<u32, usize>,
}

impl Scan<'_> {
    /// `true` when `init` hands the binding a buffer nothing else names.
    fn mints_a_buffer(&self, init: &HirExpr) -> bool {
        if is_fresh_owned_alloc(init) {
            return true;
        }
        if let HirExprKind::Call(call) = &init.kind {
            return self
                .strings
                .call_returns_owned(&call.target, self.ownership);
        }
        false
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if matches!(decl.ty, HirType::String) {
                if let Some(init) = decl.init.as_ref() {
                    if self.mints_a_buffer(init) {
                        self.fresh.insert(decl.local.0);
                    }
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // Every read, wherever it sits — an argument, a second store, a
        // return. The count is what makes "nothing else reaches this buffer"
        // a fact rather than a hope.
        if let HirExprKind::Local(id) = &expr.kind {
            if matches!(expr.ty, HirType::String) {
                *self.reads.entry(id.0).or_insert(0) += 1;
            }
        }
        walk_hir_expr(self, expr);
    }
}
