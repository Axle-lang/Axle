//! The temps a lowering puts between a producer and the place that takes it over.
//!
//! Built once per function, consulted by `ledger::origin` when it asks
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
//! the same producers `own_arg_temps` names and the field-ownership scan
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

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, HirLValue, StorageOrigin};
use axle_hir::program::HirFunction;
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::provenance::{NoPremises, Premises};
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;
use axle_sema_ownership::provenance::{MadeShape, StorageProvenance};

use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The `string` locals of one function that a literal may take the value of.
pub(in crate::hir_passes) struct SoleUseTemps<'a> {
    ids: HashSet<LocalId>,
    /// The type definitions a literal's fields are read against.
    types: &'a OwnershipFacts,
}

impl<'a> SoleUseTemps<'a> {
    /// Scan `f` for them: a `string` binding given nothing but fresh owned
    /// allocations, or calls `strings` proves mint one, by its declaration or by a
    /// store (`{ t = concat(a, b); t }`), and which the body reads exactly once.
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
            given_another_value: HashSet::new(),
            reads: HashMap::new(),
        };
        walk_hir_function(&mut scan, f);
        SoleUseTemps {
            ids: scan
                .fresh
                .difference(&scan.given_another_value)
                .copied()
                .filter(|id| scan.reads.get(id).copied() == Some(1))
                .collect(),
            types: ownership,
        }
    }
}

impl Premises for SoleUseTemps<'_> {
    /// The text such a temp holds was joined by its initialiser.
    fn of_local(&self, local: LocalId) -> StorageProvenance {
        match self.ids.contains(&local) {
            true => StorageProvenance::Made(MadeShape::Text),
            false => StorageProvenance::EXISTING,
        }
    }

    fn owns_nothing(&self, ty: &HirType) -> bool {
        self.types.store_holds_nothing(ty)
    }
}

/// What one body knows when it asks whether a struct literal takes a value
/// over: the temps lowering parked producers in, and what each callee hands
/// back.
///
/// The one [`Premises`] the walker, the positions and the return paths ask a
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

impl Premises for LiteralSources<'_> {
    fn of_local(&self, local: LocalId) -> StorageProvenance {
        self.temps.of_local(local)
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
    /// The locals given a buffer nothing else names.
    fresh: HashSet<LocalId>,
    /// The locals given a value another owner may hold.
    given_another_value: HashSet<LocalId>,
    reads: HashMap<LocalId, usize>,
}

impl Scan<'_> {
    /// Note that `local` is given `value`, when it is a text.
    fn note_given(&mut self, local: LocalId, value: &HirExpr) {
        if !value.ty.is_string() {
            return;
        }
        match self.mints_a_buffer(value) {
            true => self.fresh.insert(local),
            false => self.given_another_value.insert(local),
        };
    }

    /// `true` when `init` hands the binding a buffer nothing else names.
    fn mints_a_buffer(&self, init: &HirExpr) -> bool {
        if let StorageOrigin::Call(call) = init.storage_origin() {
            return self
                .strings
                .call_returns_owned(&call.target, self.ownership);
        }
        NoPremises.provenance_of(init).made_here()
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(decl) = stmt.as_variable_decl() {
            if let Some(init) = &decl.init {
                self.note_given(decl.local, init);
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
                *self.reads.entry(*id).or_insert(0) += 1;
            }
        }
        if let HirExprKind::Assign(store) = &expr.kind {
            if let HirLValue::Local(local) = store.target {
                self.note_given(local, &store.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}
