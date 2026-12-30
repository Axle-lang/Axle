//! The release of a struct value whose literal owes one for some of its fields
//! (a value it took over, a reference it counts) and only carries the others.
//!
//! A struct has no header: the value is released by running its synthesised
//! destructor over its address, which releases every field. A literal that
//! carries a field for its own owner (`Two { a: new Node(), b: named }`) cannot
//! hand that field to the destructor, and refusing the whole value leaks what
//! it did take, or the reference its `Shared<T>` field counts. So the carried
//! fields are set to null first, and the destructor, which skips a null field,
//! releases exactly what the literal owes.
//!
//! A store into a carried field (`two.b = new Node()`) changes what the field
//! holds. A store of storage the struct is then the only holder of takes the
//! field over: the destructor releases it, so the exit must not empty the
//! field. Any other store gives the field back to a value it does not own. The
//! store may run on one path only, so a carried field some store names gets a
//! drop flag, set while the field holds a value it does not own: written after
//! each store, read by the exit before it empties the field, and by a later store
//! before it releases what it displaces.
//!
//! Entry: a `let` of a struct value with a destructor, its initialiser a
//! literal split by [`Premises::takeover_of`] with the temps the value positions read.
//! Exit: a [`ReleasePlan::StackDtorClearing`] filed through the one ledger door,
//! the flags declared after the `let`, and at each exit one statement emptying
//! the fields still carried before the `StackDtor`.
//!
//! Where it errs, it leaks: a store parked in a block's
//! value hands the field back to its carried state; a buffer or a `string` is
//! never taken over by a store, since its tier is a routing stamp the store's
//! shape does not show; and a literal carrying a field no null can stand for
//! (an inline struct or enum) keeps no release at all.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::AccessBytes;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use axle_sema_facts::ownership::provenance::Premises;

use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::ledger::release::{CarriedField, ReleasePlan};
use crate::hir_passes::memory::drop_insertion::PASS_NAME;

/// The value a field is emptied in: the local holding it, its type, and the
/// struct or class that declares the field.
pub(super) struct StructPlace {
    pub(super) local: LocalId,
    pub(super) ty: HirType,
    pub(super) class: TypeId,
}

/// The fields of a local some store of the body names directly
/// (`local.f = v`): the carried fields worth a flag.
///
/// Read over the untouched body before any declaration is walked, since the
/// flag is declared with the struct and every store follows it.
#[derive(Debug, Default)]
pub(super) struct NamedFieldStores {
    /// `(local, flattened field index)` of every such store.
    stored: HashSet<(LocalId, FieldIndex)>,
}

impl NamedFieldStores {
    /// The stores of `body`.
    pub(super) fn of(body: &HirBlock) -> Self {
        let mut stores = NamedFieldStores::default();
        walk_hir_block(&mut stores, body);
        stores
    }

    /// `true` when some store writes field `index` of `local` by name.
    fn names(&self, local: LocalId, index: FieldIndex) -> bool {
        self.stored.contains(&(local, index))
    }

    /// The local and field `store` writes, when it is `local.f = v` with the
    /// local named directly.
    fn written_by(store: &HirExpr) -> Option<(LocalId, FieldIndex)> {
        let HirExprKind::Assign(assign) = &store.kind else {
            return None;
        };
        let HirLValue::Field {
            receiver, index, ..
        } = &assign.target
        else {
            return None;
        };
        let HirExprKind::Local(local) = receiver.peel_transparent().kind else {
            return None;
        };
        Some((local, *index))
    }
}

impl HirVisit for NamedFieldStores {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(written) = NamedFieldStores::written_by(expr) {
            self.stored.insert(written);
        }
        walk_hir_expr(self, expr);
    }
}

impl Walker<'_> {
    /// File the release a struct value `decl` binds owes: the destructor of
    /// `class` over the whole value, or over what its literal owes when it
    /// carries some fields. Returns the flag declarations to place after the
    /// `let`.
    ///
    /// A literal that takes every field is storage this body obtained and goes
    /// through the derived door like any allocation. A mixed one states no
    /// origin there (`origin_of` answers for the whole value), so the
    /// split is its acquisition and it is filed as acquired.
    pub(super) fn file_struct_value_release(
        &mut self,
        decl: &HirVariableDecl,
        class: TypeId,
        span: Span,
    ) -> Vec<HirStmt> {
        let Some(indices) = self.carried_by_literal(decl, class) else {
            self.file_release(
                decl.local,
                decl.init.as_ref(),
                ReleasePlan::StackDtor(class),
            );
            return Vec::new();
        };
        let place = StructPlace {
            local: decl.local,
            ty: decl.ty.clone(),
            class,
        };
        let mut flags = Vec::new();
        let mut carried = Vec::with_capacity(indices.len());
        for index in indices {
            let still_carried = self.mint_still_carried(&place, index, span, &mut flags);
            carried.push(CarriedField {
                index,
                still_carried,
            });
        }
        self.file_release_acquired(
            decl.local,
            ReleasePlan::StackDtorClearing { class, carried },
        );
        flags
    }

    /// The fields `decl`'s literal carries, when it owes a release for another
    /// one and every carried one can be emptied with a null.
    ///
    /// A rebound local is refused: the release is planned from this literal,
    /// and a later one may carry a field this one took.
    fn carried_by_literal(&self, decl: &HirVariableDecl, class: TypeId) -> Option<Vec<FieldIndex>> {
        let HirExprKind::StructInit(literal) = &decl.init.as_ref()?.peel_transparent().kind else {
            return None;
        };
        if self.rebound_locals.contains(&decl.local) {
            return None;
        }
        let takeover = self.literal_sources().takeover_of(literal);
        let carried: Vec<FieldIndex> = takeover.carried().collect();
        if carried.is_empty() || !takeover.owes_a_release() {
            return None;
        }
        let all_emptiable = carried
            .iter()
            .all(|index| self.emptiable_field_ty(class, *index).is_some());
        all_emptiable.then_some(carried)
    }

    /// A flag for field `index` of the struct at `place`, declared set into
    /// `out`, when a store of the body names the field and the field holds an
    /// object; `None` leaves the field emptied at every exit.
    fn mint_still_carried(
        &mut self,
        place: &StructPlace,
        index: FieldIndex,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> Option<LocalId> {
        let holds_an_object = self
            .emptiable_field_ty(place.class, index)
            .is_some_and(|ty| self.holds_an_object(&ty));
        if !holds_an_object || !self.named_field_stores.names(place.local, index) {
            return None;
        }
        Some(self.declare_flag(place.local, FlagState::Set, span, out))
    }

    /// `true` for a field whose value is one heap object. An object stored as
    /// `new T(..)` names its tier in the expression (a frame object is spelled
    /// apart), where a buffer's tier is a routing stamp, so only an object is
    /// handed to the destructor on the strength of the store's shape.
    fn holds_an_object(&self, field_ty: &HirType) -> bool {
        let value = field_ty.peel_nullable();
        matches!(value, HirType::HeapOwned(inner) if inner.peel_class_id().is_some())
            || matches!(value, HirType::User(id) if self.is_heap_class(*id))
    }

    /// The declared type of field `index` of `class`, when a null can stand
    /// for its value: an owned object, a heap class, a `string`, a dynamic
    /// array, or a nullable of one. Every release a destructor emits for such a
    /// field skips a null.
    fn emptiable_field_ty(&self, class: TypeId, index: FieldIndex) -> Option<HirType> {
        let (_, def) = self.tables.types.get(class.index())?;
        let ty = def.declared_fields().get(index.index())?.ty.clone();
        let value = ty.peel_nullable();
        let holds_a_pointer = matches!(value, HirType::HeapOwned(_) | HirType::String)
            || value.is_dynamic_array()
            || matches!(value, HirType::User(id) if self.is_heap_class(*id));
        holds_a_pointer.then_some(ty)
    }

    /// The flag of the carried field `store` writes, when it names one.
    fn flag_of_carried_store(&self, store: &HirExpr) -> Option<LocalId> {
        let (local, index) = NamedFieldStores::written_by(store)?;
        self.still_carried_flag(local, index)
    }

    /// The flag of field `index` of `receiver`, when a literal carried it there.
    pub(in super::super) fn flag_of_carried_field(
        &self,
        receiver: &HirExpr,
        index: FieldIndex,
    ) -> Option<LocalId> {
        let holder = receiver.peel_transparent().reads_local()?;
        self.still_carried_flag(holder, index)
    }

    /// `release`, of the value `store` displaces, for a field a literal carried: run
    /// only when an earlier store took the field over, `if (!flag) { release }`. The
    /// value the literal put there is released under its own name.
    pub(in super::super) fn once_the_field_is_taken_over(
        &mut self,
        store: &HirExpr,
        release: HirStmt,
    ) -> HirStmt {
        match self.flag_of_carried_store(store) {
            Some(flag) => self.guarded_by_flag(flag, release, store.span),
            None => release,
        }
    }

    /// `true` when `store` writes a carried field whose flag the statement
    /// walk writes after it, which a block's tail cannot follow.
    pub(super) fn writes_a_flagged_carried_field(&self, store: &HirExpr) -> bool {
        self.flag_of_carried_store(store).is_some()
    }

    /// The flag write a store into a carried field owes once it has run: clear
    /// when the value is storage the struct is now the only holder of, by the
    /// reading a literal's field gets ([`Premises::of_field`]), set for any
    /// other value.
    ///
    /// After the store, so a value that raises leaves the flag saying what the
    /// field still holds.
    pub(super) fn carried_flag_after_store(
        &mut self,
        store: &HirExpr,
        span: Span,
    ) -> Option<HirStmt> {
        let flag = self.flag_of_carried_store(store)?;
        let HirExprKind::Assign(assign) = &store.kind else {
            return None;
        };
        let stored = self.literal_sources().of_field(&assign.value);
        let state = match stored.becomes_a_part() {
            true => FlagState::Clear,
            false => FlagState::Set,
        };
        Some(self.flag_assignment(flag, state, span))
    }

    /// A store into a carried field parked in a block's value, which nothing
    /// can follow: the flag is set before it, so an exit empties the field —
    /// a leak when the value was taken over, never a release of a value the
    /// struct does not own.
    pub(super) fn carry_before_block_value_store(
        &mut self,
        store: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        if let Some(flag) = self.flag_of_carried_store(store) {
            let carried = self.flag_assignment(flag, FlagState::Set, span);
            out.push(carried);
        }
    }

    /// `dtor`, the destructor run over `place`, preceded by the null stores
    /// that empty each of its `carried` fields still holding the value it was
    /// carried with.
    ///
    /// The filing proved every carried field emptiable; one that does not
    /// resolve here is drift between the two, reported and given no destructor,
    /// which leaks rather than releasing a carried value.
    pub(super) fn carried_cleared_before(
        &mut self,
        place: &StructPlace,
        carried: &[CarriedField],
        dtor: HirStmt,
        span: Span,
    ) -> HirStmt {
        let mut stmts = Vec::with_capacity(carried.len() + 1);
        for field in carried {
            let Some(field_ty) = self.emptiable_field_ty(place.class, field.index) else {
                self.errors.push(SemanticError::lowering_invariant_broken(
                    PASS_NAME,
                    "a carried field filed as emptiable does not hold a pointer",
                    span,
                ));
                return HirStmt::new(HirStmtKind::Error, span);
            };
            let empty = self.empty_field(place, field.index, field_ty, span);
            let cleared = match field.still_carried {
                Some(flag) => self.while_carried(flag, empty, span),
                None => empty,
            };
            stmts.push(cleared);
        }
        stmts.push(dtor);
        let block = HirExprKind::Block(Box::new(HirBlock::new(stmts, span)));
        let teardown = self.build_expr(span, HirType::Unit, block);
        HirStmt::new(HirStmtKind::Expression(teardown), span)
    }

    /// `if (flag) { empty }`: the field is emptied only while it holds a value
    /// it does not own.
    fn while_carried(&mut self, flag: LocalId, empty: HirStmt, span: Span) -> HirStmt {
        let condition = self.build_expr(span, HirType::Bool, HirExprKind::Local(flag));
        let guard = HirIfStmt {
            condition,
            then_block: HirBlock::new(vec![empty], span),
            else_arm: None,
        };
        HirStmt::new(HirStmtKind::If(guard), span)
    }

    /// `place.field#index = null`.
    pub(super) fn empty_field(
        &mut self,
        place: &StructPlace,
        index: FieldIndex,
        field_ty: HirType,
        span: Span,
    ) -> HirStmt {
        let receiver = self.build_expr(span, place.ty.clone(), HirExprKind::Local(place.local));
        let null = self.build_expr(span, field_ty.clone(), HirExprKind::NullLiteral);
        let store = self.build_expr(
            span,
            field_ty,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index,
                    origin: place.class,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(null),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(store), span)
    }
}
