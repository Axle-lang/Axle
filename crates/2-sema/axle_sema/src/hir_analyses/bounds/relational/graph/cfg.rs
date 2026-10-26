//! Structured-HIR → constraint-CFG builder for the relational bounds pass.
//!
//! A single structured walk of a function body describes the body's shape to
//! the kernel [`StructuredBuilder`], which wires a block-granularity
//! control-flow graph whose nodes carry the relational *payload*: the difference
//! edges a branch **assumes** (its guard, polarised per edge), the bindings a
//! node **writes** (which invalidate every relation naming them), and the index
//! accesses it performs (the stamp sites).
//!
//! # The walk names no node
//!
//! The payload is assembled first and the builder mints the node for it, so no
//! id is ever computed here — and the records that need one (the access records,
//! the resolved call sites) ride the payload and take the id it was given. That
//! is what keeps them paired with the graph: there is no second list to keep in
//! step with the first.
//!
//! # Branch polarity via assume-nodes
//! A guard proves different facts on its two edges (`if (i < n)` gives `i < n`
//! in the then-arm, `i ≥ n` in the else-arm). [`forward_dataflow`] transfers
//! per *node*, not per edge, so each branch gets a synthetic **assume-node**
//! carrying the polarised guard — a node with the condition node as its sole
//! predecessor. The loop header's true-edge assumption re-enters the body every
//! iteration (so a header guard `i < n` holds at a body access even though the
//! latch increments `i` — the increment is a *later* node whose write kills the
//! relation only downstream of the access).
//!
//! # Soundness
//! The `if` / `while` / `for` / `for-of` / `do-while` control flow is modelled,
//! plus `break` / `continue` (the builder edges a `break` at the loop's exit join
//! and a `continue` at its header); any other statement bails the whole function
//! (every guard stays `Checked`). A write anywhere in a node's statement
//! invalidates the written binding (over-kill is safe — it only keeps a check).
//!
//! A shape the builder refuses to wire bails too, because a dropped edge is not
//! a benign loss here: it removes a predecessor, hence a `meet`, and for a
//! must-analysis fewer merges give a *more precise* state — more facts
//! "proven". A lost latch makes the loop read as straight-line code, nothing
//! widens at the header, and a bound that breaks on the second iteration is
//! taken as holding on every one.

mod access_fact;
pub(crate) mod expr;
mod queries;
pub(crate) mod shape;
pub(crate) mod stmt;
#[cfg(test)]
mod tests;
mod wire;

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_common::IntKind;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirNodeId, ParamId};

use axle_sema_kernel::graph::build::{BuiltCfg, Frontier, Shape, StructuredBuilder};
use axle_sema_kernel::relational::{DiffKey, MaxBound};

use super::cfg_types::{
    CallSiteRec, MaskRec, Payload, ProductRec, QuotientRec, SelectionRec, Shift,
};
use super::extract::{len_of_target, lvalue_term, self_alias_locals};
use super::field_barrier::WriteFacts;
use super::record::Rec;
use super::seed::{literal_step, seed_assign};
use crate::hir_analyses::relational::domain::decompose::{
    mask_operands, operand_affine, product_operand, quotient_operand, selection_operands, to_edge,
    Selection,
};
use crate::hir_analyses::relational::domain::terms::{KeyMap, Rel, Term};
use crate::hir_analyses::relational::interproc::size_ctx::SizeCtx;
use crate::hir_analyses::relational::invariant::InvEdge;
use shape::{alloc_class, place_field, place_of_binding, Mode};

/// The structured walker carrying the per-function build state.
pub(crate) struct Cfg<'a> {
    mode: Mode,
    /// The kernel driver, held for as long as Build is describing shapes.
    /// `None` in Stamp, which re-walks the identical HIR and assembles nothing.
    builder: Option<StructuredBuilder<Payload>>,
    /// The finished graph — every predecessor in it is in range because the
    /// builder minted all of them. What the solver reads.
    built: Option<BuiltCfg<Payload>>,
    /// The payload of the node currently being described — handed to the
    /// builder when the construct's shape is known, which is the only moment a
    /// node exists to attach it to.
    cur: Payload,
    pub(crate) keys: KeyMap,
    /// The interprocedural `ContainerSize` recognition context — length
    /// accessors plus size-effect summaries — threaded on the elision path;
    /// `None` for the invariant-verification build, which needs no
    /// container-size reasoning.
    size_ctx: Option<&'a SizeCtx<'a>>,
    /// The verified per-class invariants — threaded on the elision path so a
    /// construction `let v = new C()` seeds `C`'s invariant onto `v`'s
    /// place-rooted terms (the fresh instance satisfies it). `None` for the
    /// invariant-verification build (which is inferring them, not consuming).
    invariants: Option<&'a HashMap<axle_hir::TypeId, Vec<InvEdge>>>,
    /// The resolved call sites, lifted off the node payloads once the graph is
    /// finished — the interprocedural entry-fact query sites.
    call_sites: Vec<CallSiteRec>,
    /// `(container_size_key, ceiling)` — the largest value a container's logical
    /// size can take, read off the *return width* of its recognised `.size()`
    /// accessor: a size returned as `i32` cannot exceed `i32::MAX`. A type-level
    /// fact, so like the `κ0 − cs ≤ 0` floor it holds at every node.
    ///
    /// It is what turns an index bound by a container into a bound by a
    /// **constant**, which is the only thing that discharges the no-overflow side
    /// of the product transfer (`consume::close_products`).
    cs_caps: HashMap<u32, i128>,
    /// The recorded index accesses, in sequence order, lifted off the node
    /// payloads once the graph is finished.
    accesses: Vec<Rec>,
    access_ix: usize,
    bailed: bool,
    /// The receiver HIR nodes every one of whose recorded visits the solver
    /// proved in-bounds — the stamp drops such a node's guard. Keyed by node, not
    /// by sequence number, because one source node (a `for` update) is re-walked
    /// once per path it appears on and the guard may fall only when all of them
    /// proved it.
    elide_nodes: HashSet<HirNodeId>,
    /// Locals that may alias `self` (`let r = self`) — a call receiving one is a
    /// field barrier just as if it received `self`. Computed once per function.
    self_aliases: HashSet<u32>,
    /// The enclosing function's receiver (`self`), read off
    /// [`axle_hir::HirFunction::receiver_param`]. A `Param` is `self` only for
    /// this id — a `static fn`'s first parameter is an ordinary argument.
    receiver: Option<ParamId>,
    /// The stamped no-write proofs the field-barrier scan consults, so a call to a
    /// callee proven to write nothing does not kill the field relations. `None`
    /// keeps every call a barrier.
    write_facts: Option<WriteFacts<'a>>,
}

impl<'a> Cfg<'a> {
    pub(crate) fn new_build(size_ctx: Option<&'a SizeCtx<'a>>, receiver: Option<ParamId>) -> Self {
        Cfg {
            mode: Mode::Build,
            builder: Some(StructuredBuilder::new()),
            built: None,
            cur: Payload::default(),
            keys: KeyMap::new(),
            size_ctx,
            invariants: None,
            call_sites: Vec::new(),
            cs_caps: HashMap::new(),
            accesses: Vec::new(),
            access_ix: 0,
            bailed: false,
            elide_nodes: HashSet::new(),
            self_aliases: HashSet::new(),
            receiver,
            write_facts: None,
        }
    }

    /// Thread the stamped no-write proofs so a call to a callee proven to write
    /// nothing and free nothing is not a field barrier (the elision path only;
    /// the invariant-verification build keeps every barrier).
    pub(crate) fn set_write_facts(&mut self, write_facts: WriteFacts<'a>) {
        self.write_facts = Some(write_facts);
    }

    /// Thread the verified class invariants so a construction seeds them onto the
    /// constructed place (the elision path only).
    pub(crate) fn set_invariants(
        &mut self,
        invariants: &'a HashMap<axle_hir::TypeId, Vec<InvEdge>>,
    ) {
        self.invariants = Some(invariants);
    }

    pub(crate) fn walk(&mut self, body: &mut HirBlock) {
        self.access_ix = 0;
        // Barriers are recorded in Build only (Stamp re-walks the identical HIR
        // and touches no payload), so the self-alias set is needed only here.
        if self.mode.is_build() {
            self.self_aliases = self_alias_locals(body, self.receiver);
        }
        let tail = self.build_block(body, Frontier::entry(), None);
        if self.mode.is_build() {
            if let Some(b) = self.builder.as_mut() {
                b.record_exits(&tail);
            }
            self.finish();
        }
    }

    /// Record that `edge` holds with upper bound `limit` on every path.
    fn assume_edge(&mut self, edge: DiffKey, limit: i128) {
        self.cur.assume.push((edge, MaxBound { limit }));
    }

    /// Close the build: take the finished graph and give every record the id of
    /// the node it travelled with.
    fn finish(&mut self) {
        let Some(builder) = self.builder.take() else {
            return;
        };
        let mut built = builder.finish();
        for (node, p) in built.nodes_mut().iter_mut().enumerate() {
            for rec in mem::take(&mut p.accesses) {
                self.accesses.push(rec.at(node));
            }
            for call in mem::take(&mut p.calls) {
                self.call_sites.push(call.at(node));
            }
        }
        // The consumers read an access by its sequence number, so restoring
        // evaluation order here keeps that reading independent of how the
        // builder numbered the nodes.
        self.accesses.sort_by_key(|r| r.seq);
        self.built = Some(built);
    }

    pub(crate) fn begin_stamp(&mut self, elide: HashSet<usize>) {
        self.mode = Mode::Stamp;
        // One source node can be walked more than once — a `for` update runs on
        // the latch *and* on every `continue` — so one real check carries several
        // sequence numbers. Drop its guard only when *every* visit proved it: a
        // single unproven path means the check must survive, and an elision
        // written from one visit's proof would flip the guard on the paths that
        // proved nothing. `self.accesses` holds every visit's record from the
        // build, so the conjunction is exact.
        let mut seen: HashSet<HirNodeId> = HashSet::new();
        let mut unproven: HashSet<HirNodeId> = HashSet::new();
        for rec in &self.accesses {
            seen.insert(rec.hir_node);
            if !elide.contains(&rec.seq) {
                unproven.insert(rec.hir_node);
            }
        }
        self.elide_nodes = seen.difference(&unproven).copied().collect();
    }

    pub(crate) fn build_block(
        &mut self,
        block: &mut HirBlock,
        entry: Frontier,
        mut update: Option<&mut HirExpr>,
    ) -> Frontier {
        let mut cur = entry;
        for stmt in &mut block.stmts {
            if self.bailed {
                return cur;
            }
            cur = self.build_stmt(&mut stmt.kind, cur, update.as_deref_mut());
        }
        if let Some(tail) = block.result.as_mut() {
            self.spine(tail);
            self.note_writes(tail);
            self.seed_if_assign(tail);
            let payload = self.take_payload();
            cur = self.wire(&cur, Shape::Leaf { payload });
        }
        cur
    }

    /// Seed the equality / bound an `Assign` expression proves — shared by the
    /// statement and block-tail positions (a constructor's last field store is
    /// often the block's tail expression, not a statement).
    pub(crate) fn seed_if_assign(&mut self, e: &HirExpr) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let Some(target) = lvalue_term(&a.target, &self.self_aliases, self.receiver) {
                // An assignment expression is typed by its target.
                self.seed(target, e.ty.int_kind(), &a.value);
            }
        }
        if let Some((target, step)) = literal_step(e, self.receiver) {
            if let Some(target) = lvalue_term(target, &self.self_aliases, self.receiver) {
                self.shift(target, e.ty.int_kind(), step);
            }
        }
    }

    /// Record that `target` moved by `step`, so the solver shifts its bounds by
    /// the step rather than killing them with the write (Build only).
    ///
    /// Without an integer kind the sum's wrap is unknown, so nothing is recorded
    /// and the write kills the target's relations instead.
    fn shift(&mut self, target: Term, kind: Option<IntKind>, step: i128) {
        if !self.mode.is_build() || step == 0 {
            return;
        }
        let Some(kind) = kind else {
            return;
        };
        if matches!(target, Term::Field(_) | Term::Local(_) | Term::Param(_)) {
            if let Some(key) = self.keys.intern(target) {
                self.cur.shifts.push(Shift { key, step, kind });
            }
        }
    }

    /// Seed the difference facts `target = rhs` proves onto the node's assume set
    /// (Build only) — delegated to [`super::seed`]. A `target = X & self.<field>`
    /// additionally records a mask-fact the solver bounds once it proves the
    /// field non-negative (Stage 2).
    pub(crate) fn seed(&mut self, target: Term, target_kind: Option<IntKind>, rhs: &HirExpr) {
        if !self.mode.is_build() {
            return;
        }
        seed_assign(
            &mut self.keys,
            &mut self.cur.assume,
            target,
            rhs,
            self.receiver,
        );
        // A construction `v = new C()` seeds `C`'s verified class invariant onto
        // `v`'s place-rooted terms — the fresh instance satisfies it, and (unlike
        // `self`) a following method call on a local is not a self-field barrier,
        // so the fact persists to the access loop that reads `v.data[i]`.
        if let (Some(invariants), Some(place)) = (self.invariants, place_of_binding(target)) {
            if let Some(class) = alloc_class(rhs) {
                if let Some(edges) = invariants.get(&class) {
                    for &(hi, lo, c) in edges {
                        let rel = Rel {
                            hi: place_field(hi, place),
                            lo: place_field(lo, place),
                            c,
                        };
                        if let Some(edge) = to_edge(&mut self.keys, rel) {
                            self.cur.assume.push(edge);
                        }
                    }
                }
            }
        }
        if matches!(target, Term::Local(_) | Term::Param(_)) {
            for mask in mask_operands(rhs, self.receiver) {
                if let (Some(sk), Some(mk)) = (self.keys.intern(target), self.keys.intern(mask)) {
                    self.cur.masks.push(MaskRec { slot: sk, mask: mk });
                }
            }
            // A quotient `target = (base + off) / k` (positive literal `k`): record
            // the dividend so the solver bounds `0 <= target <= base + off` once it
            // proves `base + off >= 0` there — the sift-parent `parent = (i-1)/2 < i`.
            if let Some((base, off)) = quotient_operand(rhs, self.receiver) {
                if let (Some(tk), Some(bk)) = (self.keys.intern(target), self.keys.intern(base)) {
                    self.cur.quotients.push(QuotientRec {
                        target: tk,
                        base: bk,
                        offset: off,
                    });
                }
            }
            // A product `target = base * k + c` (`k >= 1`, `c >= 0`): record it so
            // the solver bounds `target >= base + c >= 0` once it proves the base
            // non-negative *and* non-overflowing — the sift-child `l = 2*i + 1`.
            if let Some((base, k, c)) = product_operand(rhs, self.receiver) {
                if let (Some(tk), Some(bk)) = (self.keys.intern(target), self.keys.intern(base)) {
                    self.cur.products.push(ProductRec {
                        target: tk,
                        base: bk,
                        scale: k,
                        offset: c,
                    });
                }
            }
            // A selection `target = a < b ? a : b` (or its maximum mirror).
            // Both effects come from one recognition: the edges that hold
            // unconditionally, and — for a minimum — the operand pair whose
            // `target >= 0` floor only the solved state can discharge.
            //
            // Both upper edges of a minimum hold at once — the ordinary join of
            // the arms can only say `target <= max(a, b)`, no difference edge. A
            // maximum is the mirror: `target >= a` is already one of its edges.
            if let Some((then_arm, else_arm, kind)) = selection_operands(rhs, self.receiver) {
                let pair = (
                    operand_affine(then_arm, self.receiver),
                    operand_affine(else_arm, self.receiver),
                );
                if let (Some((at, ao)), Some((bt, bo))) = pair {
                    if let (Some(tk), Some(ak), Some(bk)) = (
                        self.keys.intern(target),
                        self.keys.intern(at),
                        self.keys.intern(bt),
                    ) {
                        match kind {
                            Selection::Min => {
                                self.assume_edge(DiffKey::new(tk, ak), ao);
                                self.assume_edge(DiffKey::new(tk, bk), bo);
                                // The floor is `>= 0` only for a bare pair: an
                                // offset would make it `>= min(ao, bo)`, a
                                // different (and unneeded) fact.
                                if ao == 0 && bo == 0 {
                                    self.cur.selections.push(SelectionRec {
                                        target: tk,
                                        then_arm: ak,
                                        else_arm: bk,
                                    });
                                }
                            }
                            Selection::Max => {
                                self.assume_edge(DiffKey::new(ak, tk), -ao);
                                self.assume_edge(DiffKey::new(bk, tk), -bo);
                            }
                        }
                    }
                }
            }

            // A genuine rebind `target = <other affine term>` (`i = parent`, `i =
            // size`) — never a self-shift (`i = i - 1`, handled by `shifts`): mark
            // `target` for *elimination* so a bound held only transitively through its
            // old value is composed into a direct edge before the write's kill drops
            // it, instead of the rebind severing the chain and keeping the check.
            if let Some((t, _)) = operand_affine(rhs, self.receiver) {
                if t != target {
                    if let Some(k) = self.keys.intern(target) {
                        self.cur.projects.push(k);
                    }
                }
            }
        }
        // A self-referential `x = x + c` records a shift-fact so the solver moves
        // `x`'s bounds by `c` rather than killing them; a bound re-tightened each
        // round survives the kernel's delayed-widening fixpoint.
        if let Some((t, off)) = operand_affine(rhs, self.receiver) {
            if t == target {
                self.shift(target, target_kind, off);
            }
        }
        // Rebinding a **field** buffer retires its length term; composing it away
        // (not merely forgetting it) is what keeps the bound on `__growTo`'s copy.
        // Field only — projecting a fresh local's length would destroy the alias
        // equality the binding just established.
        if matches!(target, Term::Field(_) | Term::PlaceField(_, _)) {
            if let Some(k) = len_of_target(target).and_then(|t| self.keys.intern(t)) {
                self.cur.projects.push(k);
            }
            // The field itself, for the same reason: killing `cap` without
            // composing it first drops the middle of the rehash copy loop's
            // chain (`oldSlot < oldCap == cap == keys.length`).
            //
            // Not on a self-shift (`self.len = self.len + 1`): `shifts` moves
            // such a bound by the offset instead of killing it, and projecting
            // would compose against a value the shift is about to redefine.
            let shifts_itself =
                operand_affine(rhs, self.receiver).is_some_and(|(t, _)| t == target);
            if !shifts_itself {
                if let Some(k) = self.keys.intern(target) {
                    self.cur.projects.push(k);
                }
            }
        }
    }
}
