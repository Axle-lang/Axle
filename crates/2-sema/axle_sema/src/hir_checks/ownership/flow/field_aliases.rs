//! The locals that are another name for a field's storage.
//!
//! `let a = h.buf;` copies a pointer, not a value: `a` and `h.buf` reach one
//! allocation, and a release written against either spelling ends the other's
//! life too. The lattice keys a place by the spelling it was read through, so
//! without this table a `drop a` leaves `h.buf` readable and a `drop h.buf`
//! leaves `a` readable, each a read of released storage.
//!
//! Entry: a function body. Exit: for every local bound once, to a field or to
//! another such alias, the field place it names. A local written anywhere else
//! names no single place and is left out, and so is an alias of a field the
//! body stores into: `let old = h.buf; h.buf = fresh; drop old;` releases the
//! storage the field *used* to hold, and marking the field dead would refuse
//! the program. A missed diagnostic is the side that errs.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExprKind, HirLValue, HirStmt, HirStmtKind};
use axle_hir_facts::place::alias::peel_transparent;

use super::diagnostics::field_path_of;
use super::state::BindingKey;

/// Local id → the field place it is a second name for.
#[derive(Default)]
pub(super) struct FieldAliases {
    places: HashMap<u32, BindingKey>,
}

impl FieldAliases {
    /// Read the aliases off `body`, declaration order.
    pub(super) fn collect(body: &HirBlock) -> Self {
        let mut scan = Scan::default();
        scan.visit_block(body);
        let places = scan
            .places
            .into_iter()
            .filter(|(local, place)| {
                !scan.rewritten.contains(local) && !scan.stored_places.contains(place)
            })
            .collect();
        Self { places }
    }

    /// The field place `local` names, if it is an alias of one.
    pub(super) fn place_of(&self, local: u32) -> Option<BindingKey> {
        self.places.get(&local).copied()
    }

    /// Every alias of `place`, in no particular order.
    pub(super) fn locals_of(&self, place: BindingKey) -> impl Iterator<Item = u32> + '_ {
        self.places
            .iter()
            .filter(move |(_, p)| **p == place)
            .map(|(local, _)| *local)
    }
}

#[derive(Default)]
struct Scan {
    places: HashMap<u32, BindingKey>,
    rewritten: HashSet<u32>,
    stored_places: HashSet<BindingKey>,
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                match &peel_transparent(init).kind {
                    HirExprKind::Field(field) => {
                        if let Some(path) =
                            field_path_of(&field.receiver, field.origin, field.index)
                        {
                            self.places.insert(decl.local.0, path.place);
                        }
                    }
                    HirExprKind::Local(source) => {
                        if let Some(place) = self.places.get(&source.0).copied() {
                            self.places.insert(decl.local.0, place);
                        }
                    }
                    _ => {}
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) => {
                self.rewritten.insert(id.0);
            }
            HirLValue::Field {
                receiver,
                origin,
                index,
                ..
            } => {
                if let Some(path) = field_path_of(receiver, *origin, *index) {
                    self.stored_places.insert(path.place);
                }
            }
            HirLValue::Param(_)
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}
