//! HIR-body → control-flow-graph bridge for the flow-sensitive local
//! reclaim ([`super::local_flow`]).
//!
//! Lowers a function body to a predecessor graph (`preds[node]` = the nodes
//! whose out-state flows into `node`) plus a per-node [`NodeEffect`] — which
//! candidate locals it defines fresh (`Unique`) or aliases out (`Aliased`),
//! and whether it is a `s = <fresh>` reclaim-candidate store. Each leaf
//! statement and each `if`/`while` condition is one node; nested blocks
//! recurse, `if` wires both arms to a merge, `while` adds a body→header back
//! edge.
//!
//! Conservative by construction: the builder models only linear code, `if`,
//! `while`, and nested blocks. Any other control-flow statement, or a
//! candidate local inside intra-expression control flow (ternary / `??` /
//! value-position block / short-circuit — where a shallow leaf scan could
//! not be exact), returns `None`, and the caller falls back to the
//! flow-insensitive floor.
//!
//! The wiring is [`axle_hir_facts::cfg::descent`]; this module supplies the
//! per-node effect and the refusal set. What it refuses is narrower than what
//! the descent can wire, deliberately — see [`build_cfg`].

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId, HirStmt, HirStmtKind,
    LocalId,
};

use axle_hir_facts::cfg::descent::{descend, Descend, Part};
use axle_hir_facts::ownership::reclaim::{arg_is_moved, ctor_alloc_args, is_fresh_owned_alloc};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::graph::build::BuiltCfg;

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
/// per `LocalId.0`), or `None` when the control flow is not modellable.
///
/// The descent is [`axle_hir_facts::cfg::descent`]: this module supplies the
/// per-node lattice effect and says which statements it can reason about, and
/// the shared driver does the wiring.
///
/// The refusal set is seven statement forms, narrower than the descent wires.
/// Two reasons, and only the second is about caution. Widening it would change
/// which functions get a flow-sensitive answer at all, which is a decision to
/// take on its own with its own measurements rather than as a side effect of
/// sharing a walker. And `try`/`catch` must be refused outright: this pass
/// climbs towards `Aliased`, and the descent wires a handler reachable from the
/// try's entry and from nothing inside it, so reading that graph would answer
/// "the protected block aliased nothing" and emit a reclaim on a live value.
pub(super) fn build_cfg(
    f: &HirFunction,
    cand_index: &HashMap<u32, usize>,
    facts: &OwnershipFacts,
) -> Option<BuiltCfg<NodeEffect>> {
    if candidate_in_complex_expr(&f.body, cand_index) {
        return None;
    }
    let mut effects = Effects { cand_index, facts };
    descend(&f.body, &mut effects)
}

/// The per-node lattice effect this pass hangs on the shared descent.
struct Effects<'a> {
    cand_index: &'a HashMap<u32, usize>,
    facts: &'a OwnershipFacts,
}

impl Descend for Effects<'_> {
    type Node = NodeEffect;

    fn node(&mut self, part: Part<'_>) -> NodeEffect {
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
            // A join, a guard arm, a loop exit: no statement ran there, so the
            // slot lattice is unchanged across it.
            Part::Synthetic => NodeEffect::default(),
        }
    }

    /// The seven forms this pass models. Everything else bails the function to
    /// the flow-insensitive floor, which keeps every live value alive.
    fn admits(&mut self, stmt: &HirStmt) -> bool {
        matches!(
            stmt.kind,
            HirStmtKind::VariableDecl(_)
                | HirStmtKind::Expression(_)
                | HirStmtKind::Return(_)
                | HirStmtKind::Throw(_)
                | HirStmtKind::If(_)
                | HirStmtKind::While(_)
                | HirStmtKind::Block(_)
        )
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
                if let Some(init) = decl.init.as_ref() {
                    if let Some(&c) = self.cand_index.get(&decl.local.0) {
                        if is_fresh_owned_alloc(init) {
                            defs.push(c);
                        }
                    }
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
            _ => {}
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
            if let HirLValue::Local(LocalId(id)) = &a.target {
                if let Some(&c) = self.cand_index.get(id) {
                    // The store is a reclaim site either way: what it frees is
                    // the value it overwrites, and whether *that* is safe is
                    // the slot's state on entry.
                    store = Some((c, e.id));
                    if is_fresh_owned_alloc(&a.value) {
                        defs.push(c);
                    } else {
                        // The slot now holds a value this store did not
                        // allocate — a name somebody else may still reach it
                        // through. Not an escape of the *displaced* value, so
                        // the reclaim above stands.
                        aliases_after.push(c);
                        // `s = other`: the source's value is now reachable
                        // through two names, so reclaiming the source's next
                        // superseded value would free what this slot reads.
                        // A bare local is not an escape in nested position by
                        // design, so it is noted here.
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

    /// Note a candidate whose value escapes because the **whole** expression
    /// leaves the scope as a bare local (`return s`, `let a = s`, a block
    /// tail). The nested-position `EscapeWalk` deliberately does not treat a
    /// bare local as an escape (a bare read is safe), so these top-level
    /// positions are noted explicitly — mirroring the flow-insensitive gate.
    fn note_top(&self, expr: &HirExpr, out: &mut Vec<usize>) {
        if let HirExprKind::Local(LocalId(id)) = expr.kind {
            if let Some(&c) = self.cand_index.get(&id) {
                out.push(c);
            }
        }
    }

    /// The effect of an `if`/`while` condition: only its value escapes.
    fn cond_effect(&self, cond: &HirExpr) -> NodeEffect {
        let mut escapes = Vec::new();
        self.collect_escapes(cond, &mut escapes);
        NodeEffect {
            defs: Vec::new(),
            escapes,
            aliases_after: Vec::new(),
            store: None,
        }
    }

    /// Collect candidate indices whose value escapes (is aliased out) within
    /// `expr` — the same nested positions the flow-insensitive gate treats as
    /// escapes. `candidate_in_complex_expr` has already ruled out
    /// intra-expression control flow, so this shallow walk is exact.
    fn collect_escapes(&self, expr: &HirExpr, out: &mut Vec<usize>) {
        let mut c = EscapeWalk {
            cand_index: self.cand_index,
            facts: self.facts,
            out,
            in_spawn: 0,
        };
        c.visit_expr(expr);
    }
}

/// Collects candidate locals escaping out of an expression subtree via a
/// nested aliasing position (an lvalue store value, an `own`-arg, an
/// aggregate operand).
struct EscapeWalk<'a> {
    cand_index: &'a HashMap<u32, usize>,
    facts: &'a OwnershipFacts,
    out: &'a mut Vec<usize>,
    /// Nesting depth inside a `spawn` operand. Every candidate read at
    /// depth `> 0` escapes: the thread holds the pointer for its whole
    /// lifetime whatever convention the callee declares, so the slot is no
    /// longer uniquely owned after the spawn. The flow-insensitive twin
    /// (`local_reclaim::Scan`) applies the same rule; the two stages of one
    /// mechanism must not disagree.
    in_spawn: u32,
}

impl EscapeWalk<'_> {
    fn note(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(LocalId(id)) = expr.kind {
            if let Some(&c) = self.cand_index.get(&id) {
                self.out.push(c);
            }
        }
    }
}

impl HirVisit for EscapeWalk<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.in_spawn > 0 {
            self.note(expr);
        }
        match &expr.kind {
            HirExprKind::Assign(a) => self.note(&a.value),
            HirExprKind::Compound(c) => self.note(&c.value),
            HirExprKind::Call(call) => {
                for (i, arg) in call.args.iter().enumerate() {
                    if arg_is_moved(self.facts, &call.target, i) {
                        self.note(arg);
                    }
                }
            }
            HirExprKind::StructInit(init) => init.fields.iter().for_each(|f| self.note(&f.value)),
            HirExprKind::ArrayInit(els) => els.iter().for_each(|e| self.note(e)),
            HirExprKind::ArrayRepeat { value, .. } => self.note(value),
            HirExprKind::EnumCtor { payload, .. } => payload.iter().for_each(|p| self.note(p)),
            _ => {}
        }
        // `new C(s)` retains s in the new object — an escape, so s is not
        // uniquely owned after the store.
        if let Some(args) = ctor_alloc_args(expr) {
            args.iter().for_each(|a| self.note(a));
        }
        // `spawn f(s)` hands `s` to a thread that outlives the spawning
        // frame's next statement, whatever `f`'s parameter convention says,
        // so the whole operand is walked at spawn depth.
        if matches!(expr.kind, HirExprKind::Spawn(_)) {
            self.in_spawn += 1;
            walk_hir_expr(self, expr);
            self.in_spawn -= 1;
        } else {
            walk_hir_expr(self, expr);
        }
    }
}

/// `true` when a candidate local appears inside intra-expression control
/// flow (a ternary / null-coalesce / value-position block / short-circuit /
/// match operand), where a per-node leaf scan could misjudge whether an
/// escape or definition actually happens. The function then bails to the
/// floor.
fn candidate_in_complex_expr(body: &HirBlock, cand_index: &HashMap<u32, usize>) -> bool {
    struct Probe<'a> {
        cand_index: &'a HashMap<u32, usize>,
        in_complex: u32,
        hit: bool,
    }
    impl Probe<'_> {
        fn note_candidate(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(LocalId(id)) = expr.kind {
                if self.cand_index.contains_key(&id) {
                    self.hit = true;
                }
            }
        }
    }
    impl HirVisit for Probe<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            let complex = matches!(
                expr.kind,
                HirExprKind::Ternary(_)
                    | HirExprKind::NullCoalesce(_)
                    | HirExprKind::LogicBinary(_)
                    | HirExprKind::Block(_)
                    | HirExprKind::AsyncBlock(_)
                    | HirExprKind::Match(_)
                    | HirExprKind::MatchType(_)
            );
            if self.in_complex > 0 {
                self.note_candidate(expr);
            }
            if complex {
                self.in_complex += 1;
                walk_hir_expr(self, expr);
                self.in_complex -= 1;
            } else {
                walk_hir_expr(self, expr);
            }
        }
    }
    let mut p = Probe {
        cand_index,
        in_complex: 0,
        hit: false,
    };
    walk_hir_block(&mut p, body);
    p.hit
}
