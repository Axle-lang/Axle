//! CFG construction + guard stamping for [`super`]'s dominance-based
//! bounds-check redundancy elision.
//!
//! # Pipeline role
//!
//! A single structured walk of a function body, run twice over the same
//! (structurally unchanged) HIR:
//!
//!   * **Build** — assembles a block-granularity control-flow graph with the
//!     kernel [`CfgGraph`] and records, in evaluation order, every index
//!     access on a straight-line spine (its array base, its affine index,
//!     and its owning CFG node). The `n`-th index access gets sequence
//!     number `n`.
//!   * **Stamp** — the identical traversal, this time flipping the
//!     `BoundsCheckPolicy` of each access whose sequence number [`super`]
//!     decided to elide.
//!
//! Because both phases are the *same* method over the *same* HIR, the `n`-th
//! access in Stamp is the `n`-th recorded in Build. The sequence number is
//! therefore identity enough on its own: it is stable across the two walks of
//! this one pass, which is the only span over which the records must line up,
//! so no `HirNodeId` is carried through the CFG.
//!
//! # Spine discipline (soundness)
//!
//! Only accesses on a node's **unconditional, fixed-order** spine are
//! recorded. A sub-expression whose children are evaluated conditionally or
//! out of order (`&&` / `||` / `??` / ternary / `match` / call / block /
//! allocation) is a barrier: its inner accesses are left untouched — never
//! elided (safe) and never a cover for another access. A statement whose
//! control flow this pass does not model bails the whole function.
//!
//! Sibling structured-HIR → [`CfgGraph`] builder:
//! [`hir_passes::drop_insertion::local_cfg`](crate::hir_passes::drop_insertion::local_cfg).
//! The two model the same `if` / `while` / nested-block control flow onto the
//! kernel graph for different payloads (access records here, slot-lattice
//! effects there); keep their control-flow modelling in step.

use axle_hir::{
    ArithOp, BoundsCheckPolicy, HirBlock, HirElse, HirExpr, HirExprKind, HirLValue, HirStmtKind,
    LocalId, ParamId,
};
use axle_sema_kernel::graph::cfg::CfgGraph;
use std::collections::HashSet;

/// The array base of a tracked index access — a bare, never-rebound binding
/// (its stability is checked at record time). Two accesses share a base only
/// when codegen addresses the same array object, so the guard length is the
/// same at both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Base {
    /// A `let` binding never reassigned or address-taken in the function.
    Local(u32),
    /// A parameter never reassigned or address-taken in the function.
    Param(u32),
}

/// A recorded index access: the pieces [`super::covers`] needs to decide
/// whether one access's guard covers another's.
#[derive(Debug, Clone, Copy)]
pub(super) struct Access {
    /// The array base binding.
    pub(super) base: Base,
    /// The induction / index variable of the affine index `var + off`, or
    /// `None` for a purely constant index.
    pub(super) var: Option<LocalId>,
    /// The constant offset of the affine index `var + off`.
    pub(super) off: i64,
    /// Whether this access still carries a runtime guard (a covered access is
    /// only ever flipped from `Checked`).
    pub(super) checked: bool,
    /// The CFG node (basic block) this access lives in.
    pub(super) node: usize,
}

/// Which of the two phases the walk is performing.
#[derive(Clone, Copy)]
enum Mode {
    /// Assemble the CFG and record accesses.
    Build,
    /// Flip the guard of each elided access.
    Stamp,
}

/// The structured walker carrying the per-function analysis state.
pub(super) struct Scan<'a> {
    mode: Mode,
    written_locals: &'a HashSet<LocalId>,
    written_params: &'a HashSet<ParamId>,
    cfg: CfgGraph<()>,
    accesses: Vec<Option<Access>>,
    access_ix: usize,
    bailed: bool,
    elide: HashSet<usize>,
}

impl<'a> Scan<'a> {
    /// A fresh walker in Build mode over the given per-function stability
    /// facts: the proven-non-negative locals and the reassigned / address-of
    /// binding sets.
    pub(super) fn new_build(
        written_locals: &'a HashSet<LocalId>,
        written_params: &'a HashSet<ParamId>,
    ) -> Self {
        Scan {
            mode: Mode::Build,
            written_locals,
            written_params,
            cfg: CfgGraph::new(),
            accesses: Vec::new(),
            access_ix: 0,
            bailed: false,
            elide: HashSet::new(),
        }
    }

    /// Run one pass over `body`. In Build mode this fills the CFG and access
    /// list; in Stamp mode it flips the guards named in the elide set.
    pub(super) fn walk(&mut self, body: &mut HirBlock) {
        self.access_ix = 0;
        self.walk_block(body, Vec::new());
    }

    /// `true` when the body carried a construct the pass does not model, so
    /// no elision may be attempted.
    pub(super) fn bailed(&self) -> bool {
        self.bailed
    }

    /// The CFG predecessor lists assembled in Build mode.
    pub(super) fn preds(&self) -> &[Vec<usize>] {
        self.cfg.preds()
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

    /// Push a CFG node with the given predecessors (Build only); Stamp mode
    /// needs no graph and returns a dummy id the access recorder ignores.
    /// A refused node means the walk handed the graph a predecessor it never
    /// pushed — the shape this pass claims to model is wrong. Bail: with no
    /// elision set, every bounds check survives.
    fn node(&mut self, preds: &[usize]) -> usize {
        match self.mode {
            Mode::Build => match self.cfg.push((), preds) {
                Ok(id) => id,
                Err(_) => {
                    self.bailed = true;
                    0
                }
            },
            Mode::Stamp => 0,
        }
    }

    /// Walk a block, threading the predecessor set through its statements and
    /// its tail expression; returns the block's exit-node set.
    fn walk_block(&mut self, block: &mut HirBlock, entry: Vec<usize>) -> Vec<usize> {
        let mut cur = entry;
        for stmt in &mut block.stmts {
            if self.bailed {
                return cur;
            }
            cur = self.walk_stmt(&mut stmt.kind, cur);
        }
        if let Some(tail) = block.result.as_mut() {
            let n = self.node(&cur);
            self.spine(tail, n);
            cur = vec![n];
        }
        cur
    }

    /// Walk one statement; returns its exit-node set (empty for a terminator
    /// or after a bail — nothing flows past it in the block).
    fn walk_stmt(&mut self, kind: &mut HirStmtKind, entry: Vec<usize>) -> Vec<usize> {
        match kind {
            HirStmtKind::VariableDecl(d) => {
                let n = self.node(&entry);
                if let Some(init) = d.init.as_mut() {
                    self.spine(init, n);
                }
                vec![n]
            }
            HirStmtKind::Expression(e) => {
                let n = self.node(&entry);
                self.spine(e, n);
                vec![n]
            }
            HirStmtKind::Return(opt) => {
                let n = self.node(&entry);
                if let Some(e) = opt.as_mut() {
                    self.spine(e, n);
                }
                Vec::new()
            }
            HirStmtKind::Block(b) => self.walk_block(b, entry),
            HirStmtKind::If(ifs) => {
                let c = self.node(&entry);
                self.spine(&mut ifs.condition, c);
                let mut exits = self.walk_block(&mut ifs.then_block, vec![c]);
                match ifs.else_arm.as_mut() {
                    Some(HirElse::Block(b)) => exits.extend(self.walk_block(b, vec![c])),
                    Some(HirElse::ElseIf(inner)) => {
                        exits.extend(self.walk_stmt(&mut inner.kind, vec![c]))
                    }
                    None => exits.push(c),
                }
                exits
            }
            HirStmtKind::While(ws) => {
                let h = self.node(&entry);
                self.spine(&mut ws.condition, h);
                self.walk_loop_body(&mut ws.body, h)
            }
            HirStmtKind::ForOf(fs) => {
                let h = self.node(&entry);
                self.spine(&mut fs.iterable, h);
                self.walk_loop_body(&mut fs.body, h)
            }
            // A jump out of the straight line, evaluating nothing. Both are
            // terminators within their block, exactly like `Return` above:
            // nothing after them in that block runs, so an empty exit set is
            // the honest answer, and neither adds an edge the dominator tree
            // would have to account for. `break`'s target is past the loop,
            // which `walk_loop_body` already leaves reachable only from the
            // header; `continue`'s is the back edge, which is omitted by
            // construction. `bounds_dom` treats them the same way.
            //
            // Bailing on them instead is not conservative in any useful
            // sense, it is total: a single `continue` anywhere disabled the
            // pass for the *whole function*. `dijkstra_heap` has one in
            // `main` and a `break` in each of `heap_push` / `heap_pop`, so
            // the pass did nothing at all in that file.
            HirStmtKind::Break | HirStmtKind::Continue => Vec::new(),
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

    /// Wire a loop body under its header `h`. The body's dominance flows from
    /// the header; the back edge is omitted (it never changes the dominator
    /// tree of a reducible CFG), and the loop is left from the header — so a
    /// zero-trip loop skips the body and nothing after the loop is dominated
    /// by it.
    fn walk_loop_body(&mut self, body: &mut HirBlock, h: usize) -> Vec<usize> {
        let _ = self.walk_block(body, vec![h]);
        vec![h]
    }

    /// Walk the unconditional spine of `expr`, in codegen-evaluation order,
    /// recording (Build) or stamping (Stamp) each index access it reaches.
    fn spine(&mut self, expr: &mut HirExpr, node: usize) {
        match &mut expr.kind {
            HirExprKind::Index(i) => {
                self.spine(&mut i.receiver, node);
                self.spine(&mut i.idx, node);
                self.note_access(&i.receiver, &i.idx, &mut i.check, node);
            }
            HirExprKind::ArithBinary(b) => {
                self.spine(&mut b.lhs, node);
                self.spine(&mut b.rhs, node);
            }
            HirExprKind::CmpBinary(b) => {
                self.spine(&mut b.lhs, node);
                self.spine(&mut b.rhs, node);
            }
            HirExprKind::BitBinary(b) => {
                self.spine(&mut b.lhs, node);
                self.spine(&mut b.rhs, node);
            }
            HirExprKind::Unary(u) => self.spine(&mut u.operand, node),
            HirExprKind::Cast(c) => self.spine(&mut c.expr, node),
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => self.spine(&mut f.receiver, node),
            HirExprKind::TupleAccess { base, .. } => self.spine(base, node),
            HirExprKind::Deref(inner) => self.spine(inner, node),
            // Codegen resolves the target place (its guard) before the value,
            // so the target access is recorded first — it dominates the value.
            HirExprKind::Assign(a) => {
                self.spine_lvalue(&mut a.target, node);
                self.spine(&mut a.value, node);
            }
            HirExprKind::Compound(c) => {
                self.spine_lvalue(&mut c.target, node);
                self.spine(&mut c.value, node);
            }
            HirExprKind::IncDec(d) => self.spine_lvalue(&mut d.target, node),
            // A barrier (see the module `//!`): stop — its inner accesses are
            // not on this node's unconditional spine.
            _ => {}
        }
    }

    /// Walk the receiver / index of a write lvalue, recording (or stamping)
    /// the write's own guard. Non-index lvalues thread their receiver only.
    fn spine_lvalue(&mut self, lv: &mut HirLValue, node: usize) {
        match lv {
            HirLValue::Index {
                receiver,
                idx,
                check,
                ..
            } => {
                self.spine(receiver, node);
                self.spine(idx, node);
                self.note_access(receiver, idx, check, node);
            }
            HirLValue::Field { receiver, .. } => self.spine(receiver, node),
            HirLValue::Deref(inner) => self.spine(inner, node),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }

    /// Record one index access (Build) or flip its guard when the elide set
    /// names its sequence number (Stamp). Every index access advances the
    /// sequence counter in both phases, so the numbering stays aligned even
    /// for a non-trackable access (recorded as `None`).
    fn note_access(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        check: &mut BoundsCheckPolicy,
        node: usize,
    ) {
        match self.mode {
            Mode::Build => {
                let entry = base_of(receiver, self.written_locals, self.written_params)
                    .zip(affine_of(idx, self.written_locals))
                    .map(|(base, (var, off))| Access {
                        base,
                        var,
                        off,
                        checked: matches!(*check, BoundsCheckPolicy::Checked),
                        node,
                    });
                self.accesses.push(entry);
            }
            Mode::Stamp => {
                if self.elide.contains(&self.access_ix) {
                    *check = BoundsCheckPolicy::Elided;
                }
            }
        }
        self.access_ix += 1;
    }
}

/// Reduce an index receiver to a stable array base, or `None` when it is not
/// a bare binding or the binding is reassigned / address-taken somewhere in
/// the function (so its array object — and length — cannot be assumed
/// identical between two accesses).
fn base_of(e: &HirExpr, wl: &HashSet<LocalId>, wp: &HashSet<ParamId>) -> Option<Base> {
    match &e.kind {
        HirExprKind::Local(id) if !wl.contains(id) => Some(Base::Local(id.0)),
        HirExprKind::Param(id) if !wp.contains(id) => Some(Base::Param(id.0)),
        _ => None,
    }
}

/// Reduce an index expression to affine form `var + off`, or `None` when it
/// is not a supported shape. Supported: a literal, a bare local, and
/// `local ± literal`.
///
/// The variable must be stable across the function (`wl` is the set of locals
/// the body reassigns or takes the address of): the coverage rule compares two
/// accesses' offsets against a *shared* `v`, so a `v` that can change between
/// them makes `kD >= kA` say nothing. `a[v + 2]; v = 100000; a[v];` is the
/// shape it rejects — see the module doc's rule 6 for why this is checked here
/// rather than left to fall out of `nonneg_locals`.
fn affine_of(e: &HirExpr, wl: &HashSet<LocalId>) -> Option<(Option<LocalId>, i64)> {
    let (var, off) = match &e.kind {
        HirExprKind::IntLiteral(n) => (None, *n),
        HirExprKind::Local(v) => (Some(*v), 0),
        HirExprKind::ArithBinary(b) => match b.op {
            ArithOp::Add => add_affine(&b.lhs, &b.rhs)?,
            // `local - literal`; a `- INT_MIN` offset overflows and is
            // dropped (conservative).
            ArithOp::Sub => match (as_local(&b.lhs), b.rhs.as_int_literal()) {
                (Some(v), Some(n)) => (Some(v), n.checked_neg()?),
                _ => return None,
            },
            _ => return None,
        },
        _ => return None,
    };
    if var.is_some_and(|v| wl.contains(&v)) {
        return None;
    }
    Some((var, off))
}

/// `local + literal` or `literal + local` → `(Some(local), literal)`.
fn add_affine(lhs: &HirExpr, rhs: &HirExpr) -> Option<(Option<LocalId>, i64)> {
    if let (Some(v), Some(n)) = (as_local(lhs), rhs.as_int_literal()) {
        return Some((Some(v), n));
    }
    if let (Some(n), Some(v)) = (lhs.as_int_literal(), as_local(rhs)) {
        return Some((Some(v), n));
    }
    None
}

/// `Some(id)` when `e` is a bare local read.
fn as_local(e: &HirExpr) -> Option<LocalId> {
    if let HirExprKind::Local(id) = &e.kind {
        Some(*id)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirStmt, HirType};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(n: i64) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    /// `local + literal`.
    fn plus(v: u32, n: i64) -> HirExpr {
        expr(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(local(v)),
            rhs: Box::new(lit(n)),
            unified_ty: HirType::I64,
            signedness: Default::default(),
        }))
    }

    #[test]
    fn test_affine_of_reads_a_stable_local_and_offset() {
        let stable = HashSet::new();
        assert_eq!(
            affine_of(&plus(3, 2), &stable),
            Some((Some(LocalId::new(3)), 2))
        );
        assert_eq!(
            affine_of(&local(3), &stable),
            Some((Some(LocalId::new(3)), 0))
        );
        assert_eq!(affine_of(&lit(7), &stable), Some((None, 7)));
    }

    /// The coverage rule compares two offsets against a *shared* `v`, so a `v`
    /// the body can reassign between the two accesses makes `kD >= kA` prove
    /// nothing. Rejecting it at the affine step is what rule 6 states.
    #[test]
    fn test_affine_of_rejects_a_reassigned_index_variable() {
        let written: HashSet<LocalId> = [LocalId::new(3)].into_iter().collect();
        assert_eq!(affine_of(&plus(3, 2), &written), None);
        assert_eq!(affine_of(&local(3), &written), None);
        // A constant index has no variable to destabilise.
        assert_eq!(affine_of(&lit(7), &written), Some((None, 7)));
    }

    /// A `break` / `continue` must not make the whole function ineligible.
    /// Both evaluate nothing and jump to a target the dominator construction
    /// already accounts for, so bailing on them is a blackout rather than
    /// conservatism — one `continue` anywhere silenced every elision in the
    /// function, including in loops it never touched.
    #[test]
    fn test_scan_does_not_bail_on_break_or_continue() {
        for kind in [HirStmtKind::Continue, HirStmtKind::Break] {
            let wl = HashSet::new();
            let wp = HashSet::new();
            let mut scan = Scan::new_build(&wl, &wp);
            let mut body = HirBlock::new(vec![HirStmt::new(kind, sp())], sp());
            scan.walk(&mut body);
            assert!(
                !scan.bailed(),
                "a jump the pass already models must not disable it"
            );
        }
    }

    /// A construct whose control flow the pass genuinely does not model still
    /// bails — the arm above must stay narrow.
    #[test]
    fn test_scan_still_bails_on_an_unmodelled_statement() {
        let wl = HashSet::new();
        let wp = HashSet::new();
        let mut scan = Scan::new_build(&wl, &wp);
        let mut body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Throw(axle_hir::HirThrowStmt {
                    value: lit(1),
                    thrown_class: None,
                }),
                sp(),
            )],
            sp(),
        );
        scan.walk(&mut body);
        assert!(scan.bailed(), "an unmodelled statement keeps every guard");
    }
}
