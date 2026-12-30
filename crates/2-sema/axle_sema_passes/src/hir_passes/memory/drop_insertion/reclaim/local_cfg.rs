//! HIR-body → control-flow-graph bridge for the flow-sensitive local
//! reclaim (`reclaim::local_flow`).
//!
//! Lowers a function body to a predecessor graph (`preds[node]` = the nodes
//! whose out-state flows into `node`) plus a per-node [`NodeEffect`] — which
//! candidate locals it defines fresh (`Unique`) or aliases out (`Aliased`),
//! and whether it is a `s = <fresh>` reclaim-candidate store. Each leaf
//! statement and each branch or loop test is one node; nested blocks recurse,
//! `if` and a `match` nothing reads wire their arms to a merge, a loop adds a
//! body→header back edge, and
//! `break` / `continue` jump to the loop's exit and header.
//!
//! Conservative by construction: the builder models linear code, `if`, `match`,
//! the four loop forms, `break` / `continue`, bulk array statements and nested
//! blocks. `try` / `catch`, `synchronized`, `defer`, a cleanup statement, a
//! `for` update that touches a candidate, or a candidate local inside
//! intra-expression control flow (ternary / `??` / value-position block /
//! short-circuit — where a shallow leaf scan could not be exact) returns
//! `None`, and the caller falls back to the flow-insensitive floor.
//!
//! The wiring is [`axle_sema_facts::cfg::descent`]; this module supplies the
//! per-node effect and the refusal set. What it refuses is narrower than what
//! the descent can wire, deliberately — see [`build_cfg`].

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_pattern, HirVisit};

use axle_sema_facts::cfg::descent::{descend, Descend, Part};
use axle_sema_facts::ownership::provenance::{NoPremises, Premises};
use axle_sema_kernel::graph::build::BuiltCfg;

use super::flow_escapes::{CandidateUnderAChoice, EscapeWalk};
use crate::hir_passes::memory::drop_insertion::bindings::null_start::NullStarts;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// The values and stores that leave a slot uniquely owned although they are not
/// an allocation expression: a call whose callee hands its result over, and an
/// `x = c` that is the last word on a block-local `c`.
#[derive(Default)]
pub(super) struct HandOvers {
    /// The bindings whose declaration holds a null that is theirs to release.
    pub(super) null_starts: NullStarts,
    /// The ids of the owning calls, as an initialiser or a stored value.
    pub(super) fresh_values: HashSet<HirNodeId>,
    /// The ids of the stores that move a block-local's value into their target.
    pub(super) transfers: HashSet<HirNodeId>,
}

impl HandOvers {
    /// `true` when `value` leaves the slot it lands in the sole owner.
    fn is_fresh(&self, value: &HirExpr) -> bool {
        NoPremises.provenance_of(value).made_here() || self.fresh_values.contains(&value.id)
    }

    /// `true` when the declaration leaves its binding the sole owner of what it
    /// holds, a null included: displacing that null releases nothing.
    fn starts_owned(&self, decl: &HirVariableDecl) -> bool {
        self.null_starts.contains(decl.local)
            || decl.init.as_ref().is_some_and(|init| self.is_fresh(init))
    }
}

/// What a CFG node does to the slot lattice, plus whether it is a
/// reclaim-candidate store.
#[derive(Default)]
pub(super) struct NodeEffect {
    /// Candidate indices set to `Unique` (a fresh-allocation definition).
    pub(super) defs: Vec<usize>,
    /// Candidate indices set to `Aliased` (a value escape).
    pub(super) escapes: Vec<usize>,
    /// Candidate indices whose slot is `Aliased` **after** this node without
    /// the node having captured the value it displaced.
    ///
    /// Separate from [`Self::escapes`] because the two are read for different
    /// questions and one of them disqualifies a store. `s = new C(s)` puts `s`
    /// in `escapes`: the right-hand side captured the old value, so it is not
    /// free to reclaim even though the slot arrived `Unique`. `s = other`
    /// captures nothing of `s` — the displaced value is still uniquely owned
    /// and reclaimable — and yet `s` must not be `Unique` afterwards, because
    /// what it now holds is somebody else's.
    pub(super) aliases_after: Vec<usize>,
    /// `Some((cand, assign_id))` when this node stores into a candidate and is
    /// eligible for a reclaim of what that store displaces, keyed by the
    /// assignment expression's id.
    ///
    /// Whether the *incoming* value is fresh does not enter it: what a reclaim
    /// frees is the value being **overwritten**, and that value's safety is
    /// the slot's state on entry. The incoming value decides only what the
    /// slot becomes — [`Self::defs`] when it is fresh,
    /// [`Self::aliases_after`] when it is not.
    pub(super) store: Option<(usize, HirNodeId)>,
}

/// Build the CFG of `f`'s body over the given candidate locals (dense index
/// per `LocalId`), or `None` when the control flow is not modellable.
///
/// The descent is [`axle_sema_facts::cfg::descent`]: this module supplies the
/// per-node lattice effect and says which statements it can reason about, and
/// the shared driver does the wiring.
///
/// What it admits is narrower than what the descent wires (`Effects::admits`).
/// `try`/`catch` must be refused outright: this pass climbs towards `Aliased`,
/// and the descent wires a handler reachable from the try's entry and from
/// nothing inside it, so reading that graph would answer "the protected block
/// aliased nothing" and emit a reclaim on a live value. An edge the descent
/// adds that the program lacks (a `do`/`while` read header-first) is safe the
/// other way round: it only joins one more state, and a join can only climb.
pub(super) fn build_cfg(
    f: &HirFunction,
    cand_index: &HashMap<LocalId, usize>,
    callees: CalleeReturns<'_>,
    hand_overs: &HandOvers,
) -> Option<BuiltCfg<NodeEffect>> {
    let mut effects = Effects {
        cand_index,
        callees,
        hand_overs,
        scan: Scan::Exact,
    };
    let cfg = descend(&f.body, &mut effects)?;
    match effects.scan {
        Scan::Exact => Some(cfg),
        Scan::Blurred => None,
    }
}

/// Whether every node said exactly what it does to the candidates.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scan {
    Exact,
    /// A node holds a candidate under control flow of its own.
    Blurred,
}

/// The per-node lattice effect this pass hangs on the shared descent.
struct Effects<'a> {
    cand_index: &'a HashMap<LocalId, usize>,
    callees: CalleeReturns<'a>,
    hand_overs: &'a HandOvers,
    scan: Scan,
}

impl Descend for Effects<'_> {
    type Node = NodeEffect;

    fn node(&mut self, part: Part<'_>) -> NodeEffect {
        if CandidateUnderAChoice::is_in(part, self.cand_index) {
            self.scan = Scan::Blurred;
        }
        match part {
            Part::Stmt(stmt) => self.leaf_effect(stmt),
            // A branch's condition, a loop's header test: the guard runs before
            // either arm, and its own effect is all this node carries.
            Part::Expr(e) => self.cond_effect(e),
            // A tail is a store (`{ …; s = malloc }`) and an escape
            // (`{ …; s }` hands the value out), which is why the descent keeps
            // it distinct from an ordinary expression node.
            Part::Tail(tail) => {
                let mut effect = self.expr_effect(tail);
                self.note_top(tail, &mut effect.escapes);
                effect
            }
            Part::Pattern(pattern) => {
                let mut escapes = Vec::new();
                walk_hir_pattern(&mut self.escapes_into(&mut escapes), pattern);
                NodeEffect {
                    escapes,
                    ..NodeEffect::default()
                }
            }
            // A join, a guard arm, a loop exit: no statement ran there, so the
            // slot lattice is unchanged across it.
            Part::Synthetic => NodeEffect::default(),
        }
    }

    /// The forms this pass models. Everything else bails the function to the
    /// flow-insensitive floor, which keeps every live value alive.
    fn admits(&mut self, stmt: &HirStmt) -> bool {
        match &stmt.kind {
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            // A bulk copy or fill reads and writes through its buffers and
            // re-points no slot.
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_) => true,
            // `continue` jumps to the header and skips the update's node, so an
            // update that touches a candidate would lose the edge it runs on.
            HirStmtKind::ForLoop(f) => f
                .update
                .as_ref()
                .is_none_or(|update| !self.mentions_candidate(update)),
            HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => false,
        }
    }
}

impl Effects<'_> {
    /// The lattice effect of a leaf statement: a fresh definition (Unique),
    /// value escapes (Aliased), and — for a `s = <fresh>` store — its
    /// reclaim-candidate id.
    fn leaf_effect(&self, stmt: &HirStmt) -> NodeEffect {
        let mut escapes = Vec::new();
        let mut defs = Vec::new();
        // A statement-position store is routed through `expr_effect`; the
        // remaining leaf kinds (decl / return / throw) never carry one.
        let store = None;
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if self.hand_overs.starts_owned(decl) {
                    defs.extend(self.cand_index.get(&decl.local));
                }
                if let Some(init) = decl.init.as_ref() {
                    // `let a = s` — the new binding aliases s's value; s
                    // escapes. A top-level bare local is not caught by the
                    // nested-position `EscapeWalk`, so note it here.
                    self.note_top(init, &mut escapes);
                    self.collect_escapes(init, &mut escapes);
                }
            }
            HirStmtKind::Expression(e) => return self.expr_effect(e),
            // A returned / thrown value leaves the scope: a bare local
            // escapes (`return s`), as do nested own-arg / aggregate reads.
            HirStmtKind::Return(Some(e)) => {
                self.note_top(e, &mut escapes);
                self.collect_escapes(e, &mut escapes);
            }
            HirStmtKind::Throw(throw) => {
                self.note_top(&throw.value, &mut escapes);
                self.collect_escapes(&throw.value, &mut escapes);
            }
            // Admitted leaves that re-point no slot and hand no value out.
            HirStmtKind::Return(None)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_) => {}
            // Never a leaf here: control flow gets nodes of its own, and the
            // rest is refused by `admits` before the descent reaches it.
            HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        NodeEffect {
            defs,
            escapes,
            aliases_after: Vec::new(),
            store,
        }
    }

    /// The lattice effect of an expression evaluated in statement or tail
    /// position: a `cand = <fresh>` assignment defines the slot fresh
    /// (`Unique`) and is a reclaim-candidate store; any nested aliasing read
    /// escapes its candidate. (A bare-local top-level escape is the caller's
    /// job via [`note_top`](Self::note_top) — a discarded `s;` statement does
    /// not escape, but a tail `{ …; s }` does.)
    fn expr_effect(&self, e: &HirExpr) -> NodeEffect {
        let mut escapes = Vec::new();
        let mut defs = Vec::new();
        let mut aliases_after = Vec::new();
        let mut store = None;
        if let HirExprKind::Assign(a) = &e.kind {
            if let HirLValue::Local(id) = &a.target {
                if let Some(&c) = self.cand_index.get(id) {
                    // The store is a reclaim site either way: what it frees is
                    // the value it overwrites, and whether *that* is safe is
                    // the slot's state on entry.
                    store = Some((c, e.id));
                    if self.hand_overs.is_fresh(&a.value)
                        || self.hand_overs.transfers.contains(&e.id)
                    {
                        defs.push(c);
                    } else {
                        // The slot now holds a value this store did not
                        // allocate — a name somebody else may still reach it
                        // through. Not an escape of the *displaced* value, so
                        // the reclaim above stands.
                        aliases_after.push(c);
                        // `s = other`: the source's value is now reachable
                        // through two names, so reclaiming the source's next
                        // superseded value would free what this slot reads. A
                        // bare local is not an escape in nested position.
                        self.note_top(&a.value, &mut escapes);
                    }
                }
            }
        }
        self.collect_escapes(e, &mut escapes);
        NodeEffect {
            defs,
            escapes,
            aliases_after,
            store,
        }
    }

    /// Note the candidates whose value the **whole** expression takes with it:
    /// `return s`, `let a = s`, `let n = s.next`, a block tail. The nested-position
    /// walk deliberately does not treat a bare read as an escape, so these top-level
    /// positions are noted explicitly, as the flow-insensitive gate does.
    fn note_top(&self, expr: &HirExpr, out: &mut Vec<usize>) {
        self.escapes_into(out).note(expr);
    }

    /// The effect of a branch or loop test, a `for` update or a `for-of`
    /// iterable: what it aliases out, and the whole value when it is a bare
    /// candidate. Only an iterable can be one, and the loop holds it for its
    /// whole run, so a store into it inside the body must not free it.
    fn cond_effect(&self, cond: &HirExpr) -> NodeEffect {
        let mut escapes = Vec::new();
        self.note_top(cond, &mut escapes);
        self.collect_escapes(cond, &mut escapes);
        NodeEffect {
            defs: Vec::new(),
            escapes,
            aliases_after: Vec::new(),
            store: None,
        }
    }

    /// `true` when `expr` reads or rebinds a candidate anywhere inside it.
    fn mentions_candidate(&self, expr: &HirExpr) -> bool {
        expr.locals_mentioned()
            .iter()
            .any(|id| self.cand_index.contains_key(id))
    }

    /// Collect candidate indices whose value escapes (is aliased out) within
    /// `expr` — the same nested positions the flow-insensitive gate treats as
    /// escapes. A node with intra-expression control flow over a candidate
    /// refuses the body ([`Scan::Blurred`]), so this shallow walk is exact.
    fn collect_escapes(&self, expr: &HirExpr, out: &mut Vec<usize>) {
        self.escapes_into(out).visit_expr(expr);
    }

    /// The walk that adds to `out` the candidates an expression aliases out.
    fn escapes_into<'o>(&'o self, out: &'o mut Vec<usize>) -> EscapeWalk<'o> {
        EscapeWalk {
            cand_index: self.cand_index,
            callees: self.callees,
            out,
            in_spawn: 0,
        }
    }
}
