//! Building the analysis units — one per function whose body is worth solving,
//! with everything it may assume at entry.
//!
//! Split from the pass entry so its phase sequence stays the pipeline it
//! describes, and the question *which bodies are analysed, and under what
//! assumptions* reads on its own. Two decisions live here and both are about
//! **cost**, never soundness: which tier a function belongs to, and whether
//! seeding a class invariant onto a place can pay for itself.

use std::collections::HashMap;

use axle_hir::{visitor, HirExprKind, HirProgram};

use super::nonneg;
use crate::hir_analyses::relational::domain::decompose;
use crate::hir_analyses::relational::domain::terms;
use crate::hir_analyses::relational::domain::ty_facts;
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::graph::field_barrier::WriteFacts;
use crate::hir_analyses::relational::interproc::size_ctx;
use crate::hir_analyses::relational::interproc::whole_program;
use crate::hir_analyses::relational::invariant;
use crate::hir_analyses::relational::invariant::place_inv;

/// Which tier of the analysis a function belongs to. Split on **cost**, never on
/// soundness: proposing whole-program candidates for the many methods a container
/// instantiation brings pushes a program past the candidate budget, at which
/// point the fixpoint drops every candidate and the caller's own facts fall with
/// them. A container method needs nothing global anyway.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tier {
    /// Takes part in the whole-program greatest fixpoint.
    WholeProgram,
    /// Solved alone, under no assumption — a body reconstructed from a
    /// precompiled generic body.
    Local,
}

impl Tier {
    pub(crate) fn of(f: &axle_hir::HirFunction) -> Self {
        if f.carried_body {
            Tier::Local
        } else {
            Tier::WholeProgram
        }
    }
}
/// Prepare one analysis unit per eligible function: its CFG (built from a clone
/// of the body), its non-negativity witnesses, and the class invariants
/// instantiated onto `self` and onto every parameter of a verified class.
pub(crate) fn build_units<'a>(
    program: &HirProgram,
    size_ctx: &'a size_ctx::SizeCtx<'a>,
    invariants: &'a HashMap<axle_hir::TypeId, Vec<invariant::InvEdge>>,
    helper_preconditions: &invariant::HelperPreconditions,
    write_facts: WriteFacts<'a>,
    tier: Tier,
) -> Vec<whole_program::Unit<'a>> {
    let mut units = Vec::new();
    for f in program.iter_source_functions() {
        // A template body is never emitted — only its monomorphised instances
        // are — so stamping an elision on it reaches no machine code and the
        // whole solve is waste.
        if tier != Tier::of(f) {
            continue;
        }
        let reaches_place_fields = indexes_a_place_field(&f.body, f.receiver_param());
        let mut scan = Cfg::new_build(Some(size_ctx), f.receiver_param());
        // The stamped no-write proofs — a call to a callee proven to write and free
        // nothing cannot rebind a field, so it does not kill the field relations.
        scan.set_write_facts(write_facts);
        // Thread the verified invariants so a `let v = new C()` seeds `C`'s invariant
        // onto `v`'s place-rooted terms; a later mutation drops it through the ordinary
        // write / call-barrier kills, so a broken invariant is never trusted
        // (locked by `relational_placefield_local_reassign_traps`).
        if reaches_place_fields {
            scan.set_invariants(invariants);
        }
        let mut body = f.body.clone();
        scan.walk(&mut body);
        // Proceed when there is a raw `arr[i]` access to elide OR a `recv.get(i)`
        // / `recv.set(i, v)` call site to harvest for the fault bridge.
        if scan.bailed() || (scan.accesses().is_empty() && scan.call_sites().is_empty()) {
            continue;
        }
        // The lower-bound witness: the literal-seed non-negatives stamped by
        // `index_signedness` (read, not recomputed — the stamped proof demotes any
        // written local, so it misses `let i=0; i=i+1` or `h % cap`) plus the richer
        // set; only a body kept as a unit needs it.
        let mut nonneg = f.nonneg_locals.clone();
        nonneg.extend(nonneg::nonneg_locals(&f.body));
        units.push(whole_program::Unit {
            fid: f.id,
            name: f.name.clone(),
            inv: entry_facts_of(f, invariants, helper_preconditions, reaches_place_fields),
            param_count: f.params.len(),
            sealed: whole_program::SealState::default(),
            scan,
            nonneg,
        });
    }
    units
}
/// Everything `f` may assume at entry: the class invariants in force inside it,
/// plus — when `f` is a grow helper — the precondition its call sites all
/// establish. Both are already verified; this is where they meet the solve that
/// consumes them.
fn entry_facts_of(
    f: &axle_hir::HirFunction,
    invariants: &HashMap<axle_hir::TypeId, Vec<invariant::InvEdge>>,
    helper_preconditions: &invariant::HelperPreconditions,
    reaches_param_fields: bool,
) -> Vec<invariant::InvEdge> {
    let mut all = instantiated_invariants(f, invariants, reaches_param_fields);
    if let Some(pre) = helper_preconditions.get(&f.id) {
        all.extend(pre.iter().copied());
    }
    all
}
/// The class invariants in force inside `f`: its own class's over `self`-rooted
/// `Field` terms, plus every parameter's class invariant translated onto that
/// parameter's place-rooted terms.
///
/// Universality: `arr.data[i]` discharges from `arr.count <= arr.data.length`
/// exactly as `self.data[i]` does. A parameter is a valid instance (it went
/// through the class's constructor + methods), so its class invariant holds at
/// entry.
fn instantiated_invariants(
    f: &axle_hir::HirFunction,
    invariants: &HashMap<axle_hir::TypeId, Vec<invariant::InvEdge>>,
    reaches_param_fields: bool,
) -> Vec<invariant::InvEdge> {
    // The class's own invariant is stated over `self`-rooted `Field` terms, so it
    // is in force only in a function that *has* a receiver. A `static fn`'s
    // `class()` is `Some` too, but it has no `self`, so its `Param(0)` is an
    // ordinary object whose fields are place-rooted — seeding the self invariant
    // there would hand that object `self`'s bounds.
    let recv = f.receiver_param();
    let mut all: Vec<invariant::InvEdge> = if recv.is_some() {
        f.kind
            .class()
            .and_then(|c| invariants.get(&c))
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .to_vec()
    } else {
        Vec::new()
    };
    for p in f.params.iter().filter(|_| reaches_param_fields) {
        // The receiver's fields are the self-rooted `Field` terms already seeded
        // above; every other parameter (and every parameter of a receiver-less
        // function) is a place-rooted instance.
        if recv == Some(p.id) {
            continue;
        }
        let Some(edges) = ty_facts::class_of(&p.ty).and_then(|c| invariants.get(&c)) else {
            continue;
        };
        // Keyed by `ParamId.0`, the same identity every other producer and
        // consumer of a param-rooted `Place` speaks — the receiver comparison just
        // above already speaks in ids, so a positional key here would spell one
        // identity two ways.
        let place = terms::Place::Param(p.id.0);
        all.extend(
            edges
                .iter()
                .map(|&e| place_inv::place_invariant_edge(e, place)),
        );
    }
    all
}
/// Does `body` index **through a place into one of its buffer fields**
/// (`v.data[i]`) — the only shape a class invariant instantiated onto that place
/// can discharge? A purely syntactic pre-check, so it can run before the CFG is
/// built.
///
/// It gates both instantiations, onto a constructed local's place and onto a
/// parameter's, because the edges it withholds are not free: they thicken the
/// state the whole-program fixpoint re-solves every round, and a body that only
/// calls methods on its container (`v.get(i)`) never names `v.data`, so they
/// bound nothing. `dijkstra_heap`'s `main` is the shape.
fn indexes_a_place_field(body: &axle_hir::HirBlock, recv: Option<axle_hir::ParamId>) -> bool {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    struct PlaceFieldIndexing {
        recv: Option<axle_hir::ParamId>,
        found: bool,
    }
    impl HirVisit for PlaceFieldIndexing {
        fn visit_expr(&mut self, e: &axle_hir::HirExpr) {
            if let HirExprKind::Index(i) = &e.kind {
                if matches!(&i.receiver.kind, HirExprKind::Field(f)
                    if !decompose::is_self(&f.receiver, self.recv))
                {
                    self.found = true;
                }
            }
            if !self.found {
                walk_hir_expr(self, e);
            }
        }
    }
    let mut walk = PlaceFieldIndexing { recv, found: false };
    for st in &body.stmts {
        visitor::walk_hir_stmt(&mut walk, st);
    }
    if let Some(r) = &body.result {
        walk.visit_expr(r);
    }
    walk.found
}
