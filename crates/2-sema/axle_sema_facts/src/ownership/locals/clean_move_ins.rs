//! The locals of a body that are clean single-owner move-in temps: the value
//! each holds is new when the temp is given it, taken over by exactly one slot,
//! and named nowhere once that slot owns it.
//!
//! Pipeline role: the proof the element and field reclaim of `drop_insertion`,
//! the object-sharing verdict and the owned-array producers read to treat a
//! `let t = new C(); slot = t;` as a transfer of sole ownership rather than a
//! second holder.
//!
//! Entry: a function body, the retention facts, and what the reader knows of a
//! value ([`Premises`]). Exit: the set of local ids that qualify
//! ([`clean_move_in_locals`]), or the same set for every body of a program
//! ([`CleanMoveIns`]).
//!
//! # New is asked of the one walk
//!
//! `let t = make();` holds a value nothing else names, as `let t = new C();` does,
//! when `make` hands its result over. The body alone does not say so: the reader
//! brings the verdict, and one that knows no callee refuses the temp.
//!
//! ```text
//!  let it = make();        clean: `make` gives its object up
//!  self.items[i] = it;     the slot is the only holder
//!
//!  let it = first(row);    not clean: `row` still holds what `first` answers
//! ```
//!
//! # Per execution, not per mention
//!
//! A move is counted **per execution**. A move written once but under a loop
//! its temp is defined outside of runs once per iteration, and every run parks
//! the same value in a new slot, so the slots share it. The same holds for a
//! move inside a closure, which runs as often as it is
//! called. And a read of the temp after the move names storage the slot's owner
//! may already have released.
//!
//! # A choice gives away every name it may yield
//!
//! ```text
//!  while (more) { h.f = c ? t : new C(); }
//!                           └─ a move of `t`, on each turn: not clean
//! ```
//!
//! # Which way it errs
//!
//! Towards **not clean**: the refused temp keeps its own scope-exit release or
//! leaks, and never frees a value a slot also frees.

use std::collections::{HashMap, HashSet};
use std::ptr;

use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::verdict::LocalRole;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};

use crate::ownership::provenance::Premises;
use crate::ownership::retention::OwnershipFacts;

/// Locals that are clean single-owner move-in temps: a single definition by a
/// value `known` says is new, never reassigned, and read only as call arguments
/// or moved (once per execution) into a field / index / deref, with no read
/// after that move. Anything else — a `let a = b` alias, a return, an
/// aggregate operand, an `own`-arg move-out — disqualifies the local (it is
/// not the sole owner of its value).
pub fn clean_move_in_locals(
    f: &HirFunction,
    ownership: &OwnershipFacts,
    known: &impl Premises,
) -> HashSet<LocalId> {
    let mut c = CleanCollect {
        ownership,
        known,
        transferred: f.locals_stamped(|local| local.role == LocalRole::TransferredParam),
        given_new: HashMap::new(),
        def_depth: HashMap::new(),
        repeats_open: 0,
        multi_def: HashSet::new(),
        bad: HashSet::new(),
        moved_in: HashMap::new(),
        moved_seen: HashSet::new(),
        stored_payloads: HashSet::new(),
    };
    walk_hir_function(&mut c, f);
    c.given_new
        .iter()
        .filter(|(id, is_new)| {
            **is_new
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
    by_function: HashMap<FunctionId, HashSet<LocalId>>,
    /// What a function the table never saw answers: no clean temp, the side
    /// that refuses a move-in and leaks, never the one that frees twice.
    unknown: HashSet<LocalId>,
}

impl CleanMoveIns {
    /// The clean temps of every function of `program`.
    pub fn of(program: &HirProgram, ownership: &OwnershipFacts, known: &impl Premises) -> Self {
        CleanMoveIns {
            by_function: program
                .functions
                .iter()
                .map(|f| (f.id, clean_move_in_locals(f, ownership, known)))
                .collect(),
            unknown: HashSet::new(),
        }
    }

    /// The clean temps of `f`.
    pub fn in_body(&self, f: &HirFunction) -> &HashSet<LocalId> {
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
struct CleanCollect<'a, Known> {
    ownership: &'a OwnershipFacts,
    /// What the reader knows of the values the temps are given.
    known: &'a Known,
    /// The names an `own` parameter was bound to, for the paths that keep it: the
    /// caller gave the value up, so it is as new to the body as one made here.
    transferred: HashSet<LocalId>,
    /// `local -> its (single) definition gives it a value nothing else names`.
    given_new: HashMap<LocalId, bool>,
    /// How many repeating scopes (loops, closures) enclosed each
    /// local's first definition.
    def_depth: HashMap<LocalId, u32>,
    /// How many repeating scopes enclose the node being visited.
    repeats_open: u32,
    /// Locals with more than one definition (a reassignment).
    multi_def: HashSet<LocalId>,
    /// Locals in a disqualifying (aliasing / escaping) position, including a
    /// read after the move.
    bad: HashSet<LocalId>,
    /// Count of moves into a container slot (a second move shares the value).
    moved_in: HashMap<LocalId, u32>,
    /// Locals whose value a slot has already taken, in visiting order.
    moved_seen: HashSet<LocalId>,
    /// The payload operands of an enum constructor stored straight into a slot:
    /// the enum is built in the slot's own store, so each operand is moved
    /// there and not aliased by the constructor.
    ///
    /// Keyed by address, not by node id: a fixture or a synthesised node may
    /// share an id, and the walk holds one shared borrow of the body for its
    /// whole run, so no operand moves while it is filed.
    stored_payloads: HashSet<*const HirExpr>,
}

impl<Known: Premises> CleanCollect<'_, Known> {
    fn note_def(&mut self, local: LocalId, init: Option<&HirExpr>) {
        if self.given_new.contains_key(&local) {
            self.multi_def.insert(local);
        } else {
            self.def_depth.insert(local, self.repeats_open);
        }
        let is_new = self.transferred.contains(&local)
            || init.is_some_and(|init| self.known.provenance_of(init).owes_a_release());
        self.given_new.insert(local, is_new);
    }

    /// `value` stands where it is aliased or handed on: no local it may be is
    /// its value's sole owner.
    fn disqualify_read(&mut self, value: &HirExpr) {
        self.bad.extend(value.local_leaves());
    }

    /// `value` is parked in a slot, here, and with it whichever local it is.
    fn record_moves_in(&mut self, value: &HirExpr) {
        for local in value.local_leaves() {
            self.record_move(local);
        }
    }

    /// Record that `local`'s value is parked in a slot, here.
    ///
    /// A move under a repeating scope its definition is outside of runs once
    /// per run of that scope: more than one move, whatever the text says. A
    /// local with no recorded definition is not a temp this body made.
    fn record_move(&mut self, local: LocalId) {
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
    fn stored_payload_locals(&self, value: &HirExpr) -> Vec<LocalId> {
        enum_payload(value)
            .iter()
            .filter(|operand| self.stored_payloads.contains(&ptr::from_ref(*operand)))
            .flat_map(HirExpr::local_leaves)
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
                self.record_moves_in(&a.value);
                for local in self.stored_payload_locals(&a.value) {
                    self.record_move(local);
                }
            }
            // A heap literal parks each element in its buffer, which then owns
            // it: a move into a container slot, so a second one is a shared owner.
            HirExprKind::HeapArrayInit { elements, .. } => {
                for element in elements {
                    self.record_moves_in(element);
                }
            }
            _ => {}
        }
    }
}

impl<Known: Premises> HirVisit for CleanCollect<'_, Known> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = &block.result {
            self.disqualify_read(tail);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.note_def(decl.local, decl.init.as_ref());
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
        if let Some(id) = expr.written_local() {
            self.multi_def.insert(id);
        }
        // Any other reading of a temp a slot already took names storage the
        // slot's owner may have released.
        if let HirExprKind::Local(id) = expr.kind {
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
        if let Some(args) = expr.allocation_args() {
            for a in args {
                self.disqualify_read(a);
            }
        }
        let repeats = u32::from(matches!(expr.kind, HirExprKind::Closure(_)));
        self.repeats_open += repeats;
        walk_hir_expr(self, expr);
        self.repeats_open -= repeats;
        self.record_moves_of(expr);
    }
}

#[cfg(test)]
#[path = "clean_move_ins_program_tests.rs"]
mod program_tests;
#[cfg(test)]
#[path = "clean_move_ins_tests.rs"]
mod tests;
