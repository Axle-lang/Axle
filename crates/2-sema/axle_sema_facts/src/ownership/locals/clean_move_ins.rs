//! The locals of a body that are clean single-owner move-in temps: the value
//! each holds is allocated once, taken over by exactly one slot, and named
//! nowhere once that slot owns it.
//!
//! Pipeline role: the proof the element and field reclaim of `drop_insertion`,
//! the object-sharing verdict and the owned-array producers read to treat a
//! `let t = new C(); slot = t;` as a transfer of sole ownership rather than a
//! second holder.
//!
//! Entry: a function body and the retention facts. Exit: the set of local ids
//! that qualify ([`clean_move_in_locals`]), or the same set for every body of a
//! program ([`CleanMoveIns`]).
//!
//! # Per execution, not per mention
//!
//! A move is counted **per execution**. A move written once but under a loop
//! its temp is defined outside of runs once per iteration, and every run parks
//! the same value in a new slot, so the slots share it. The same holds for a
//! move inside a closure or an `async` block, which runs as often as it is
//! called. And a read of the temp after the move names storage the slot's owner
//! may already have released.
//!
//! # Which way it errs
//!
//! Towards **not clean**: the refused temp keeps its own scope-exit release or
//! leaks, and never frees a value a slot also frees.

use std::collections::{HashMap, HashSet};
use std::ptr;

use axle_hir_core::ids::{FunctionId, LocalId};

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};

use crate::ownership::reclaim::{ctor_alloc_args, is_fresh_owned_alloc};
use crate::ownership::retention::OwnershipFacts;

/// Locals that are clean single-owner move-in temps: a single fresh
/// allocation definition, never reassigned, and read only as call arguments
/// or moved (once per execution) into a field / index / deref, with no read
/// after that move. Anything else — a `let a = b` alias, a return, an
/// aggregate operand, an `own`-arg move-out — disqualifies the local (it is
/// not the sole owner of its value).
pub fn clean_move_in_locals(f: &HirFunction, ownership: &OwnershipFacts) -> HashSet<u32> {
    let mut c = CleanCollect {
        ownership,
        def_alloc: HashMap::new(),
        def_depth: HashMap::new(),
        repeats_open: 0,
        multi_def: HashSet::new(),
        bad: HashSet::new(),
        moved_in: HashMap::new(),
        moved_seen: HashSet::new(),
        stored_payloads: HashSet::new(),
    };
    walk_hir_function(&mut c, f);
    c.def_alloc
        .iter()
        .filter(|(id, is_alloc)| {
            **is_alloc
                && !c.multi_def.contains(id)
                && !c.bad.contains(id)
                && c.moved_in.get(id).copied().unwrap_or(0) <= 1
        })
        .map(|(id, _)| *id)
        .collect()
}

/// [`clean_move_in_locals`] of every body of a program, found in one pass.
///
/// Several program-wide proofs ask the same question of every body. Each reads
/// this table, so the bodies are walked for it once.
pub struct CleanMoveIns {
    by_function: HashMap<FunctionId, HashSet<u32>>,
    /// What a function the table never saw answers: no clean temp, the side
    /// that refuses a move-in and leaks, never the one that frees twice.
    unknown: HashSet<u32>,
}

impl CleanMoveIns {
    /// The clean temps of every function of `program`.
    pub fn of(program: &HirProgram, ownership: &OwnershipFacts) -> Self {
        CleanMoveIns {
            by_function: program
                .functions
                .iter()
                .map(|f| (f.id, clean_move_in_locals(f, ownership)))
                .collect(),
            unknown: HashSet::new(),
        }
    }

    /// The clean temps of `f`.
    pub fn in_body(&self, f: &HirFunction) -> &HashSet<u32> {
        self.by_function.get(&f.id).unwrap_or(&self.unknown)
    }
}

/// The payload operands of `value` when it is, past any cast, an enum
/// constructor; empty otherwise.
fn enum_payload(value: &HirExpr) -> &[HirExpr] {
    if let HirExprKind::EnumCtor { payload, .. } = &value.peel_casts().kind {
        return payload;
    }
    &[]
}

/// Per-local bookkeeping for [`clean_move_in_locals`].
struct CleanCollect<'a> {
    ownership: &'a OwnershipFacts,
    /// `local -> its (single) definition is a fresh alloc`.
    def_alloc: HashMap<u32, bool>,
    /// How many repeating scopes (loops, closures, `async` blocks) enclosed each
    /// local's first definition.
    def_depth: HashMap<u32, u32>,
    /// How many repeating scopes enclose the node being visited.
    repeats_open: u32,
    /// Locals with more than one definition (a reassignment).
    multi_def: HashSet<u32>,
    /// Locals in a disqualifying (aliasing / escaping) position, including a
    /// read after the move.
    bad: HashSet<u32>,
    /// Count of moves into a container slot (a second move shares the value).
    moved_in: HashMap<u32, u32>,
    /// Locals whose value a slot has already taken, in visiting order.
    moved_seen: HashSet<u32>,
    /// The payload operands of an enum constructor stored straight into a slot:
    /// the enum is built in the slot's own store, so each operand is moved
    /// there and not aliased by the constructor.
    ///
    /// Keyed by address, not by node id: a fixture or a synthesised node may
    /// share an id, and the walk holds one shared borrow of the body for its
    /// whole run, so no operand moves while it is filed.
    stored_payloads: HashSet<*const HirExpr>,
}

impl CleanCollect<'_> {
    fn note_def(&mut self, local: u32, init: Option<&HirExpr>) {
        if self.def_alloc.contains_key(&local) {
            self.multi_def.insert(local);
        } else {
            self.def_depth.insert(local, self.repeats_open);
        }
        self.def_alloc
            .insert(local, init.is_some_and(is_fresh_owned_alloc));
    }

    /// A bare read of a local in a position that aliases the value or hands it
    /// on: that local is not its value's sole owner.
    fn disqualify_read(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(LocalId(id)) = expr.kind {
            self.bad.insert(id);
        }
    }

    /// Record that `local`'s value is parked in a slot, here.
    ///
    /// A move under a repeating scope its definition is outside of runs once
    /// per run of that scope: more than one move, whatever the text says. A
    /// local with no recorded definition is not a temp this body made.
    fn record_move(&mut self, local: u32) {
        *self.moved_in.entry(local).or_insert(0) += 1;
        self.moved_seen.insert(local);
        let defined_at = self.def_depth.get(&local).copied();
        if defined_at.is_some_and(|depth| self.repeats_open > depth) {
            self.bad.insert(local);
        }
    }

    /// The locals an enum constructor in `value` takes over, when `value` is
    /// that constructor: the owner of the slot it is stored into is then their
    /// only holder.
    fn stored_payload_locals(&self, value: &HirExpr) -> Vec<u32> {
        enum_payload(value)
            .iter()
            .filter(|operand| self.stored_payloads.contains(&ptr::from_ref(*operand)))
            .filter_map(HirExpr::peel_to_local)
            .map(|local| local.0)
            .collect()
    }

    /// File the payload operands of the enum constructor `a` stores into a
    /// slot, before they are visited as the operands of a constructor.
    fn file_stored_payloads(&mut self, a: &HirAssignExpr) {
        let operands = enum_payload(&a.value).iter().map(ptr::from_ref);
        self.stored_payloads.extend(operands);
    }

    /// The moves `expr` itself performs, recorded once its operands have been
    /// visited so that the operand which *is* the moved value is not read as a
    /// use after the move.
    fn record_moves_of(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // Move into a container slot — allowed once per execution.
            HirExprKind::Assign(a)
                if matches!(
                    a.target,
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
                ) =>
            {
                if let HirExprKind::Local(LocalId(id)) = a.value.kind {
                    self.record_move(id);
                }
                for local in self.stored_payload_locals(&a.value) {
                    self.record_move(local);
                }
            }
            // A heap literal parks each element in its buffer, which then owns
            // it: a move into a container slot, so a second one is a shared owner.
            HirExprKind::HeapArrayInit { elements, .. } => {
                for local in elements.iter().filter_map(HirExpr::peel_to_local) {
                    self.record_move(local.0);
                }
            }
            _ => {}
        }
    }
}

impl HirVisit for CleanCollect<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = &block.result {
            self.disqualify_read(tail);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.note_def(decl.local.0, decl.init.as_ref());
                // `let a = b` — a aliases b's buffer.
                if let Some(init) = &decl.init {
                    self.disqualify_read(init);
                }
            }
            HirStmtKind::Return(Some(e)) => self.disqualify_read(e),
            _ => {}
        }
        let repeats = u32::from(stmt.kind.as_loop().is_some());
        self.repeats_open += repeats;
        walk_hir_stmt(self, stmt);
        self.repeats_open -= repeats;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // A reassignment `b = …` gives b a second definition.
        if let Some(LocalId(id)) = expr.written_local() {
            self.multi_def.insert(id);
        }
        // Any other reading of a temp a slot already took names storage the
        // slot's owner may have released.
        if let HirExprKind::Local(LocalId(id)) = expr.kind {
            if self.moved_seen.contains(&id) {
                self.bad.insert(id);
            }
        }
        match &expr.kind {
            // A store into a slot is a move, recorded after its value is visited.
            HirExprKind::Assign(a) => match &a.target {
                HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => {
                    self.file_stored_payloads(a);
                }

                // `a = b` between locals/params — a competing alias.
                HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {
                    self.disqualify_read(&a.value);
                }
            },
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    // Any party holding the argument moves it out of the clean
                    // set: the callee, a coroutine frame or an owned container.
                    // Naming a party the callee alone would miss only adds
                    // moves, which costs a reclaim and never a release of
                    // storage something still holds.
                    if self.ownership.holders_of(&call.target, i).any() {
                        self.disqualify_read(arg);
                    }
                }
            }
            HirExprKind::StructInit(init) => {
                for fld in &init.fields {
                    self.disqualify_read(&fld.value);
                }
            }
            HirExprKind::ArrayInit(elems) => {
                for el in elems {
                    self.disqualify_read(el);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => self.disqualify_read(value),
            HirExprKind::EnumCtor { payload, .. } => {
                for p in payload {
                    if !self.stored_payloads.contains(&ptr::from_ref(p)) {
                        self.disqualify_read(p);
                    }
                }
            }
            _ => {}
        }

        // A candidate moved into a constructor (`new C(s)`) is retained by
        // the new object — an aliasing position the aggregate arms mirror.
        if let Some(args) = ctor_alloc_args(expr) {
            for a in args {
                self.disqualify_read(a);
            }
        }
        let repeats = u32::from(matches!(
            expr.kind,
            HirExprKind::Closure(_) | HirExprKind::AsyncBlock(_)
        ));
        self.repeats_open += repeats;
        walk_hir_expr(self, expr);
        self.repeats_open -= repeats;
        self.record_moves_of(expr);
    }
}

#[cfg(test)]
#[path = "clean_move_ins_tests.rs"]
mod tests;
