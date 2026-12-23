//! Which frame fields a drop flag guards the release of, and which fields one
//! payload may sit in at once.
//!
//! Read by [`super::departure_hoist`], which clears a departing value's slots,
//! and by [`super::release_nulling::handed_on_fields`], which keeps off the
//! teardown descriptor a slot no clearing covers.
//!
//! Entry: the frame-rewritten body after [`super::release_nulling::run`], every
//! flagged release still behind the `if (!flag) { release }` guard
//! `drop_insertion` wrote, and the flag locals carrying the
//! [`LocalRole`] `drop_insertion` stamped. Exit: facts only; nothing is
//! rewritten.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::UnaryOp;
use axle_hir_core::verdict::LocalRole;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirLocal;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

use axle_sema_facts::cfg::unwind;

use super::frame_release::FrameSlots;

/// The kind of drop flag a frame field holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlagKind {
    /// Every set marks the value leaving at the next statement.
    Departure,
    /// Some set says a name holds a value it does not own, or runs ahead of
    /// the departure.
    Other,
}

/// The guard a release runs under: the innermost drop flag, or none.
type Guard = Option<u32>;

/// The drop flags of one frame and the released fields each guards.
#[derive(Debug, Default)]
pub(super) struct FlagClasses {
    /// For each departure flag's field, the released fields its guards cover.
    departures: HashMap<u32, BTreeSet<u32>>,
    /// The released fields no clearing covers: some other flag guards them (a
    /// set of it does not mark the value leaving), or a departure flag that
    /// guards several slots does.
    foreign_guarded: HashSet<u32>,
    /// The guards each released field is released under, one per release site.
    guards: HashMap<u32, HashSet<Guard>>,
}

impl FlagClasses {
    /// Read the flags of the frame whose locals land at `fields` off `body`.
    pub(super) fn of(
        body: &HirBlock,
        slots: FrameSlots,
        locals: &[HirLocal],
        fields: &HashMap<LocalId, u32>,
    ) -> Self {
        let flags = locals
            .iter()
            .filter_map(|local| {
                let kind = match local.role {
                    LocalRole::DepartureFlag => FlagKind::Departure,
                    LocalRole::DropFlag => FlagKind::Other,
                    LocalRole::Binding
                    | LocalRole::FieldReleaseCopy
                    | LocalRole::ArrayWalkIndex
                    | LocalRole::TransferredParam => return None,
                };
                fields.get(&local.id).map(|field| (*field, kind))
            })
            .collect();
        let mut walk = GuardWalk {
            slots,
            flags,
            enclosing: Vec::new(),
            classes: Self::default(),
        };
        walk.visit_block(body);
        walk.classes.settle_shared_flags();
        walk.classes
    }

    /// A departure flag guarding releases of several slots guards one value
    /// that moved between them (a split store snapshots it, an unwind edge
    /// before the snapshot names the old slot): which slot holds it at the
    /// departure is not known here, so none is cleared and all stay off.
    fn settle_shared_flags(&mut self) {
        let shared: Vec<u32> = self
            .departures
            .iter()
            .filter(|(_, released)| released.len() > 1)
            .map(|(flag, _)| *flag)
            .collect();
        for flag in shared {
            if let Some(released) = self.departures.remove(&flag) {
                self.foreign_guarded.extend(released);
            }
        }
    }

    /// The released fields the departure flag in `field` guards, or `None` when
    /// `field` holds no departure flag.
    pub(super) fn guarded_by_departure(&self, field: u32) -> Option<&BTreeSet<u32>> {
        self.departures.get(&field)
    }

    /// The released fields no departure clears.
    pub(super) fn foreign_guarded(&self) -> &HashSet<u32> {
        &self.foreign_guarded
    }

    /// `true` when the body releases `field` somewhere.
    pub(super) fn is_released(&self, field: u32) -> bool {
        self.guards.contains_key(&field)
    }

    /// `true` when two distinct released fields of `component` are released
    /// under one guard, one of them a field that can be an entry: one value
    /// with two slots, one of them on the descriptor.
    ///
    /// A flag belongs to one value at a time, so releases under two distinct
    /// flags free two values; two unguarded releases, or two under one flag,
    /// may free the same one. A pair with one admissible member counts: the
    /// teardown would free that member's slot while the body may have released
    /// the payload through the other. A pair of two foreign-guarded fields
    /// ([`Self::foreign_guarded`]) does not: neither reaches the descriptor,
    /// and the flag guarding both belongs to their value, not to the value an
    /// admissible member is released under another flag for.
    pub(super) fn share_a_guard_among_entries(&self, component: &BTreeSet<u32>) -> bool {
        self.pairs_sharing_a_guard(component)
            .into_iter()
            .any(|(first, second)| {
                !self.foreign_guarded.contains(&first) || !self.foreign_guarded.contains(&second)
            })
    }

    /// Each pair of distinct released fields of `component` released under
    /// one guard.
    fn pairs_sharing_a_guard(&self, component: &BTreeSet<u32>) -> Vec<(u32, u32)> {
        let released: Vec<(u32, &HashSet<Guard>)> = component
            .iter()
            .filter_map(|field| self.guards.get(field).map(|guards| (*field, guards)))
            .collect();
        released
            .iter()
            .enumerate()
            .flat_map(|(index, (field, guards))| {
                released[index + 1..]
                    .iter()
                    .filter(|(_, other)| !guards.is_disjoint(other))
                    .map(|(other, _)| (*field, *other))
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}

struct GuardWalk {
    slots: FrameSlots,
    flags: HashMap<u32, FlagKind>,
    /// The flag fields of the guards around the current statement, outermost
    /// first.
    enclosing: Vec<u32>,
    classes: FlagClasses,
}

impl GuardWalk {
    /// The flag field `stmt` guards its block behind: `if (!flag) { … }`.
    fn guard_of(&self, stmt: &HirStmt) -> Option<u32> {
        let HirStmtKind::If(guard) = &stmt.kind else {
            return None;
        };
        if guard.else_arm.is_some() {
            return None;
        }
        let HirExprKind::Unary(not) = &guard.condition.kind else {
            return None;
        };
        if not.op != UnaryOp::LogicalNot {
            return None;
        }
        self.slots
            .field_of(&not.operand)
            .filter(|field| self.flags.contains_key(field))
    }

    fn record_release(&mut self, field: u32) {
        let innermost = self.enclosing.last().copied();
        self.classes
            .guards
            .entry(field)
            .or_default()
            .insert(innermost);
        for flag in &self.enclosing {
            match self.flags.get(flag) {
                Some(FlagKind::Departure) => {
                    self.classes
                        .departures
                        .entry(*flag)
                        .or_default()
                        .insert(field);
                }
                Some(FlagKind::Other) | None => {
                    self.classes.foreign_guarded.insert(field);
                }
            }
        }
    }
}

impl HirVisit for GuardWalk {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(slot) = self.slots.released_slot(stmt) {
            self.record_release(slot.field());
        }
        match self.guard_of(stmt) {
            Some(flag) => {
                self.enclosing.push(flag);
                visitor::walk_hir_stmt(self, stmt);
                self.enclosing.pop();
            }
            None => visitor::walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(cleanups) = unwind::node_unwind_cleanups(expr) {
            for stmt in cleanups {
                self.visit_stmt(stmt);
            }
        }
        visitor::walk_hir_expr(self, expr);
    }
}

/// The frame fields one payload may sit in at once: the fields a store of one
/// frame field into another (`frame.q = frame.p`) links, closed over chains.
///
/// Flow-insensitive: two fields linked anywhere in the body are one component,
/// which errs towards treating more slots as holding the payload.
#[derive(Debug, Default)]
pub(super) struct CopyComponents {
    component: HashMap<u32, usize>,
    members: Vec<BTreeSet<u32>>,
}

impl CopyComponents {
    pub(super) fn of(body: &HirBlock, slots: FrameSlots) -> Self {
        let mut walk = CopyWalk {
            slots,
            components: Self::default(),
        };
        walk.visit_block(body);
        walk.components
    }

    /// The fields that may hold the payload `field` holds, `field` included.
    pub(super) fn component_of(&self, field: u32) -> BTreeSet<u32> {
        match self.component.get(&field) {
            Some(index) => self.members[*index].clone(),
            None => BTreeSet::from([field]),
        }
    }

    /// Every component of two fields or more.
    pub(super) fn linked(&self) -> impl Iterator<Item = &BTreeSet<u32>> {
        self.members.iter().filter(|members| members.len() > 1)
    }

    fn link(&mut self, source: u32, target: u32) {
        let source_index = self.component.get(&source).copied();
        let target_index = self.component.get(&target).copied();
        match (source_index, target_index) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => {
                let moved = mem::take(&mut self.members[b]);
                for field in &moved {
                    self.component.insert(*field, a);
                }
                self.members[a].extend(moved);
            }
            (Some(a), None) => self.join(target, a),
            (None, Some(b)) => self.join(source, b),
            (None, None) => {
                let index = self.members.len();
                self.members.push(BTreeSet::new());
                self.join(source, index);
                self.join(target, index);
            }
        }
    }

    fn join(&mut self, field: u32, index: usize) {
        self.component.insert(field, index);
        self.members[index].insert(field);
    }
}

/// `frame.target = frame.source`: after it, both slots hold one payload.
#[derive(Clone, Copy)]
pub(super) struct FieldCopy {
    pub(super) source: u32,
    pub(super) target: u32,
}

impl FieldCopy {
    /// The copy `expr` performs, when it stores one frame field into another.
    pub(super) fn of(expr: &HirExpr, slots: FrameSlots) -> Option<Self> {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let HirLValue::Field {
            receiver, index, ..
        } = &assign.target
        else {
            return None;
        };
        if !slots.is_frame(receiver) {
            return None;
        }
        let source = slots.field_of(&assign.value)?;
        Some(Self {
            source,
            target: *index,
        })
    }
}

struct CopyWalk {
    slots: FrameSlots,
    components: CopyComponents,
}

impl HirVisit for CopyWalk {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(copy) = FieldCopy::of(expr, self.slots) {
            self.components.link(copy.source, copy.target);
        }
        if let Some(cleanups) = unwind::node_unwind_cleanups(expr) {
            for stmt in cleanups {
                self.visit_stmt(stmt);
            }
        }
        visitor::walk_hir_expr(self, expr);
    }
}
