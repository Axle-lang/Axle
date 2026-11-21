//! CFG construction + guard stamping for [`super`]'s dominance-based bounds-check
//! redundancy elision.
//!
//! # Pipeline role
//!
//! A single structured walk of a function body, run twice over the same HIR:
//!
//!   * **Build** — describes the body's shape to the kernel `StructuredBuilder`,
//!     which wires the block-granularity CFG, and records in evaluation order every
//!     index access on a straight-line spine (its array base and affine index — see
//!     [`super::spine`]). The `n`-th access gets sequence number `n`.
//!   * **Stamp** — the identical traversal, flipping the `BoundsCheckPolicy` of each
//!     access whose sequence number [`super`] decided to elide.
//!
//! Both phases being the *same* method over the *same* HIR, the `n`-th access in Stamp
//! is the `n`-th recorded in Build. The sequence number is identity enough on its own —
//! stable across the two walks of this one pass, the only span over which the records
//! must line up — so no `HirNodeId` is carried through the CFG.
//!
//! # The walk names no node
//!
//! An access is recorded onto the payload of the node being described, and that payload
//! is what the builder mints a node for — so the id an access carries is the builder's
//! choice, and the walk never computes one. Two consequences the pass rests on:
//!
//!   * An access the builder mints no node for (unreachable code — a dead frontier) is
//!     never recorded, so it can neither be elided nor cover another access.
//!   * A construct the builder refuses to wire bails the whole function: a lost edge
//!     removes a predecessor, and a node with fewer predecessors is dominated by *more*
//!     blocks — a guard elided under a block that does not really run first. The
//!     refusal has to travel, and bailing keeps every guard `Checked`.

use std::collections::HashSet;
use std::mem;

use axle_hir::{HirBlock, HirElse, HirNodeId, HirStmtKind, LocalId, ParamId};

use axle_sema_kernel::graph::build::{
    BuiltCfg, Frontier, Jump, LoopOpening, LoopPlan, Shape, StructuredBuilder,
};

use crate::hir_analyses::bounds_redundancy::access::{Access, Base};

/// An access recorded while its node's payload is assembled, before the builder
/// has minted a node for it. It becomes an [`Access`] when it does — which is
/// how the walk avoids ever choosing a node id.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pending {
    /// The access's sequence number — its identity across the two walks.
    pub(super) seq: usize,
    /// The array base binding.
    pub(super) base: Base,
    /// The affine index's variable, or `None` for a constant index.
    pub(super) var: Option<LocalId>,
    /// The affine index's constant offset.
    pub(super) off: i128,
    /// Whether the access still carries a runtime guard.
    pub(super) checked: bool,
    /// The receiver's HIR node id, carried so the recorded access can anchor a
    /// journal verdict at a node a query reaches.
    pub(super) node_id: HirNodeId,
}

impl Pending {
    /// The record, now that the builder has given its node an id.
    fn at(self, node: usize) -> Access {
        Access {
            base: self.base,
            var: self.var,
            off: self.off,
            checked: self.checked,
            node,
            node_id: self.node_id,
        }
    }
}

/// The per-node payload: the accesses described as part of that node.
pub(super) type NodeAccesses = Vec<Pending>;

/// Which of the two phases the walk is performing.
#[derive(Clone, Copy)]
pub(super) enum Mode {
    /// Assemble the CFG and record accesses.
    Build,
    /// Flip the guard of each elided access.
    Stamp,
}

/// The structured walker carrying the per-function analysis state.
pub(super) struct Scan<'a> {
    pub(super) mode: Mode,
    pub(super) written_locals: &'a HashSet<LocalId>,
    pub(super) written_params: &'a HashSet<ParamId>,
    /// The kernel driver, held for as long as Build is describing shapes.
    /// `None` in Stamp, which re-walks the identical HIR and assembles nothing.
    builder: Option<StructuredBuilder<NodeAccesses>>,
    /// The finished graph — what the dominance query reads.
    built: Option<BuiltCfg<NodeAccesses>>,
    /// The accesses of the node currently being described.
    pub(super) cur: NodeAccesses,
    /// Every access by sequence number; `None` for one this pass cannot track
    /// (an unsupported shape, or code the builder minted no node for).
    accesses: Vec<Option<Access>>,
    pub(super) access_ix: usize,
    bailed: bool,
    pub(super) elide: HashSet<usize>,
}

impl<'a> Scan<'a> {
    /// A fresh walker in Build mode over the given per-function stability
    /// facts: the reassigned / address-taken binding sets.
    pub(super) fn new_build(
        written_locals: &'a HashSet<LocalId>,
        written_params: &'a HashSet<ParamId>,
    ) -> Self {
        Scan {
            mode: Mode::Build,
            written_locals,
            written_params,
            builder: Some(StructuredBuilder::new()),
            built: None,
            cur: Vec::new(),
            accesses: Vec::new(),
            access_ix: 0,
            bailed: false,
            elide: HashSet::new(),
        }
    }

    /// Run one pass over `body`. In Build mode this describes the body to the
    /// builder and fills the access list; in Stamp mode it flips the guards
    /// named in the elide set.
    pub(super) fn walk(&mut self, body: &mut HirBlock) {
        self.access_ix = 0;
        let tail = self.walk_block(body, Frontier::entry());
        if let Mode::Build = self.mode {
            self.record_exits(&tail);
            self.finish();
        }
    }

    /// Record the body's fallthrough as its exits. A tail the builder refuses
    /// names a node it never minted, so the function is bailed on, as for any
    /// other shape the builder refuses.
    fn record_exits(&mut self, tail: &Frontier) {
        let refused = match self.builder.as_mut() {
            Some(builder) => builder.record_exits(tail).is_err(),
            None => false,
        };
        self.bailed |= refused;
    }

    /// Close the build: take the finished graph and give every recorded access
    /// the id of the node it travelled with.
    fn finish(&mut self) {
        let Some(builder) = self.builder.take() else {
            return;
        };
        let built = builder.finish();
        let mut accesses: Vec<Option<Access>> = vec![None; self.access_ix];
        for (node, pending) in built.nodes().iter().enumerate() {
            for p in pending {
                if let Some(slot) = accesses.get_mut(p.seq) {
                    *slot = Some(p.at(node));
                }
            }
        }
        self.accesses = accesses;
        self.built = Some(built);
    }

    /// `true` when the body carried a construct the pass does not model, or the
    /// builder refused a shape — either way no elision may be attempted.
    pub(super) fn bailed(&self) -> bool {
        self.bailed
    }

    /// `true` when the Build walk reached at least one index access before it
    /// stopped. A bailed body with none had no guard this pass could ever have
    /// elided, so reporting its refusal would name a premise nobody lacked.
    pub(super) fn saw_access(&self) -> bool {
        self.access_ix > 0
    }

    /// The CFG predecessor lists assembled in Build mode. Every id in them is
    /// in range, because the builder minted all of them.
    pub(super) fn preds(&self) -> &[Vec<usize>] {
        match &self.built {
            Some(b) => b.preds(),
            None => &[],
        }
    }

    /// The recorded accesses, indexed by sequence number.
    pub(super) fn accesses(&self) -> &[Option<Access>] {
        &self.accesses
    }

    /// Switch to Stamp mode with the set of access sequence numbers to elide.
    pub(super) fn begin_stamp(&mut self, elide: HashSet<usize>) {
        self.mode = Mode::Stamp;
        self.elide = elide;
    }

    /// Hand the builder the shape of the construct whose payload has just been
    /// described, and return the frontier that follows it. A refusal bails the
    /// function.
    fn wire(&mut self, from: &Frontier, shape: Shape<NodeAccesses>) -> Frontier {
        let Some(b) = self.builder.as_mut() else {
            return Frontier::dead();
        };
        match b.step(from, shape) {
            Ok(step) => step.frontier(),
            Err(_) => {
                self.bailed = true;
                Frontier::dead()
            }
        }
    }

    /// The payload described so far, cleared for the next node.
    fn take_payload(&mut self) -> NodeAccesses {
        mem::take(&mut self.cur)
    }

    /// Walk a block, threading the frontier through its statements and its tail
    /// expression; returns the frontier the block leaves control on.
    fn walk_block(&mut self, block: &mut HirBlock, entry: Frontier) -> Frontier {
        let mut cur = entry;
        for stmt in &mut block.stmts {
            if self.bailed {
                return cur;
            }
            cur = self.walk_stmt(&mut stmt.kind, cur);
        }
        if let Some(tail) = block.result.as_mut() {
            self.spine(tail);
            let payload = self.take_payload();
            cur = self.wire(&cur, Shape::Leaf { payload });
        }
        cur
    }

    /// Walk one statement; returns the frontier it leaves control on (dead for
    /// a terminator or a jump — nothing flows past it in the block).
    fn walk_stmt(&mut self, kind: &mut HirStmtKind, entry: Frontier) -> Frontier {
        match kind {
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = d.init.as_mut() {
                    self.spine(init);
                }
                let payload = self.take_payload();
                self.wire(&entry, Shape::Leaf { payload })
            }
            HirStmtKind::Expression(e) => {
                self.spine(e);
                let payload = self.take_payload();
                self.wire(&entry, Shape::Leaf { payload })
            }
            HirStmtKind::Return(opt) => {
                if let Some(e) = opt.as_mut() {
                    self.spine(e);
                }
                let payload = self.take_payload();
                self.wire(&entry, Shape::Terminator { payload })
            }
            HirStmtKind::Block(b) => self.walk_block(b, entry),
            HirStmtKind::If(ifs) => {
                self.spine(&mut ifs.condition);
                let cond = self.take_payload();
                let (then_entry, else_entry) = self.open_branch(&entry, cond);
                let then_f = self.walk_block(&mut ifs.then_block, then_entry);
                // An `if` with no `else` leaves the condition itself on the
                // join frontier: the arm the source omits is the fall-through.
                let else_f = match ifs.else_arm.as_mut() {
                    Some(HirElse::Block(b)) => self.walk_block(b, else_entry),
                    Some(HirElse::ElseIf(inner)) => self.walk_stmt(&mut inner.kind, else_entry),
                    None => else_entry,
                };
                Frontier::union(&[then_f, else_f])
            }
            HirStmtKind::While(ws) => {
                self.spine(&mut ws.condition);
                self.walk_loop(&mut ws.body, entry)
            }
            HirStmtKind::ForOf(fs) => {
                self.spine(&mut fs.iterable);
                self.walk_loop(&mut fs.body, entry)
            }
            // A jump out of the straight line: the builder edges the frontier
            // at the innermost loop's exit join (`break`) or header (`continue`),
            // and reports a bare jump rather than dropping its edge — losing an
            // edge into that join weakens dominance, eliding a guard under a
            // block that does not really run first.
            HirStmtKind::Break => self.wire(&entry, Shape::Jump(Jump::Break)),
            HirStmtKind::Continue => self.wire(&entry, Shape::Jump(Jump::Continue)),
            // Any construct whose control flow this pass does not model
            // (`throw` / `try` / `defer` / a C-style `for` / `do`-`while` /
            // cleanup statements) makes the function ineligible: bailing
            // keeps every guard `Checked` rather than risk an unsound
            // dominance edge.
            _ => {
                self.bailed = true;
                entry
            }
        }
    }

    /// Mint the condition node and hand back the frontier each arm starts from.
    /// Both are the condition node: this pass models no guard assumption, so
    /// the arms differ only in what they contain.
    fn open_branch(&mut self, entry: &Frontier, cond: NodeAccesses) -> (Frontier, Frontier) {
        let Some(b) = self.builder.as_mut() else {
            return (Frontier::dead(), Frontier::dead());
        };
        match b.open_branch(entry, cond) {
            Ok(arms) => (arms.then_arm, arms.else_arm),
            Err(_) => {
                self.bailed = true;
                (Frontier::dead(), Frontier::dead())
            }
        }
    }

    /// Wire a loop whose header payload has just been described, and walk its
    /// body inside the open frame so the body's jumps reach this loop.
    ///
    /// The four nodes are the kernel's: the header, the two guard assumptions,
    /// and the exit join a `break` lands on. This pass records nothing on the
    /// three synthetic ones — it reads only dominance, and their shape is what
    /// keeps the body dominated by the header while the code after the loop is
    /// dominated by neither the body nor a `break`.
    fn walk_loop(&mut self, body: &mut HirBlock, entry: Frontier) -> Frontier {
        let plan = LoopPlan {
            header: self.take_payload(),
            guard_true: Vec::new(),
            guard_false: Vec::new(),
            exit_join: Vec::new(),
        };
        let opening = self.open_loop(&entry, plan);
        let body_entry = match &opening {
            Some(o) => o.body.clone(),
            None => Frontier::dead(),
        };
        let tail = self.walk_block(body, body_entry);
        let Some(opening) = opening else {
            return Frontier::dead();
        };
        let Some(b) = self.builder.as_mut() else {
            return Frontier::dead();
        };
        match b.close_loop_with(opening.handle, &tail) {
            Ok(after) => after,
            Err(_) => {
                self.bailed = true;
                Frontier::dead()
            }
        }
    }

    /// Open a loop frame, bailing on refusal. `None` in Stamp, which assembles
    /// no graph.
    fn open_loop(&mut self, from: &Frontier, plan: LoopPlan<NodeAccesses>) -> Option<LoopOpening> {
        let b = self.builder.as_mut()?;
        match b.open_loop(from, plan) {
            Ok(opening) => Some(opening),
            Err(_) => {
                self.bailed = true;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
