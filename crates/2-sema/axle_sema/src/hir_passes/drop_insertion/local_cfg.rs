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
//! Sibling structured-HIR → [`CfgGraph`] builder:
//! [`hir_analyses::bounds_redundancy::scan`](crate::hir_analyses::bounds_redundancy::scan).
//! The two model the same `if` / `while` / nested-block control flow onto the
//! kernel graph for different payloads (slot-lattice effects here, index-access
//! records there); keep their control-flow modelling in step.

use std::collections::HashMap;

use crate::hir_shared::ownership_facts::OwnershipFacts;
use crate::hir_shared::reclaim_facts::{arg_is_moved, ctor_alloc_args, is_fresh_owned_alloc};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    HirBlock, HirElse, HirExpr, HirExprKind, HirFunction, HirLValue, HirNodeId, HirStmt,
    HirStmtKind, LocalId,
};
use axle_sema_kernel::graph::cfg::CfgGraph;

/// What a CFG node does to the slot lattice, plus whether it is a
/// reclaim-candidate store.
pub(super) struct NodeEffect {
    /// Candidate indices set to `Unique` (a fresh-allocation definition).
    pub(super) defs: Vec<usize>,
    /// Candidate indices set to `Aliased` (a value escape).
    pub(super) escapes: Vec<usize>,
    /// `Some((cand, assign_id))` when this node is a `cand = <fresh>` store
    /// eligible for a reclaim, keyed by the assignment expression's id.
    pub(super) store: Option<(usize, HirNodeId)>,
}

/// Build the CFG of `f`'s body over the given candidate locals (dense index
/// per `LocalId.0`), or `None` when the control flow is not modellable.
pub(super) fn build_cfg(
    f: &HirFunction,
    cand_index: &HashMap<u32, usize>,
    facts: &OwnershipFacts,
) -> Option<(Vec<Vec<usize>>, Vec<NodeEffect>)> {
    if candidate_in_complex_expr(&f.body, cand_index) {
        return None;
    }
    let mut cfg = Cfg {
        graph: CfgGraph::new(),
        cand_index,
        facts,
        bailed: false,
    };
    cfg.build_block(&f.body, Vec::new());
    if cfg.bailed {
        None
    } else {
        Some(cfg.graph.into_parts())
    }
}

/// The structured control-flow-graph builder: it walks the HIR (the part the
/// language-agnostic L0 kernel must not name) and drives the kernel
/// [`CfgGraph`] plumbing to assemble the predecessor graph + per-node
/// [`NodeEffect`] payloads.
struct Cfg<'a> {
    graph: CfgGraph<NodeEffect>,
    cand_index: &'a HashMap<u32, usize>,
    facts: &'a OwnershipFacts,
    bailed: bool,
}

impl Cfg<'_> {
    /// A refused node means the walk offered a predecessor it never pushed.
    /// Bail: reclaim sites are only emitted from a graph this pass fully
    /// modelled, so dropping the analysis keeps every live value alive.
    fn push_node(&mut self, effect: NodeEffect, entry_preds: &[usize]) -> usize {
        match self.graph.push(effect, entry_preds) {
            Ok(id) => id,
            Err(_) => {
                self.bailed = true;
                0
            }
        }
    }

    /// Build a block, threading the predecessor set through its statements
    /// and its tail expression; returns the block's exit-node set.
    fn build_block(&mut self, block: &HirBlock, entry: Vec<usize>) -> Vec<usize> {
        let mut cur = entry;
        for stmt in &block.stmts {
            if self.bailed {
                return cur;
            }
            cur = self.build_stmt(stmt, cur);
        }
        // A tail expression is a store (`{ …; s = malloc }`) and/or an escape
        // (`{ …; s }` returns the value, `let a = s`). Model it as a final
        // node when it touches any candidate.
        if let Some(tail) = block.result.as_ref() {
            let mut effect = self.expr_effect(tail);
            self.note_top(tail, &mut effect.escapes);
            if !effect.defs.is_empty() || !effect.escapes.is_empty() || effect.store.is_some() {
                let node = self.push_node(effect, &cur);
                cur = vec![node];
            }
        }
        cur
    }

    /// Build one statement; returns its exit-node set (empty for a
    /// terminator — nothing flows past it in the block).
    fn build_stmt(&mut self, stmt: &HirStmt, entry: Vec<usize>) -> Vec<usize> {
        match &stmt.kind {
            HirStmtKind::VariableDecl(_) | HirStmtKind::Expression(_) => {
                let node = self.push_node(self.leaf_effect(stmt), &entry);
                vec![node]
            }
            // Terminators: the returned/thrown value can escape, but nothing
            // flows to the next statement.
            HirStmtKind::Return(_) | HirStmtKind::Throw(_) => {
                self.push_node(self.leaf_effect(stmt), &entry);
                Vec::new()
            }
            HirStmtKind::If(ifs) => {
                let cond = self.push_node(self.cond_effect(&ifs.condition), &entry);
                let mut exits = self.build_block(&ifs.then_block, vec![cond]);
                match &ifs.else_arm {
                    Some(HirElse::Block(b)) => exits.extend(self.build_block(b, vec![cond])),
                    Some(HirElse::ElseIf(inner)) => {
                        exits.extend(self.build_stmt(inner, vec![cond]))
                    }
                    // No else: the condition falls through to the merge.
                    None => exits.push(cond),
                }
                exits
            }
            HirStmtKind::While(ws) => {
                let header = self.push_node(self.cond_effect(&ws.condition), &entry);
                let body_exit = self.build_block(&ws.body, vec![header]);
                // Back edge: the body loops to the header.
                for e in body_exit {
                    // `header` was pushed immediately above, so it is always a
                    // valid node index — the edge can never be out of range.
                    self.graph
                        .add_edge(e, header)
                        .expect("loop header was just pushed, so it is a valid CFG node");
                }
                // The loop is left from the header (condition false).
                vec![header]
            }
            HirStmtKind::Block(b) => self.build_block(b, entry),
            // Any other control-flow / cleanup statement is not modelled —
            // bail the whole function to the flow-insensitive floor.
            _ => {
                self.bailed = true;
                entry
            }
        }
    }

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
        let mut store = None;
        if let HirExprKind::Assign(a) = &e.kind {
            if let HirLValue::Local(LocalId(id)) = &a.target {
                if let Some(&c) = self.cand_index.get(id) {
                    if is_fresh_owned_alloc(&a.value) {
                        defs.push(c);
                        store = Some((c, e.id));
                    }
                }
            }
        }
        self.collect_escapes(e, &mut escapes);
        NodeEffect {
            defs,
            escapes,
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
