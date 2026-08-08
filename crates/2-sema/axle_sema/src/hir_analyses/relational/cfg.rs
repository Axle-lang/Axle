//! Structured-HIR → constraint-CFG builder for the relational bounds pass.
//!
//! A single structured walk of a function body assembles a block-granularity
//! control-flow graph (kernel [`CfgGraph`]) whose nodes carry the relational
//! *payload*: the difference edges a branch **assumes** (its guard, polarised
//! per edge), the bindings a node **writes** (which invalidate every relation
//! naming them), and the index accesses it performs (the stamp sites).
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
//! `continue` (a `break` edges the frontier to the loop's exit-join, a
//! `continue` to its header — see [`Cfg::build_stmt`]); any other statement
//! bails the whole function (every guard stays `Checked`). A write
//! anywhere in a node's statement invalidates the written binding (over-kill is
//! safe — it only keeps a check). Sibling builders:
//! [`crate::hir_analyses::bounds_redundancy::scan`] /
//! [`crate::hir_passes::drop_insertion::local_cfg`] — keep the control-flow
//! modelling in step.

pub(super) mod expr;
pub(super) mod shape;
pub(super) mod stmt;

use axle_hir::{HirBlock, HirExpr, HirExprKind};
use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::hir_analyses::relational::cfg::shape::{
    alloc_class, place_field, place_of_binding, Mode,
};
use crate::hir_analyses::relational::cfg_types::Payload;
use crate::hir_analyses::relational::decompose::{
    decompose, mask_field_operand, operand_affine, product_operand, quotient_operand, to_edge,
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
    graph: CfgGraph<()>,
    pub(super) keys: KeyMap,
    payloads: Vec<Payload>,
    /// Per-node: `true` when the node's statement contains a call, which may
    /// mutate `self`'s fields — every `Field`/`FieldLen` relation is killed
    /// there (the invariant, if any, is re-injected in the consumer).
    has_call: Vec<bool>,
    /// Per-node: `true` when the node contains **any** call — the barrier that
    /// forgets every `ContainerSize` term (a container may be mutated through an
    /// alias), the recorded per-arg `size_effects` then re-asserting the refined
    /// ones. Present only when a [`SizeCtx`] is threaded (the elision path).
    cs_barrier: Vec<bool>,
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
    /// The resolved call sites (only recorded when a [`SizeCtx`] is threaded) —
    /// the interprocedural entry-fact queries each site's in-state.
    call_sites: Vec<crate::hir_analyses::relational::cfg_types::CallSiteRec>,
    /// `(container_size_key, ceiling)` — the largest value a container's logical
    /// size can take, read off the *return width* of its recognised `.size()`
    /// accessor: a size returned as `i32` cannot exceed `i32::MAX`. A type-level
    /// fact, so like the `κ0 − cs ≤ 0` floor it holds at every node.
    ///
    /// It is what turns an index bound by a container into a bound by a
    /// **constant**, which is the only thing that discharges the no-overflow side
    /// of the product transfer (`consume::close_products`).
    cs_caps: std::collections::HashMap<u32, i128>,
    /// The enclosing loops' `(header, exit-join)` node ids — a `break` edges to
    /// the innermost exit, a `continue` to the innermost header. Pushed on loop
    /// entry, popped on exit, so the stack names the target of each jump.
    loops: Vec<(usize, usize)>,
    /// Nodes with no successor — every `return` and the body's fallthrough
    /// tail. A class invariant must hold at each of these.
    exits: Vec<usize>,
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
            graph: CfgGraph::new(),
            keys: KeyMap::new(),
            payloads: Vec::new(),
            has_call: Vec::new(),
            cs_barrier: Vec::new(),
            size_ctx,
            invariants: None,
            call_sites: Vec::new(),
            cs_caps: std::collections::HashMap::new(),
            loops: Vec::new(),
            exits: Vec::new(),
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

    /// Per-node "contains any call" flags — where every `ContainerSize` term is
    /// forgotten (before the refined re-assertion).
    pub(super) fn cs_barrier(&self) -> &[bool] {
        &self.cs_barrier
    }

    /// Per-node "contains a call" flags (fields killed there).
    pub(super) fn has_call(&self) -> &[bool] {
        &self.has_call
    }

    /// The exit nodes (returns + fallthrough tail).
    pub(super) fn exits(&self) -> &[usize] {
        &self.exits
    }

    /// The resolved call sites recorded during the build (empty without a
    /// [`SizeCtx`]) — the interprocedural entry-fact query sites.
    pub(super) fn call_sites(&self) -> &[crate::hir_analyses::relational::cfg_types::CallSiteRec] {
        &self.call_sites
    }

    /// `(container_size_key, ceiling)` for every container whose `.size()`
    /// accessor's return width caps it — the type-level upper bound the flow
    /// re-injects at every node beside the `cs ≥ 0` floor.
    pub(super) fn cs_caps(&self) -> &std::collections::HashMap<u32, i128> {
        &self.cs_caps
    }

    pub(super) fn walk(&mut self, body: &mut HirBlock) {
        self.access_ix = 0;
        // Barriers are recorded in Build only (Stamp re-walks the identical HIR
        // and touches no payload), so the self-alias set is needed only here.
        if let Mode::Build = self.mode {
            self.self_aliases = self_alias_locals(body);
        }
        let tail = self.build_block(body, Vec::new());
        if let Mode::Build = self.mode {
            self.exits.extend(tail);
        }
    }

    pub(super) fn bailed(&self) -> bool {
        self.bailed
    }

    pub(super) fn preds(&self) -> &[Vec<usize>] {
        self.graph.preds()
    }

    pub(super) fn payloads(&self) -> &[Payload] {
        &self.payloads
    }

    /// The bare-binding keys that face a length / size bound — the index /
    /// counter side of an `idx < len` relation — closed under the counter
    /// arithmetic that carries such a bound. Seeded from every binding that
    /// appears opposite a [`crate::hir_analyses::relational::terms::KeyMap::bound_keys`]
    /// term in a guard (`idx − len ≤ c`) or is the target / base of a quotient
    /// (`parent = (i-1)/2`) or a self-shift, then propagated across binding↔binding
    /// equalities (a rebind `i = parent`, a `let i = size`). The loop-header merge
    /// pins each `idx − bound` relation over *this* set (plus the bound + κ0 keys)
    /// so a transitive `parent < len` survives the sparse join — restricted to the
    /// counter-carried bindings, not an all-locals close-over (the perf trap a
    /// whole-binding subgraph is on a function with many locals).
    pub(super) fn index_keys(&self) -> Vec<u32> {
        use std::collections::HashSet;
        let bound: HashSet<u32> = self.keys.bound_keys().into_iter().collect();
        if bound.is_empty() {
            return Vec::new();
        }
        let bindings: HashSet<u32> = self.keys.binding_keys().into_iter().collect();
        let mut out: HashSet<u32> = HashSet::new();
        // Seed: bindings guarded against a bound term, and every counter that
        // produces / feeds a quotient or a self-shift.
        for p in &self.payloads {
            for &(dk, _) in &p.assume {
                if bound.contains(&dk.lo) && bindings.contains(&dk.hi) {
                    out.insert(dk.hi);
                }
                if bound.contains(&dk.hi) && bindings.contains(&dk.lo) {
                    out.insert(dk.lo);
                }
            }
            for &(target, base, _) in &p.quotients {
                out.insert(target);
                out.insert(base);
            }
            // A product's two ends carry each other's bound exactly as a
            // quotient's do — the sift-child index and its counter.
            for &(target, base, _, _) in &p.products {
                out.insert(target);
                out.insert(base);
            }
            for &(k, _) in &p.shifts {
                if bindings.contains(&k) {
                    out.insert(k);
                }
            }
        }
        // Propagate across binding↔binding equalities (a `let i = size` seed, a
        // rebind `i = parent`): if one side carries a bound, so does the other.
        // Bounded by the binding count, terminates when no new key is added.
        loop {
            let mut added = false;
            for p in &self.payloads {
                for &(dk, _) in &p.assume {
                    if bindings.contains(&dk.hi) && bindings.contains(&dk.lo) {
                        if out.contains(&dk.hi) && out.insert(dk.lo) {
                            added = true;
                        }
                        if out.contains(&dk.lo) && out.insert(dk.hi) {
                            added = true;
                        }
                    }
                }
            }
            if !added {
                break;
            }
        }
        out.into_iter().collect()
    }

    pub(super) fn accesses(&self) -> &[Rec] {
        &self.accesses
    }

    pub(super) fn begin_stamp(&mut self, elide: std::collections::HashSet<usize>) {
        self.mode = Mode::Stamp;
        self.elide = elide;
    }

    /// Push a CFG node with `preds`, returning its id (Build); Stamp needs no
    /// graph and returns a dummy the recorder ignores.
    pub(super) fn node(&mut self, preds: &[usize]) -> usize {
        match self.mode {
            // A refused node means a predecessor was never pushed. Bailing
            // keeps the side tables in lockstep with the graph and discharges
            // nothing, so every guard this pass could have elided survives.
            Mode::Build => match self.graph.push((), preds) {
                Ok(id) => {
                    debug_assert_eq!(id, self.payloads.len());
                    self.payloads.push(Payload::default());
                    self.has_call.push(false);
                    self.cs_barrier.push(false);
                    id
                }
                Err(_) => {
                    self.bailed = true;
                    0
                }
            },
            Mode::Stamp => 0,
        }
    }

    /// A synthetic assume-node carrying a branch's polarised guard.
    pub(super) fn assume_node(&mut self, cond: &HirExpr, truth: bool, pred: usize) -> usize {
        let n = self.node(&[pred]);
        if let Mode::Build = self.mode {
            let mut rels: Vec<Rel> = Vec::new();
            decompose(cond, truth, &mut rels);
            for r in rels {
                if let Some(edge) = to_edge(&mut self.keys, r) {
                    self.payloads[n].assume.push(edge);
                }
            }
            // Seed the `ContainerSize` edges a `i < recv.size()` guard proves.
            if let Some(ctx) = self.size_ctx {
                let mut seeds = Vec::new();
                ctx.guard_seeds(cond, truth, &mut self.keys, &mut seeds);
                self.payloads[n].assume.extend(seeds);
            }
        }
        n
    }

    pub(super) fn build_block(&mut self, block: &mut HirBlock, entry: Vec<usize>) -> Vec<usize> {
        let mut cur = entry;
        for stmt in &mut block.stmts {
            if self.bailed {
                return cur;
            }
            cur = self.build_stmt(&mut stmt.kind, cur);
        }
        if let Some(tail) = block.result.as_mut() {
            let n = self.node(&cur);
            self.spine(tail, n);
            self.note_writes(tail, n);
            self.seed_if_assign(n, tail);
            cur = vec![n];
        }
        cur
    }

    /// Seed the equality / bound an `Assign` expression proves — shared by the
    /// statement and block-tail positions (a constructor's last field store is
    /// often the block's tail expression, not a statement).
    pub(super) fn seed_if_assign(&mut self, node: usize, e: &HirExpr) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let Some(target) = lvalue_term(&a.target, &self.self_aliases) {
                self.seed(node, target, &a.value);
            }
        }
    }

    /// Seed the difference facts `target = rhs` proves onto `node`'s assume set
    /// (Build only) — delegated to [`crate::hir_analyses::relational::seed`]. A `target = X & self.<field>`
    /// additionally records a mask-fact the solver bounds once it proves the
    /// field non-negative (Stage 2).
    pub(super) fn seed(&mut self, node: usize, target: Term, rhs: &HirExpr) {
        if !matches!(self.mode, Mode::Build) {
            return;
        }
        seed_assign(&mut self.keys, &mut self.payloads[node].assume, target, rhs);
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
                            self.payloads[node].assume.push(edge);
                        }
                    }
                }
            }
        }
        if matches!(target, Term::Local(_) | Term::Param(_)) {
            if let Some(mask) = mask_field_operand(rhs) {
                if let (Some(sk), Some(mk)) = (self.keys.intern(target), self.keys.intern(mask)) {
                    self.payloads[node].masks.push((sk, mk));
                }
            }
            // A quotient `target = (base + off) / k` (positive literal `k`): record
            // the dividend so the solver bounds `0 <= target <= base + off` once it
            // proves `base + off >= 0` there — the sift-parent `parent = (i-1)/2 < i`.
            if let Some((base, off)) = quotient_operand(rhs) {
                if let (Some(tk), Some(bk)) = (self.keys.intern(target), self.keys.intern(base)) {
                    self.payloads[node].quotients.push((tk, bk, off as i128));
                }
            }
            // A product `target = base * k + c` (`k >= 1`, `c >= 0`): record it so
            // the solver bounds `target >= base + c >= 0` once it proves the base
            // non-negative *and* non-overflowing — the sift-child `l = 2*i + 1`.
            if let Some((base, k, c)) = product_operand(rhs) {
                if let (Some(tk), Some(bk)) = (self.keys.intern(target), self.keys.intern(base)) {
                    self.payloads[node].products.push((tk, bk, k, c));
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
                        self.payloads[node].projects.push(k);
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
                        self.payloads[node].shifts.push((k, off as i128));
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
                self.payloads[node].projects.push(k);
            }
        }
    }
}
