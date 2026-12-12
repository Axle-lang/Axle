//! Clear the frame slots of a value where a departure flag says it leaves.
//!
//! A release behind a departure flag (`if (!flag) { release frame.x }`) is on
//! the teardown descriptor only if every path that skips it also empties the
//! slot. The flag is set right before the statement the value leaves at, so
//! that statement is where the slot is cleared: each slot the statement reads
//! of the value's copy component is read into a temporary first, then every
//! released slot the flag guards is nulled, then the statement runs on the
//! temporaries. A raise inside the statement finds the slots already clear.
//!
//! A departure the walk cannot place — the next statement reads none of the
//! value's slots whole — is reported, and the caller keeps those slots off the
//! descriptor: a leak on cancel, never a second release.
//!
//! Entry: the frame-rewritten body after [`super::release_nulling::run`], with
//! the flags [`FlagClasses`] read. Exit: every placed departure clears its
//! slots before its statement; the minted temporaries are plain locals that
//! never cross a suspension, appended to the function's locals.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming::async_departure_temp_name;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor;
use axle_hir::visitor::HirVisitMut;

use super::flag_classes::{CopyComponents, FlagClasses};
use super::frame_release::FrameSlots;
use super::release_nulling::WholeReads;
use crate::hir_passes::LocalMinter;

/// What a body's departures read: the flags and the copy components.
pub(super) struct Departures<'a> {
    pub(super) slots: FrameSlots,
    pub(super) flags: &'a FlagClasses,
    pub(super) copies: &'a CopyComponents,
}

/// What clearing the departures of a body left behind.
#[derive(Debug, Default)]
pub(super) struct PlacedDepartures {
    /// The released slots of the departures no statement could be found for.
    pub(super) unplaced: HashSet<u32>,
    /// The temporaries the slot reads were lifted into: their declaration is
    /// the departure's read, not a hand-on.
    pub(super) temps: HashSet<LocalId>,
}

impl Departures<'_> {
    /// Clear the slots at every departure of `body`.
    pub(super) fn clear_in(
        &self,
        body: &mut HirBlock,
        ids: &mut NodeIdAllocator,
        f: &mut HirFunction,
    ) -> PlacedDepartures {
        let mut hoist = DepartureHoist {
            departures: self,
            ids,
            minter: LocalMinter::for_function(f),
            placed: PlacedDepartures::default(),
        };
        hoist.visit_block(body);
        hoist.minter.commit_to(f);
        hoist.placed
    }

    /// The departure flag field `stmt` sets, when it is `frame.flag = true`.
    fn departure_set(&self, stmt: &HirStmt) -> Option<&BTreeSet<u32>> {
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            return None;
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let HirLValue::Field {
            receiver, index, ..
        } = &assign.target
        else {
            return None;
        };
        let sets = matches!(assign.value.kind, HirExprKind::BoolLiteral(true));
        if !sets || !self.slots.is_frame(receiver) {
            return None;
        }
        self.flags.guarded_by_departure(*index)
    }

    /// The fields that may hold the payload one of `released` holds.
    fn reach_of(&self, released: &BTreeSet<u32>) -> BTreeSet<u32> {
        released
            .iter()
            .flat_map(|field| self.copies.component_of(*field))
            .collect()
    }
}

/// Where a departing value leaves: the statement after the flag sets, or the
/// value of the block when the sets end it.
enum Leaving<'a> {
    Stmt(&'a mut HirStmt),
    Value(&'a mut HirExpr),
    Nowhere,
}

struct DepartureHoist<'a> {
    departures: &'a Departures<'a>,
    ids: &'a mut NodeIdAllocator,
    minter: LocalMinter,
    placed: PlacedDepartures,
}

impl NodeBuilder for DepartureHoist<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for DepartureHoist<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        visitor::walk_hir_block_mut(self, block);
        let mut out: Vec<HirStmt> = Vec::with_capacity(block.stmts.len());
        let mut released: BTreeSet<u32> = BTreeSet::new();
        for mut stmt in block.stmts.drain(..) {
            if let Some(guarded) = self.departures.departure_set(&stmt) {
                released.extend(guarded.iter().copied());
                out.push(stmt);
                continue;
            }
            if !released.is_empty() {
                let span = stmt.span;
                let leaving = Leaving::Stmt(&mut stmt);
                out.extend(self.clear(&mem::take(&mut released), leaving, span));
            }
            out.push(stmt);
        }
        if !released.is_empty() {
            let span = block.span;
            let leaving = match block.result.as_deref_mut() {
                Some(value) => Leaving::Value(value),
                None => Leaving::Nowhere,
            };
            out.extend(self.clear(&released, leaving, span));
        }
        block.stmts = out;
    }
}

impl DepartureHoist<'_> {
    /// The statements that clear `released` before `leaving` runs: one
    /// temporary per slot of the value it reads, then the nulls. Nothing when
    /// `leaving` reads none of the value's slots whole; the slots are then
    /// reported unplaced.
    fn clear(
        &mut self,
        released: &BTreeSet<u32>,
        leaving: Leaving<'_>,
        span: Span,
    ) -> Vec<HirStmt> {
        let reach = self.departures.reach_of(released);
        let slots = self.departures.slots;
        let read = match &leaving {
            Leaving::Stmt(stmt) => {
                let mut read = WholeReads::of_stmt(stmt, slots, &HashSet::new());
                read.extend(slots.released_slot(stmt).map(|slot| slot.field()));
                read
            }
            Leaving::Value(value) => WholeReads::of_expr(value, slots, &HashSet::new()),
            Leaving::Nowhere => HashSet::new(),
        };
        let placed = read.iter().any(|field| reach.contains(field));
        if !placed {
            self.placed.unplaced.extend(released.iter().copied());
            return Vec::new();
        }
        let mut reads = SlotReads {
            reach: &reach,
            slots,
            temps: HashMap::new(),
            hoist: self,
        };
        match leaving {
            Leaving::Stmt(stmt) => reads.visit_stmt(stmt),
            Leaving::Value(value) => reads.visit_expr(value),
            Leaving::Nowhere => {}
        }
        let mut temps: Vec<(u32, Hoisted)> = reads.temps.into_iter().collect();
        temps.sort_by_key(|(field, _)| *field);
        let mut out: Vec<HirStmt> = temps
            .into_iter()
            .map(|(_, hoisted)| {
                self.placed.temps.insert(hoisted.local);
                hoisted.declaration()
            })
            .collect();
        out.extend(
            released
                .iter()
                .map(|field| slots.null_store(self, *field, span)),
        );
        out
    }
}

/// A slot read lifted into a temporary.
struct Hoisted {
    local: LocalId,
    read: HirExpr,
}

impl Hoisted {
    /// `let __dep_N = frame.field;`
    fn declaration(self) -> HirStmt {
        let span = self.read.span;
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: self.local,
                name: async_departure_temp_name(self.local.0),
                ty: self.read.ty.clone(),
                init: Some(self.read),
                mutability: Mutability::Mutable,
            }),
            span,
        )
    }
}

/// Replaces every read of a slot in `reach` with its temporary.
struct SlotReads<'h, 'a> {
    reach: &'h BTreeSet<u32>,
    slots: FrameSlots,
    temps: HashMap<u32, Hoisted>,
    hoist: &'h mut DepartureHoist<'a>,
}

impl HirVisitMut for SlotReads<'_, '_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let Some(field) = self.slots.field_of(expr).filter(|f| self.reach.contains(f)) else {
            visitor::walk_hir_expr_mut(self, expr);
            return;
        };
        let span = expr.span;
        let ty = expr.ty.clone();
        let local = match self.temps.get(&field) {
            Some(hoisted) => hoisted.local,
            None => {
                let local =
                    self.hoist
                        .minter
                        .fresh(|id| async_departure_temp_name(id.0), ty.clone(), span);
                self.temps.insert(
                    field,
                    Hoisted {
                        local,
                        read: expr.clone(),
                    },
                );
                local
            }
        };
        *expr = self.hoist.build_expr(span, ty, HirExprKind::Local(local));
    }
}

#[cfg(test)]
mod tests {
    use crate::tests;

    const NODE: &str = "class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
fn eat(own n : Node) : i32 { return n.v; }
";

    /// How many frame fields the teardown of `function` releases.
    fn frame_drops(source: &str, function: &str) -> usize {
        let program =
            tests::analyze_code(&format!("{NODE}{source}")).expect("the fixture compiles");
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        f.async_frame_drops.len()
    }

    /// A value moved on one path before the suspension is still the frame's on
    /// the other: its slot is cleared where it leaves, so the teardown files it.
    #[test]
    fn test_departure_hoist_a_value_moved_on_one_path_stays_on_the_descriptor() {
        let source = "async fn moved(c : i32, naps : i64) : i32 {
    let a = new Node(c);
    if (c > 5) {
        eat(own a);
    }
    await Async::sleep(naps);
    return c;
}
";
        assert_eq!(frame_drops(source, "moved"), 1);
    }

    /// The same through a copy: the move reads the copy, the clearing empties
    /// the slot the release frees.
    #[test]
    fn test_departure_hoist_a_copy_moved_on_one_path_keeps_the_source_on_the_descriptor() {
        let source = "async fn copied(c : i32, naps : i64) : i32 {
    let a = new Node(c);
    let b = a;
    await Async::sleep(naps);
    if (c > 5) {
        return eat(own b);
    }
    return a.v;
}
";
        assert_eq!(frame_drops(source, "copied"), 1);
    }

    /// A member of a copied value stored into after the suspension parts from
    /// the value at its declaration: the shared value's release sits in one
    /// slot from there on, so the teardown files it.
    #[test]
    fn test_departure_hoist_a_value_its_member_parts_from_after_the_wait_stays_on_the_descriptor() {
        let source = "async fn stored_after(c : i32, naps : i64) : i32 {
    var a = new Node(c);
    let b = a;
    await Async::sleep(naps);
    a = new Node(2);
    if (c > 5) {
        return a.v + eat(own b);
    }
    return a.v;
}
";
        assert_eq!(frame_drops(source, "stored_after"), 1);
    }

    /// The same with the store under a branch: the member's own values sit in
    /// slots its own flag guards, which leave the shared value's slot the one
    /// entry of the payload.
    #[test]
    fn test_departure_hoist_a_value_its_member_parts_from_in_a_branch_stays_on_the_descriptor() {
        let source = "async fn stored_on_branch(c : i32, naps : i64) : i32 {
    var a = new Node(c);
    let b = a;
    await Async::sleep(naps);
    if (c > 0) {
        a = new Node(2);
    }
    if (c > 5) {
        return a.v + eat(own b);
    }
    return a.v;
}
";
        assert_eq!(frame_drops(source, "stored_on_branch"), 1);
    }
}
