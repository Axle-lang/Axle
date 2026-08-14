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
//! The `if` / `while` / nested-block control flow is modelled, plus `break` /
//! `continue` (the builder edges a `break` at the loop's exit join and a
//! `continue` at its header); any other statement bails the whole function
//! (every guard stays `Checked`). A write anywhere in a node's statement
//! invalidates the written binding (over-kill is safe — it only keeps a check).
//!
//! A shape the builder refuses to wire bails too, because a dropped edge is not
//! a benign loss here: it removes a predecessor, hence a `meet`, and for a
//! must-analysis fewer merges give a *more precise* state — more facts
//! "proven". A lost latch makes the loop read as straight-line code, nothing
//! widens at the header, and a bound that breaks on the second iteration is
//! taken as holding on every one.

pub(super) mod expr;
mod queries;
pub(super) mod shape;
pub(super) mod stmt;
#[cfg(test)]
mod tests;
mod wire;

use axle_hir::{HirBlock, HirExpr, HirExprKind};
use axle_sema_kernel::graph::build::{BuiltCfg, Frontier, Shape, StructuredBuilder};
use axle_sema_kernel::relational::{DiffKey, MaxBound};

use crate::hir_analyses::relational::cfg::shape::{
    alloc_class, place_field, place_of_binding, Mode,
};
use crate::hir_analyses::relational::cfg_types::{CallSiteRec, Payload};
use crate::hir_analyses::relational::decompose::{
    mask_operands, operand_affine, product_operand, quotient_operand, selection_operands, to_edge,
    Selection,
};
use crate::hir_analyses::relational::extract::len_of_target;
use crate::hir_analyses::relational::extract::{lvalue_term, self_alias_locals};
use crate::hir_analyses::relational::record::Rec;
use crate::hir_analyses::relational::seed::seed_assign;
use crate::hir_analyses::relational::size_ctx::SizeCtx;
use crate::hir_analyses::relational::terms::{KeyMap, Rel, Term};

/// The structured walker carrying the per-function build state.
pub(super) struct Cfg<'a> {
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
    pub(super) keys: KeyMap,
    /// The interprocedural `ContainerSize` recognition context — length
    /// accessors plus size-effect summaries — threaded on the elision path;
    /// `None` for the invariant-verification build, which needs no
    /// container-size reasoning.
    size_ctx: Option<&'a SizeCtx<'a>>,
    /// The verified per-class invariants — threaded on the elision path so a
    /// construction `let v = new C()` seeds `C`'s invariant onto `v`'s
    /// place-rooted terms (the fresh instance satisfies it). `None` for the
    /// invariant-verification build (which is inferring them, not consuming).
    invariants: Option<
        &'a std::collections::HashMap<
            axle_hir::TypeId,
            Vec<crate::hir_analyses::relational::invariant::InvEdge>,
        >,
    >,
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
    cs_caps: std::collections::HashMap<u32, i128>,
    /// The recorded index accesses, in sequence order, lifted off the node
    /// payloads once the graph is finished.
    accesses: Vec<Rec>,
    access_ix: usize,
    bailed: bool,
    elide: std::collections::HashSet<usize>,
    /// Locals that may alias `self` (`let r = self`) — a call receiving one is a
    /// field barrier just as if it received `self`. Computed once per function.
    self_aliases: std::collections::HashSet<u32>,
}

impl<'a> Cfg<'a> {
    pub(super) fn new_build(size_ctx: Option<&'a SizeCtx<'a>>) -> Self {
        Cfg {
            mode: Mode::Build,
            builder: Some(StructuredBuilder::new()),
            built: None,
            cur: Payload::default(),
            keys: KeyMap::new(),
            size_ctx,
            invariants: None,
            call_sites: Vec::new(),
            cs_caps: std::collections::HashMap::new(),
            accesses: Vec::new(),
            access_ix: 0,
            bailed: false,
            elide: std::collections::HashSet::new(),
            self_aliases: std::collections::HashSet::new(),
        }
    }

    /// Thread the verified class invariants so a construction seeds them onto the
    /// constructed place (the elision path only).
    pub(super) fn set_invariants(
        &mut self,
        invariants: &'a std::collections::HashMap<
            axle_hir::TypeId,
            Vec<crate::hir_analyses::relational::invariant::InvEdge>,
        >,
    ) {
        self.invariants = Some(invariants);
    }

    pub(super) fn walk(&mut self, body: &mut HirBlock) {
        self.access_ix = 0;
        // Barriers are recorded in Build only (Stamp re-walks the identical HIR
        // and touches no payload), so the self-alias set is needed only here.
        if let Mode::Build = self.mode {
            self.self_aliases = self_alias_locals(body);
        }
        let tail = self.build_block(body, Frontier::entry());
        if let Mode::Build = self.mode {
            if let Some(b) = self.builder.as_mut() {
                b.record_exits(&tail);
            }
            self.finish();
        }
    }

    /// Close the build: take the finished graph and give every record the id of
    /// the node it travelled with.
    fn finish(&mut self) {
        let Some(builder) = self.builder.take() else {
            return;
        };
        let mut built = builder.finish();
        for (node, p) in built.nodes_mut().iter_mut().enumerate() {
            for rec in std::mem::take(&mut p.accesses) {
                self.accesses.push(rec.at(node));
            }
            for call in std::mem::take(&mut p.calls) {
                self.call_sites.push(CallSiteRec {
                    node,
                    hir_node: call.hir_node,
                    callee: call.callee,
                    args: call.args,
                    recv_fields: call.recv_fields,
                });
            }
        }
        // The consumers read an access by its sequence number, so restoring
        // evaluation order here keeps that reading independent of how the
        // builder numbered the nodes.
        self.accesses.sort_by_key(|r| r.seq);
        self.built = Some(built);
    }

    pub(super) fn begin_stamp(&mut self, elide: std::collections::HashSet<usize>) {
        self.mode = Mode::Stamp;
        self.elide = elide;
    }

    pub(super) fn build_block(&mut self, block: &mut HirBlock, entry: Frontier) -> Frontier {
        let mut cur = entry;
        for stmt in &mut block.stmts {
            if self.bailed {
                return cur;
            }
            cur = self.build_stmt(&mut stmt.kind, cur);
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
    pub(super) fn seed_if_assign(&mut self, e: &HirExpr) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let Some(target) = lvalue_term(&a.target, &self.self_aliases) {
                self.seed(target, &a.value);
            }
        }
    }

    /// Seed the difference facts `target = rhs` proves onto the node's assume set
    /// (Build only) — delegated to [`crate::hir_analyses::relational::seed`]. A `target = X & self.<field>`
    /// additionally records a mask-fact the solver bounds once it proves the
    /// field non-negative (Stage 2).
    pub(super) fn seed(&mut self, target: Term, rhs: &HirExpr) {
        if !matches!(self.mode, Mode::Build) {
            return;
        }
        seed_assign(&mut self.keys, &mut self.cur.assume, target, rhs);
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
            for mask in mask_operands(rhs) {
                if let (Some(sk), Some(mk)) = (self.keys.intern(target), self.keys.intern(mask)) {
                    self.cur.masks.push((sk, mk));
                }
            }
            // A quotient `target = (base + off) / k` (positive literal `k`): record
            // the dividend so the solver bounds `0 <= target <= base + off` once it
            // proves `base + off >= 0` there — the sift-parent `parent = (i-1)/2 < i`.
            if let Some((base, off)) = quotient_operand(rhs) {
                if let (Some(tk), Some(bk)) = (self.keys.intern(target), self.keys.intern(base)) {
                    self.cur.quotients.push((tk, bk, off as i128));
                }
            }
            // A product `target = base * k + c` (`k >= 1`, `c >= 0`): record it so
            // the solver bounds `target >= base + c >= 0` once it proves the base
            // non-negative *and* non-overflowing — the sift-child `l = 2*i + 1`.
            if let Some((base, k, c)) = product_operand(rhs) {
                if let (Some(tk), Some(bk)) = (self.keys.intern(target), self.keys.intern(base)) {
                    self.cur.products.push((tk, bk, k, c));
                }
            }
            // A selection `target = a < b ? a : b` (or its maximum mirror).
            // Both effects come from one recognition: the edges that hold
            // unconditionally, and — for a minimum — the operand pair whose
            // `target >= 0` floor only the solved state can discharge.
            //
            // The upper edges of a minimum are `target <= a` AND `target <= b`,
            // both true at once, which is the whole point: the ordinary join of
            // the two arms can only say `target <= max(a, b)`, a bound no
            // difference edge names. A maximum is the mirror, and needs no
            // floor step — `target >= a` is already one of its own edges.
            if let Some((then_arm, else_arm, kind)) = selection_operands(rhs) {
                let pair = (operand_affine(then_arm), operand_affine(else_arm));
                if let (Some((at, ao)), Some((bt, bo))) = pair {
                    if let (Some(tk), Some(ak), Some(bk)) = (
                        self.keys.intern(target),
                        self.keys.intern(at),
                        self.keys.intern(bt),
                    ) {
                        let (ao, bo) = (ao as i128, bo as i128);
                        match kind {
                            Selection::Min => {
                                self.cur.assume.push((DiffKey::new(tk, ak), MaxBound(ao)));
                                self.cur.assume.push((DiffKey::new(tk, bk), MaxBound(bo)));
                                // The floor is `>= 0` only for a bare pair: an
                                // offset would make it `>= min(ao, bo)`, a
                                // different (and unneeded) fact.
                                if ao == 0 && bo == 0 {
                                    self.cur.selections.push((tk, ak, bk));
                                }
                            }
                            Selection::Max => {
                                self.cur.assume.push((DiffKey::new(ak, tk), MaxBound(-ao)));
                                self.cur.assume.push((DiffKey::new(bk, tk), MaxBound(-bo)));
                            }
                        }
                    }
                }
            }

            // A genuine rebind `target = <other affine term>` (`i = parent`, `i =
            // size`) — never a self-shift (`i = i - 1`, handled by `shifts`): mark
            // `target` for *elimination* so a bound held only transitively through
            // its old value (`parent <= i <= len`) is composed into a direct edge
            // (`parent <= len`) before the write's kill drops it. Without this the
            // sift-loop counter's rebind severs the `parent -> i -> len` chain and
            // the access keeps its check (the per-statement CFG-granularity wall).
            if let Some((t, _)) = operand_affine(rhs) {
                if t != target {
                    if let Some(k) = self.keys.intern(target) {
                        self.cur.projects.push(k);
                    }
                }
            }
        }
        // A self-referential `x = x + c` (a field `self.len`, or a loop counter
        // `hsize`): record a shift-fact so the solver moves `x`'s bounds by `c`
        // (`len < cap` becomes `len + 1 <= cap`; `hsize < CS(heap)` becomes
        // `hsize <= CS(heap)`) rather than killing them. A counter bounded only by
        // a constant shift-loosens toward ⊤ each iteration — sound and now
        // terminating: the kernel's delayed-widening fixpoint drops such a
        // loosening bound to ⊤, while a bound re-tightened each round (a
        // `ContainerSize`-carried invariant) survives. Before widening this had to
        // be field-only, or the counter never converged.
        if matches!(target, Term::Field(_) | Term::Local(_) | Term::Param(_)) {
            if let Some((t, off)) = operand_affine(rhs) {
                if t == target && off != 0 {
                    if let Some(k) = self.keys.intern(target) {
                        self.cur.shifts.push((k, off as i128));
                    }
                }
            }
        }
        // Rebinding a **field** buffer also retires its length term, and
        // that term is load-bearing transitively: the bound on `__growTo`'s
        // copy exists only as `len <= cap <= data.length == oldData.length`,
        // a chain through `data.length` that the rebind forgets. Eliminating
        // it first composes `len <= oldData.length` into a direct edge, so
        // the surviving name keeps the bound the retired one carried.
        //
        // A **field** only, deliberately. A field always has a prior value,
        // so rebinding it retires a buffer. A fresh local (`let oldData =
        // self.data`) has none — projecting its length there would eliminate
        // the very alias equality that binding just established, which is
        // how this read stayed checked through an earlier attempt.
        //
        // Elimination is exact for one variable and only ever adds true
        // edges, so projecting a term that was about to be dropped cannot
        // introduce a relation that did not hold.
        if matches!(target, Term::Field(_) | Term::PlaceField(_, _)) {
            if let Some(k) = len_of_target(target).and_then(|t| self.keys.intern(t)) {
                self.cur.projects.push(k);
            }
            // The field itself, for the same reason. A rebind of `self.cap`
            // severs every chain routed through it, and the rehash copy loop is
            // one: its bound is `oldSlot < oldCap == cap == keys.length`, taken
            // into locals before `self.cap = newCap` replaces both ends. Killing
            // `cap` without eliminating it first drops the middle of that chain.
            //
            // Not on a self-shift (`self.len = self.len + 1`): `shifts` moves
            // such a bound by the offset instead of killing it, and projecting
            // would compose against a value the shift is about to redefine.
            let shifts_itself = operand_affine(rhs).is_some_and(|(t, _)| t == target);
            if !shifts_itself {
                if let Some(k) = self.keys.intern(target) {
                    self.cur.projects.push(k);
                }
            }
        }
    }
}
