//! Statement lowering — the structured-HIR walk that grows the constraint CFG
//! one statement at a time, and the block assembly it recurses through.
//!
//! Every control-flow construct the analysis models lands here; anything it does
//! not model sets `bailed`, which keeps every check in the whole function.

use axle_hir::{HirElse, HirStmtKind};

use crate::hir_analyses::relational::cfg::shape::Mode;
use crate::hir_analyses::relational::cfg::Cfg;
use crate::hir_analyses::relational::terms::Term;

impl Cfg<'_> {
    pub(super) fn build_stmt(&mut self, kind: &mut HirStmtKind, entry: Vec<usize>) -> Vec<usize> {
        match kind {
            HirStmtKind::VariableDecl(d) => {
                let n = self.node(&entry);
                if let Mode::Build = self.mode {
                    // A fresh binding: writing it drops any stale relation
                    // (there is none, but the discipline is uniform).
                    self.payloads[n].writes.push(Term::Local(d.local.0));
                }
                if let Some(init) = d.init.as_mut() {
                    self.spine(init, n);
                    self.note_writes(init, n);
                    self.seed(n, Term::Local(d.local.0), init);
                }
                vec![n]
            }
            HirStmtKind::Expression(e) => {
                let n = self.node(&entry);
                self.spine(e, n);
                self.note_writes(e, n);
                self.seed_if_assign(n, e);
                vec![n]
            }
            HirStmtKind::Return(opt) => {
                let n = self.node(&entry);
                if let Mode::Build = self.mode {
                    self.exits.push(n);
                }
                if let Some(e) = opt.as_mut() {
                    self.spine(e, n);
                    self.note_writes(e, n);
                }
                Vec::new()
            }
            // A `throw` diverges like `return` — a terminator that is also an
            // exit the invariant must hold at (it does: a guard throws before
            // any field rebind). Modelling it keeps a method with a bounds-guard
            // `throw` (`ArrayList.removeAt`) verifiable instead of bailing.
            HirStmtKind::Throw(throw) => {
                let n = self.node(&entry);
                if let Mode::Build = self.mode {
                    self.exits.push(n);
                }
                self.spine(&mut throw.value, n);
                self.note_writes(&throw.value, n);
                Vec::new()
            }
            HirStmtKind::Block(b) => self.build_block(b, entry),
            HirStmtKind::If(ifs) => {
                let c = self.node(&entry);
                self.spine(&mut ifs.condition, c);
                self.note_writes(&ifs.condition, c);
                let then_a = self.assume_node(&ifs.condition, true, c);
                let mut exits = self.build_block(&mut ifs.then_block, vec![then_a]);
                let else_a = self.assume_node(&ifs.condition, false, c);
                match ifs.else_arm.as_mut() {
                    Some(HirElse::Block(b)) => exits.extend(self.build_block(b, vec![else_a])),
                    Some(HirElse::ElseIf(inner)) => {
                        exits.extend(self.build_stmt(&mut inner.kind, vec![else_a]))
                    }
                    None => exits.push(else_a),
                }
                exits
            }
            HirStmtKind::While(ws) => {
                let h = self.node(&entry);
                self.spine(&mut ws.condition, h);
                self.note_writes(&ws.condition, h);
                // The normal exit carries the guard-false seed; it flows into a
                // separate join node that `break` edges also target. Keeping the
                // join distinct from the guard-false assume is the soundness of
                // break: a `break` leaves with the guard still *true*, so the
                // join's meet must not inherit the guard-false fact — it does
                // not, since the break edges bypass the assume node.
                let false_a = self.assume_node(&ws.condition, false, h);
                let join = self.node(&[false_a]);
                self.loops.push((h, join));
                let body_a = self.assume_node(&ws.condition, true, h);
                let body_exit = self.build_block(&mut ws.body, vec![body_a]);
                self.loops.pop();
                // Back edge: the latch flows to the header, so a header guard
                // is re-proven each iteration and a body write's kill is seen
                // on the next round's header in-state.
                for e in body_exit {
                    let _ = self.graph.add_edge(e, h);
                }
                vec![join]
            }
            // `break` / `continue`: edge the current frontier to the innermost
            // loop's exit-join / header, and stop — nothing in this block flows
            // past the jump. Outside any loop (malformed HIR) → bail.
            HirStmtKind::Break => match self.loops.last().copied() {
                Some((_, exit)) => {
                    for &e in &entry {
                        let _ = self.graph.add_edge(e, exit);
                    }
                    Vec::new()
                }
                None => {
                    self.bailed = true;
                    entry
                }
            },
            HirStmtKind::Continue => match self.loops.last().copied() {
                Some((header, _)) => {
                    for &e in &entry {
                        let _ = self.graph.add_edge(e, header);
                    }
                    Vec::new()
                }
                None => {
                    self.bailed = true;
                    entry
                }
            },
            // Any construct whose control flow is not modelled (`for`-of,
            // `break`/`continue`, `try`, `defer`, `throw`) makes the whole
            // function ineligible — bailing keeps every guard `Checked`.
            // Compiler-inserted cleanup / bulk-memory statements: they free /
            // drop a value or copy a buffer's elements — never rebinding a self
            // field, changing an integer relation, or carrying a user index
            // access. Transparent to the analysis: skip, threading the flow
            // unchanged. This keeps a reallocating method (`__growTo`'s copy
            // loop + owned-buffer free) modellable, so its `data.length == cap`
            // re-establishment can be verified.
            HirStmtKind::Free(_)
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. } => entry,
            // Real control flow the CFG does not model (`do`/`for`/`for-of`
            // loop, `break`/`continue`, `throw`, `try`, `synchronized`,
            // `defer`, a super-call, a nested item) — bail the function.
            _ => {
                self.bailed = true;
                entry
            }
        }
    }
}
