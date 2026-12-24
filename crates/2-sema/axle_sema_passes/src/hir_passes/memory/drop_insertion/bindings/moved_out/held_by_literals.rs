//! What a struct takes with it when it leaves.
//!
//! `let p = Pack { xs: s }` leaves `s` its own release while `p` stays: the
//! literal only carries it. Once `p` is stored in a field or given away, its
//! new holder releases every field of it, so `s` has left with `p`.
//!
//! Entry: the locals each struct local holds, noted as the walk meets the
//! literals, and the locals the walk found moved. Exit: every local held,
//! through any number of structs, by a moved one is moved too.
//!
//! A struct bound to several literals holds what any of them does: the name
//! says nothing of which one it left with, and a name wrongly read as gone
//! leaks where one wrongly kept is released twice. Only a store written in the
//! struct's own block, of a value that reads no name of the frame's storage, empties
//! the struct of them.

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use super::MovedOutCollector;

impl MovedOutCollector<'_> {
    /// Note what `holder` holds once it is given `value`.
    pub(super) fn note_held_by(&mut self, holder: LocalId, value: &HirExpr) {
        let held = value.locals_held_by_literals();
        if !held.is_empty() {
            self.held_by.entry(holder).or_default().extend(held);
        }
    }

    /// `p = make();` as a statement of the block declaring `p`: from there on `p`
    /// holds nothing the frame named.
    ///
    /// Not when `p` has left already, since it took what it held, nor when the
    /// value reads a local naming storage, which may be what `p` held.
    pub(super) fn forget_what_a_store_replaces(&mut self, stmt: &HirExpr) {
        let HirExprKind::Assign(assign) = &stmt.kind else {
            return;
        };
        let HirLValue::Local(holder) = &assign.target else {
            return;
        };
        let runs_on_every_path = self.declared_in.get(holder) == Some(&self.open_block);
        let left_already = self.moved.contains(holder);
        if runs_on_every_path && !left_already && !assign.value.reads_a_local_naming_storage() {
            self.held_by.remove(holder);
        }
    }

    /// Move what the struct literals `value` can be hold: `value` leaves for a
    /// place that releases it.
    pub(super) fn move_what_literals_hold(&mut self, value: &HirExpr) {
        for local in value.locals_held_by_literals() {
            self.move_beyond_calls(local);
        }
    }

    /// Close the moved set over what each moved struct holds.
    ///
    /// Such a local leaves where its struct does, at a door that names the
    /// struct, so no flag can answer for it.
    pub(super) fn move_what_moved_structs_hold(&mut self) {
        let mut leaving: Vec<LocalId> = self.moved.iter().copied().collect();
        while let Some(holder) = leaving.pop() {
            for local in self.held_by.remove(&holder).into_iter().flatten() {
                self.unlisted.insert(local);
                self.moved_beyond_calls.insert(local);
                if self.moved.insert(local) {
                    leaving.push(local);
                }
            }
        }
    }
}
