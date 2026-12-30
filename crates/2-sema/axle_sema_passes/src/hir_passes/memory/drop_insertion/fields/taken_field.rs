//! `return b.leaf` out of an object the body allocated and releases whole, the
//! field read bare or through the one name it was bound to
//! (`let t = b.leaf; return t;`).
//!
//! The returned object leaves its field before the holder's release runs: the
//! walk binds the value to a temp, empties the field, releases the holder —
//! whose destructor skips the empty field — and returns the temp. The object
//! then has one owner, the caller.
//!
//! Three readers ask the same shape, and each asks it here:
//!
//! | Reader | Question |
//! |---|---|
//! | `escape::collector` | does this `return` leave the holder in its frame? |
//! | `walk::return_exit` | does this `return` take its object out of a field first? |
//! | `program::returns_fresh` | does the caller own what this path returns? |
//!
//! The walk answers over the body `stores::first_store` folded, which only turns
//! a store into a declaration, so every return `returns_fresh` proves is one
//! the walk empties. The walk may empty a field `returns_fresh` did not prove:
//! the caller then releases nothing, and the object leaks.
//!
//! The escape walk asks earlier, over the body before the checks rewrite it. A
//! return it proves and the walk does not reads the holder at the exit, and
//! the exit spares what its value reads: the holder leaks, it is not released
//! under its caller's object.
//!
//! Each condition shuts out an owner the caller would share the object with,
//! or a reader of the emptied field:
//!
//! 1. the holder is a local declared `new C(..)` and never bound again;
//! 2. it appears only as the receiver of a field read or of a store into a
//!    field, so no call, alias or move keeps it, or reads the field, past the
//!    return;
//! 3. `C`'s teardown releases fields and runs no user `drop()`, base chain
//!    included (`Finalization::FieldRelease`), so nothing reads the emptied
//!    field;
//! 4. the field is read once and never stored into, and the name is read once
//!    and never bound again, so no second name shares the object and the field
//!    still holds it at the exit;
//! 5. the value is an object, since emptying a field is storing a null pointer;
//! 6. the function is not a machine, whose `return` the coroutine rewrite
//!    turns into a resume.
//!
//! Entry: one function's body, before the walk. Exit: answers only.

use std::cell::LazyCell;
use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::Finalization;

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirLValue};
use axle_hir::program::{HirFunction, HirTypeDef};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

/// One field of an object a local holds: the place a `return` empties.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) struct HeldField {
    /// The local holding the object.
    pub(in super::super) holder: LocalId,
    /// The field, by flattened index.
    pub(in super::super) index: FieldIndex,
    /// The class that declares the field.
    pub(in super::super) origin: TypeId,
}

impl HeldField {
    /// The field `read` reads, when its receiver is a bare local.
    fn read_by(read: &HirFieldExpr) -> Option<Self> {
        let HirExprKind::Local(holder) = read.receiver.kind else {
            return None;
        };
        Some(HeldField {
            holder,
            index: read.index,
            origin: read.origin,
        })
    }

    /// The field `target` writes, when its receiver is a bare local.
    fn written_by(target: &HirLValue) -> Option<Self> {
        let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = target
        else {
            return None;
        };
        let HirExprKind::Local(holder) = receiver.kind else {
            return None;
        };
        Some(HeldField {
            holder,
            index: *index,
            origin: *origin,
        })
    }
}

/// Per function, the fields a `return` takes out of their holder.
#[derive(Debug, Default)]
pub(in crate::hir_passes::memory) struct TakenFields {
    /// The names a `return` may hand out, each with the field it was bound to.
    through_names: HashMap<LocalId, HeldField>,
    /// The fields a `return` may hand out bare.
    bare: HashSet<HeldField>,
}

impl TakenFields {
    /// The fields `f`'s returns take out, read off its body as it stands.
    pub(in crate::hir_passes::memory) fn of(
        f: &HirFunction,
        types: &[(TypeId, HirTypeDef)],
    ) -> Self {
        if f.is_machine() {
            return TakenFields::default();
        }
        let mut census = Census::default();
        walk_hir_block(&mut census, &f.body);
        // Most bodies hold no field to take out, and never ask.
        let rebound = LazyCell::new(|| f.body.binding_writes().locals);
        let teardowns = Teardowns { types };
        let leaves_its_holder = |field: &HeldField| {
            let releases_fields_only = census
                .holders
                .get(&field.holder)
                .is_some_and(|class| teardowns.release_fields_only(*class));
            releases_fields_only
                && census.reads_of(field.holder) == 0
                && census.field_reads.get(field) == Some(&1)
                && !census.field_stores.contains(field)
                && !rebound.contains(&field.holder)
        };
        let through_names = census
            .names
            .iter()
            .filter(|(name, field)| {
                leaves_its_holder(field) && census.reads_of(**name) == 1 && !rebound.contains(*name)
            })
            .map(|(name, field)| (*name, *field))
            .collect();
        let bare = census
            .field_reads
            .keys()
            .filter(|field| leaves_its_holder(field))
            .copied()
            .collect();
        TakenFields {
            through_names,
            bare,
        }
    }

    /// The field `value`, when a `return` hands it out, takes out of its
    /// holder.
    pub(in super::super) fn taken_by(&self, value: &HirExpr) -> Option<HeldField> {
        if !matches!(value.ty.peel_nullable(), HirType::HeapOwned(_)) {
            return None;
        }
        if let HirExprKind::Local(name) = &value.kind {
            return self.through_names.get(name).copied();
        }
        let HirExprKind::Field(read) = &value.kind else {
            return None;
        };
        HeldField::read_by(read).filter(|field| self.bare.contains(field))
    }

    /// `true` when `value`, returned, is an object taken out of its holder's
    /// field: the caller is then its only owner.
    pub(in crate::hir_passes::memory) fn takes_out(&self, value: &HirExpr) -> bool {
        self.taken_by(value).is_some()
    }
}

/// The program's type table, asked what tearing a class down runs.
#[derive(Clone, Copy)]
struct Teardowns<'a> {
    types: &'a [(TypeId, HirTypeDef)],
}

impl Teardowns<'_> {
    /// `true` when tearing an instance of `class` down releases its fields and
    /// runs no code a user wrote, base chain included.
    fn release_fields_only(&self, class: TypeId) -> bool {
        self.types
            .get(class.index())
            .and_then(|(_, def)| def.class_facts())
            .is_some_and(|facts| matches!(facts.finalization, Finalization::FieldRelease))
    }
}

/// One walk over a body: the holders, the names bound to their fields, and how
/// often each local and each field is read.
#[derive(Default)]
struct Census {
    /// The locals declared from a new object, with its class.
    holders: HashMap<LocalId, TypeId>,
    /// The locals declared from a field read of a holder.
    names: HashMap<LocalId, HeldField>,
    /// The reads of each local anywhere but as the receiver of a field access.
    reads: HashMap<LocalId, usize>,
    /// The reads of each field of a local.
    field_reads: HashMap<HeldField, usize>,
    /// The fields of a local some store writes.
    field_stores: HashSet<HeldField>,
}

impl Census {
    fn reads_of(&self, local: LocalId) -> usize {
        self.reads.get(&local).copied().unwrap_or(0)
    }

    /// Record what `decl` binds: a new object, or an object read out of a
    /// field.
    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        let Some(init) = &decl.init else {
            return;
        };
        let allocated = init.peel_casts();
        if let HirExprKind::HeapAlloc(object) | HirExprKind::StackAlloc(object) = &allocated.kind {
            self.holders.insert(decl.local, object.ty);
        }
        let HirExprKind::Field(read) = &init.kind else {
            return;
        };
        if let Some(field) = HeldField::read_by(read) {
            self.names.insert(decl.local, field);
        }
    }
}

impl HirVisit for Census {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.note_declaration(decl);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Field(read) = &expr.kind {
            if let Some(field) = HeldField::read_by(read) {
                *self.field_reads.entry(field).or_insert(0) += 1;
                return;
            }
        }
        if let HirExprKind::Assign(store) = &expr.kind {
            if let Some(field) = HeldField::written_by(&store.target) {
                self.field_stores.insert(field);
                self.visit_expr(&store.value);
                return;
            }
        }
        if let HirExprKind::Local(local) = &expr.kind {
            *self.reads.entry(*local).or_insert(0) += 1;
        }
        walk_hir_expr(self, expr);
    }
}
