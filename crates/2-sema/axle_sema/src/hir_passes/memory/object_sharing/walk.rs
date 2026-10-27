//! The walk that files every store into an owning place.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_lambda, HirVisit};
use axle_hir::{
    FunctionId, HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef, SharingSite, TypeId,
};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::ownership::{Sharing, Source};

use super::families::{self, Ledger};
use super::places::OwningPlace;
use super::source::StoredValues;
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// File every store of every body, and close the ledger.
pub(super) fn file_stores(
    program: &HirProgram,
    ownership: &OwnershipFacts,
    returns_fresh: &[ReturnedStorage],
) -> Sharing<TypeId, SharingSite> {
    let mut ledger = families::declare_classes(program);
    let mut united = HashSet::new();
    for function in program.functions.iter().filter(|f| f.is_rewritable_body()) {
        let mut walker = StoreWalker {
            program,
            values: Some(StoredValues::of(function, ownership, returns_fresh)),
            function: Some(function.id),
            ledger: &mut ledger,
            united: &mut united,
        };
        walk_hir_function(&mut walker, function);
    }
    for lambda in &program.lambdas {
        let mut walker = StoreWalker {
            program,
            values: None,
            function: None,
            ledger: &mut ledger,
            united: &mut united,
        };
        walk_hir_lambda(&mut walker, lambda);
    }
    ledger.close()
}

/// What a store holds a class through.
enum Held {
    /// An owned pointer to a class, or to a base of one.
    Class(TypeId),
    /// A `dyn Trait` slot: any implementer may be in it.
    TraitSlot(TypeId),
}

impl Held {
    /// The class or trait an owned pointer of type `ty` leads to, if it leads
    /// to a class that carries facts.
    fn of(program: &HirProgram, ty: &HirType) -> Option<Held> {
        let ty = match ty {
            HirType::Nullable(inner) => inner,
            other => other,
        };
        let HirType::HeapOwned(pointee) = ty else {
            return None;
        };
        let id = match &**pointee {
            HirType::User(id) => *id,
            HirType::TraitObject { trait_id, .. } => *trait_id,
            _ => return None,
        };
        let def = program.type_def(id);
        if matches!(def, HirTypeDef::Trait { .. }) {
            return Some(Held::TraitSlot(id));
        }
        def.class_facts().map(|_| Held::Class(id))
    }
}

struct StoreWalker<'a> {
    program: &'a HirProgram,
    /// `None` in a lambda body, where nothing about the stored values is
    /// known and every one is read as a second holder.
    values: Option<StoredValues<'a>>,
    function: Option<FunctionId>,
    ledger: &'a mut Ledger,
    united: &'a mut HashSet<TypeId>,
}

impl StoreWalker<'_> {
    fn file_store(&mut self, assign: &HirExpr) {
        let HirExprKind::Assign(store) = &assign.kind else {
            return;
        };
        let Some(into) = OwningPlace::written_by(&store.target) else {
            return;
        };
        let Some(held) = Held::of(self.program, &store.value.ty) else {
            return;
        };
        let family = match held {
            Held::Class(id) => id,
            Held::TraitSlot(id) => {
                families::unite_trait_slot(self.program, self.ledger, id, self.united);
                id
            }
        };
        let source = match &self.values {
            Some(values) => values.source_of(&store.value),
            None => Source::Place(OwningPlace::Unproven),
        };
        let kind = match &source {
            Source::Place(place) => place.witness_kind(),
            Source::Fresh | Source::Moved => OwningPlace::Unproven.witness_kind(),
        };
        let site = SharingSite {
            function: self.function,
            node: Some(assign.id),
            kind,
            stored: family,
        };
        self.ledger.store(&into, family, source, site);
    }
}

impl HirVisit for StoreWalker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.file_store(expr);
        walk_hir_expr(self, expr);
    }
}
