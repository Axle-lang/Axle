//! Building the analysis units — one per function whose body is worth solving,
//! with everything it may assume at entry.
//!
//! Split from [`super`] so the ordering policy there stays the pipeline it
//! describes, and the question *which bodies are analysed, and under what
//! assumptions* reads on its own. Two decisions live here and both are about
//! **cost**, never soundness: which tier a function belongs to, and whether
//! seeding a class invariant onto a place can pay for itself.

use std::collections::HashMap;

use axle_hir::HirProgram;

use crate::hir_analyses::relational::cfg::Cfg;
use crate::hir_analyses::relational::nonneg;
use crate::hir_analyses::relational::place_inv;
use crate::hir_analyses::relational::terms;
use crate::hir_analyses::relational::ty_facts;
use crate::hir_analyses::relational::{invariant, size_ctx, whole_program};

/// Which tier of the analysis a function belongs to. Split on **cost**, never on
/// soundness: proposing whole-program candidates for the ~40 methods a container
/// instantiation brings pushes a program past the candidate budget, at which
/// point the fixpoint drops every candidate and the caller's own facts fall with
/// them. A container method needs nothing global anyway.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tier {
    /// Takes part in the whole-program greatest fixpoint.
    WholeProgram,
    /// Solved alone, under no assumption — a body reconstructed from a
    /// precompiled generic body.
    Local,
}

impl Tier {
    pub(super) fn of(f: &axle_hir::HirFunction) -> Self {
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
pub(super) fn build_units<'a>(
    program: &HirProgram,
    size_ctx: &'a size_ctx::SizeCtx<'a>,
    invariants: &'a HashMap<axle_hir::TypeId, Vec<invariant::InvEdge>>,
    helper_preconditions: &invariant::HelperPreconditions,
    tier: Tier,
) -> Vec<whole_program::Unit<'a>> {
    let mut units = Vec::new();
    for f in program.iter_user_functions() {
        // A template body is never emitted — only its monomorphised instances
        // are — so stamping an elision on it reaches no machine code and the
        // whole solve is waste.
        if f.is_async || f.is_template_body || tier != Tier::of(f) {
            continue;
        }
        // The lower-bound witness: the shared literal-seed non-negatives —
        // stamped by `index_signedness`, which ran earlier in this schedule, so
        // it is read rather than recomputed — plus the richer set (the stamped
        // proof demotes any written local, so it misses a counter
        // `let i=0; i=i+1` or a computed `h % cap`).
        let mut nonneg = f.nonneg_locals.clone();
        nonneg.extend(nonneg::nonneg_locals(&f.body));

        // Seeding a construction's class invariant pays only where the body
        // reaches *through* a place to a buffer field (`v.data[i]`). A body that
        // holds a container and only calls methods on it (`v.get(i)`) never names
        // `v.data`, so those edges bound nothing — and they are not free: they
        // thicken the state the whole-program fixpoint re-solves every round.
        // Seeding them unconditionally costs fixpoint time for no elision
        // wherever a body constructs a container it only ever calls into —
        // `dijkstra_heap`'s `main` is the shape.
        let reaches_place_fields = indexes_a_place_field(&f.body);
        let mut scan = Cfg::new_build(Some(size_ctx));
        // Thread the verified invariants so a `let v = new C()` construction seeds
        // `C`'s invariant onto `v`'s place-rooted terms. A later mutation of the
        // place drops it through the ordinary write / call-barrier kills, so a
        // broken invariant is never trusted (locked by
        // `relational_placefield_local_reassign_traps`).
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
        units.push(whole_program::Unit {
            fid: f.id,
            name: f.name.clone(),
            inv: entry_facts_of(f, invariants, helper_preconditions, reaches_place_fields),
            param_count: f.params.len(),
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
    let is_method = f.kind.class().is_some();
    let mut all: Vec<invariant::InvEdge> = f
        .kind
        .class()
        .and_then(|c| invariants.get(&c))
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .to_vec();
    // A parameter's class invariant is worth seeding only where the body reaches
    // *through* the parameter to a buffer field (`arr.data[i]`). A body that only
    // calls `arr.get(i)` never names `arr.data`, so those edges bound nothing —
    // and they are not free: every one of them thickens the state that the
    // whole-program fixpoint re-solves each round. Seeding them
    // unconditionally costs fixpoint time for no elision wherever the body
    // holds a container it only ever calls methods on — `dijkstra_heap`'s
    // `main` and its heap helpers are the shape.
    for (i, p) in f.params.iter().enumerate().filter(|_| reaches_param_fields) {
        if is_method && i == 0 {
            continue; // self — already covered above.
        }
        let Some(edges) = ty_facts::class_of(&p.ty).and_then(|c| invariants.get(&c)) else {
            continue;
        };
        // A free function's Param 0 is recognised as `self` (`is_self` treats
        // Param 0 as self even with no receiver), so its fields are the self
        // `Field` terms — seed the invariant over them verbatim.
        if !is_method && i == 0 {
            all.extend(edges.iter().copied());
        } else {
            let place = terms::Place::Param(i as u32);
            all.extend(
                edges
                    .iter()
                    .map(|&e| place_inv::place_invariant_edge(e, place)),
            );
        }
    }
    all
}
/// Does `body` index **through a place into one of its buffer fields**
/// (`v.data[i]`) — the only shape a class invariant instantiated onto that place
/// can discharge? A purely syntactic pre-check, so it can run before the CFG is
/// built and decide whether threading the invariants is worth anything at all.
fn indexes_a_place_field(body: &axle_hir::HirBlock) -> bool {
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    struct W(bool);
    impl HirVisit for W {
        fn visit_expr(&mut self, e: &axle_hir::HirExpr) {
            if let axle_hir::HirExprKind::Index(i) = &e.kind {
                if matches!(&i.receiver.kind, axle_hir::HirExprKind::Field(f)
                    if !crate::hir_analyses::relational::decompose::is_self(&f.receiver))
                {
                    self.0 = true;
                }
            }
            if !self.0 {
                walk_hir_expr(self, e);
            }
        }
    }
    let mut w = W(false);
    for st in &body.stmts {
        axle_hir::visitor::walk_hir_stmt(&mut w, st);
    }
    if let Some(r) = &body.result {
        w.visit_expr(r);
    }
    w.0
}
