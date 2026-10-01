//! Relational bounds-check elision — stamp `BoundsCheckPolicy::Elided` on an
//! `arr[i]` access whose index a chain of difference relations proves within
//! `[0, len(arr))`, where the per-value `range` pass cannot.
//!
//! Where `range` / `bounds_dom` / `bounds_redundancy` bound an index against
//! *constants*, this pass reasons **between variables**: an outer guard
//! `if (n <= a.length)` and a loop guard `i < n` compose — through the kernel
//! difference-bound domain ([`axle_sema_kernel::relational`]) — to
//! `i < a.length`. It runs after all three, so it only ever upgrades a
//! still-`Checked` access, and codegen reads the stamped `check` at
//! `mem/index/gep.rs` exactly as for `range` (CONV-001).
//!
//! A forward **must** dataflow over a per-function CFG ([`cfg`]): each block is a
//! node, an `if` / `while` guard becomes a synthetic assume-node carrying its
//! polarised difference edges, and a write invalidates every relation naming the
//! written binding. The merge operator is *intersection* — a fact survives only
//! when proven on every incoming path — so the analysis is trusted only **when it
//! converges**, and a non-converged solve keeps every guard (sound by omission).
//!
//! Every rule keeps the check when in doubt (an invalidated relation is dropped,
//! an unmodelled statement bails the function), and the pass only ever writes
//! `Elided`: an un-run pass leaves every guard `Checked`.
//!
//! # The folder
//!
//! `domain` is the vocabulary and the constraint policy; `graph` builds the
//! per-function CFG; `dataflow` solves a unit and reads back what it decided;
//! `invariant` derives, verifies and spends class invariants; `container` closes
//! the capacity tiers those invariants rest on; `interproc` carries the facts that
//! cross a call; `fault` elides a conditional fault.

mod container;
mod dataflow;
mod domain;
mod fault;
mod graph;
mod interproc;
mod invariant;
mod trace;

#[cfg(test)]
pub(crate) use fault::fault_lower::recognised_bounded_writes;
pub(crate) use fault::fault_lower::run as elide_conditional_faults;
/// The condition node of a function's leading fault-guard clause — the one
/// question `hir_analyses::cold_fn` asks of this module's recognition.
pub(crate) use fault::fault_summary::leading_fault_guard;
/// Conditional-fault elision — retarget a `recv.f(i) ?? d` whose fault this
/// pass's proof discharges to `f`'s happy-path access. Runs after `run`.
pub(crate) use interproc::accessor_stamp::stamp as stamp_accessor_shapes;

// The rest of this file is the layout's surface. Every module names its siblings by
// the absolute path `crate::hir_analyses::relational::<module>`, re-exported here at
// the reach it had beside this file; narrowing or dropping one breaks paths subtree-wide.
pub(crate) use container::grow;
pub(crate) use container::grow_precondition;
pub(crate) use container::positivity;
pub(crate) use container::positivity_discharge;
pub(crate) use container::positivity_local;
pub(crate) use dataflow::flow;
pub(crate) use dataflow::nonneg;
pub(crate) use dataflow::read_solved;
pub(crate) use dataflow::units;
pub(crate) use dataflow::width_stamp;
pub(crate) use domain::decompose;
pub(crate) use domain::terms;
pub(crate) use domain::ty_facts;
pub(crate) use fault::fault_lower;
pub(crate) use fault::fault_summary;
pub(crate) use fault::interproc_fault;
pub(crate) use graph::cfg;
pub(crate) use graph::cfg_types;
pub(crate) use graph::extract;
pub(crate) use graph::record;
pub(crate) use graph::seed;
pub(crate) use interproc::interface;
pub(crate) use interproc::size_ctx;
pub(crate) use interproc::size_effect;
pub(crate) use interproc::whole_program;
pub(crate) use invariant::class_invariant;
pub(crate) use invariant::consume;
pub(crate) use invariant::external_write;
pub(crate) use invariant::field_mutation;
pub(crate) use invariant::invariant_solve;
pub(crate) use invariant::place_inv;

use std::collections::{HashMap, HashSet};

use axle_hir::HirProgram;

use axle_sema_kernel::bounds::{Intervals, Stores};
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::Dbc;
// Both feed the `#[cfg(test)]` hooks at the foot of this module (the
// entry-fact and whole-program-verified probes); the production path reads the
// solved state through `read_solved`.
#[cfg(test)]
use axle_sema_kernel::relational::query_diff;

use crate::hir_analyses::relational::read_solved::{solve, SolveOutcome};

/// Pair the two stores an obligation is discharged from, as this pass fills
/// them: the difference edges holding at one program point, and an **empty**
/// interval store.
///
/// Empty is the honest answer, not a gap. Every per-term fact this pass proves
/// is already a difference edge against κ0 — non-negativity included, injected
/// at every node as `κ0 − k ≤ 0` ([`consume::nonneg_edges`]) — and `diff_ub`
/// takes the minimum of what the two stores say, so re-stating those same
/// floors as `[0, +∞)` intervals changes no query's answer. The kernel's
/// interval half earns its place for a caller that holds a *finite ceiling* per
/// term; this pass holds none, and a store filled with facts that cannot move
/// an answer would read as a division of labour that is not happening.
fn stores<'a>(intervals: &'a Intervals, diffs: &'a Dbc) -> Stores<'a> {
    Stores { intervals, diffs }
}

/// Hop cap for the transitive query — the shared
/// [`axle_common::limits::REL_MAX_HOPS`], re-exported under the name every
/// module in this pass reads it by. A local copy would drift: the budget decides
/// what gets elided, so sema and any future consumer must agree on it (CONV-007).
pub(in crate::hir_analyses) use axle_common::limits::REL_MAX_HOPS as MAX_HOPS;

/// The must-analysis state: a node not yet reached on any path (⊥, the identity
/// for the intersection merge), or the difference edges proven to hold there.
///
/// The kernel's reachability lift over the difference-bound domain — so the
/// merge, the order and the widening are the lattice's, not this pass's. The
/// distinction it encodes is load-bearing: an unreached node is *not* a node
/// reached with contradictory facts, and only the former may be the identity of
/// the merge.
type St = Lifted<Dbc>;

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every relationally-proven
/// index access across the program's user functions. Skips native / async /
/// carried-template bodies (mirrors `range` / `bounds_dom`).
pub(crate) fn run(program: &mut HirProgram) {
    // Grow-helpers + method-resolution table, built once so the capacity
    // transfer resolves a `self.__growTo(...)` call site without re-borrowing
    // `program`.
    let helpers = grow::grow_helpers(program);
    let table = grow::method_table(program);

    // Phase 0 — the verified per-class field invariants (`keys.length == cap`,
    // `mask == cap - 1`, `cap >= 1`, `len <= cap`, …). Stage 2 seeds them into
    // each method of the class so a field-rooted access can elide.
    let (invariants, helper_preconditions) =
        class_invariant::publish_class_invariants(program, &helpers, &table);

    // The interprocedural `ContainerSize` recognition context. It borrows only
    // `effects` / `table`, never the program, so the units below outlive the
    // mutable stamping walk.
    let effects = size_effect::size_effects(program);
    let size_ctx = size_ctx::SizeCtx::build(program, &effects, &table);

    // Phase 1 — build every eligible function's CFG once, from a **clone** of
    // its body. The whole-program fixpoint re-solves these many times; stamping
    // then walks the real body against the same graph (Stamp mode re-walks
    // identical HIR and touches no payload, so the access numbering matches).
    let mut units = units::build_units(
        program,
        &size_ctx,
        &invariants,
        &helper_preconditions,
        units::Tier::WholeProgram,
    );

    // Phase 2 — the whole-program greatest fixpoint: loop invariants and entry
    // preconditions verified together, since either can rest on the other.
    // Yields empty assumptions when nothing is proposed or nothing survives, in
    // which case this degrades exactly to the ordinary per-function solve.
    //
    // In an open world no candidate is ever proposed and the fixpoint is the
    // plain per-function solve, whose states only their own unit reads: each is
    // harvested as soon as it is solved, so the units' states never all coexist.
    let outcomes: Vec<SolveOutcome> =
        match whole_program_states(program, &mut units, &helpers, &table) {
            Some((solved, _verified)) => units
                .iter()
                .zip(&solved)
                .map(|(u, s)| solve(u, s))
                .collect(),
            None => whole_program::solve_each_alone(&mut units, &helpers, &table, solve)
                .unwrap_or_else(|| units.iter().map(|u| solve(u, &None)).collect()),
        };

    // Phase 3 — fold each unit's outcome into the tables the consumers read.
    let mut discharged_faults: HashSet<axle_hir::HirNodeId> = HashSet::new();
    let mut width_fit_casts: HashSet<axle_hir::HirNodeId> = HashSet::new();
    let mut interface_facts: InterfaceFacts = HashMap::new();
    let mut elisions: HashMap<axle_hir::FunctionId, HashSet<usize>> = HashMap::new();
    for (unit, out) in units.iter().zip(outcomes) {
        discharged_faults.extend(out.discharged);
        width_fit_casts.extend(out.width_fit);
        interface_facts.extend(out.facts);
        if !out.elide.is_empty() {
            elisions.insert(unit.fid, out.elide);
        }
    }
    // The width witness rides the same discharges — see `width_stamp`'s `//!`
    // for the premise chain and why it adds none the elision above does not
    // already carry.
    width_stamp::stamp(program, &width_fit_casts);
    program.discharged_faults = discharged_faults;
    // What each caller proves about its actuals, over the callee's canonical
    // interface keys — read by the interprocedural tier, which therefore never
    // re-runs the forward dataflow.
    program.call_interface_facts = interface_facts;

    // Phase 3b — the container internals, solved alone (see [`Tier`]).
    let mut local = units::build_units(
        program,
        &size_ctx,
        &invariants,
        &helper_preconditions,
        units::Tier::Local,
    );
    let local_elide: Vec<HashSet<usize>> =
        whole_program::solve_each_alone(&mut local, &helpers, &table, |u, s| solve(u, s).elide)
            .unwrap_or_else(|| local.iter().map(|u| solve(u, &None).elide).collect());
    for (unit, elide) in local.iter().zip(local_elide) {
        if !elide.is_empty() {
            elisions.insert(unit.fid, elide);
        }
    }

    // Phase 4 — stamp. The only mutable walk, and the only place the real body
    // is touched.
    if elisions.is_empty() {
        return;
    }
    let mut by_fid: HashMap<axle_hir::FunctionId, &mut whole_program::Unit> = units
        .iter_mut()
        .chain(local.iter_mut())
        .map(|u| (u.fid, u))
        .collect();
    for f in program.iter_user_functions_mut() {
        let (Some(elide), Some(unit)) = (elisions.remove(&f.id), by_fid.get_mut(&f.id)) else {
            continue;
        };
        unit.scan.begin_stamp(elide);
        unit.scan.walk(&mut f.body);
    }
}

/// Per call node, what the caller's converged state proves about the actuals,
/// keyed by the callee's **canonical interface positions**
/// ([`interface::canonical_key`]) so the store outlives the caller's own
/// [`terms::KeyMap`] and any reader can interpret it from the parameter count
/// alone. Carries every difference relation among those terms — an index bound,
/// an offset bound, a size bound — never a fact about one of them in particular.
type InterfaceFacts = HashMap<axle_hir::HirNodeId, Dbc>;

#[cfg(test)]
/// Test hook: does `fn_name`'s **interprocedural entry fact** prove
/// `Param(size_param) <= ContainerSize(Param(recv_param))`?
///
/// Runs the harvest (`run` fills `call_interface_facts`, which the production
/// consumer reads in place) so a test can inspect what every caller guarantees.
/// Reading the relation through a query, rather than a bespoke accessor, is the
/// same thing the production consumer does.
pub(crate) fn entry_fact_proves_size_bound(
    program: &mut HirProgram,
    fn_name: &str,
    size_param: u32,
    recv_param: u32,
) -> bool {
    run(program);
    let facts = interproc_fault::entry_facts(program);
    let Some(f) = program
        .iter_user_functions()
        .find(|f| f.name.rsplit(['.', ':']).next() == Some(fn_name))
    else {
        return false;
    };
    let (Some(hi), Some(lo)) = (
        interface::canonical_key(terms::Term::Param(size_param)),
        interface::canonical_key(terms::Term::ContainerSize(terms::Place::Param(recv_param))),
    ) else {
        return false;
    };
    facts
        .get(&f.id)
        .is_some_and(|d| query_diff(d, hi, lo, MAX_HOPS) <= 0)
}

#[cfg(test)]
/// Test hook: how many whole-program candidates the fixpoint verifies for
/// `program` — loop invariants and entry preconditions together.
///
/// Re-runs the phases `run` performs, so a test can assert on the count without
/// reaching into the fixpoint's internals. `0` means either nothing was proposed
/// or nothing survived; both are the fail-closed outcome.
pub(crate) fn whole_program_verified(program: &mut HirProgram) -> usize {
    let helpers = grow::grow_helpers(program);
    let table = grow::method_table(program);
    let (invariants, helper_preconditions) =
        class_invariant::publish_class_invariants(program, &helpers, &table);
    let effects = size_effect::size_effects(program);
    let size_ctx = size_ctx::SizeCtx::build(program, &effects, &table);
    let mut units = units::build_units(
        program,
        &size_ctx,
        &invariants,
        &helper_preconditions,
        units::Tier::WholeProgram,
    );
    whole_program_states(program, &mut units, &helpers, &table).map_or(0, |(_, verified)| verified)
}

/// The whole-program states, or `None` in an open world.
///
/// An entry precondition is discharged over the call sites this analysis
/// *recorded*, which is the complete set only in a closed world: a
/// trait-dispatched or indirect call reaches the same callee through a vtable
/// while escaping the scan, and an unseen caller could violate the
/// precondition. Loop invariants would survive the weaker gate, but they are
/// mutually inductive with the preconditions, so the whole tier stands or falls
/// together — and the open world takes the per-unit solve instead.
fn whole_program_states(
    program: &HirProgram,
    units: &mut [whole_program::Unit],
    helpers: &HashMap<axle_hir::FunctionId, grow::GrowHelper>,
    table: &grow::MethodTable,
) -> Option<(Vec<whole_program::UnitState>, usize)> {
    if !interproc_fault::is_closed_world(program) {
        trace::wp_open_world();
        return None;
    }
    Some(whole_program::refine(units, helpers, table))
}

#[cfg(test)]
pub(crate) use test_support::*;

#[cfg(test)]
mod test_support {
    use axle_sema_kernel::relational::{tighten, DiffKey};

    use super::flow::{node_kills, run_dataflow};
    use super::*;
    use crate::hir_analyses::index_signedness;

    /// Test aid: the total number of verified class-invariant edges across the
    /// program — non-zero when a container's `keys.length == cap`-style invariant
    /// inferred from its constructor survives the assume-guarantee verification.
    #[cfg(test)]
    pub(crate) fn verified_invariant_edges(program: &HirProgram) -> usize {
        let helpers = grow::grow_helpers(program);
        let table = grow::method_table(program);
        invariant::class_invariants(program, &helpers, &table)
            .0
            .values()
            .map(|v| v.len())
            .sum()
    }

    /// Test aid: `true` when some class has a verified invariant `Field(hi) <=
    /// Field(lo)` (a `(Field(hi), Field(lo), c)` edge with `c <= 0`) — e.g.
    /// `len <= cap` for `hi`/`lo` = the `len`/`cap` field slots.
    #[cfg(test)]
    pub(crate) fn verified_field_le_field(program: &HirProgram, hi: u32, lo: u32) -> bool {
        use terms::Term;
        let helpers = grow::grow_helpers(program);
        let table = grow::method_table(program);
        invariant::class_invariants(program, &helpers, &table)
            .0
            .values()
            .flatten()
            .any(|&(h, l, c)| h == Term::Field(hi) && l == Term::Field(lo) && c <= 0)
    }

    /// Test aid: `true` when any verified invariant claims a self-field is `<= 0`
    /// (`(Field(f), Zero, c)` with `c <= 0`). For a container whose scalar fields are
    /// all positive (a capacity, a length that only grows), this must never hold — a
    /// `true` means a *constructor-only* relation (`len == 0`) survived as a false
    /// class invariant because a field-rebinding method was not verified (e.g. its
    /// increment lives in the block's tail expression, not `body.stmts`).
    #[cfg(test)]
    pub(crate) fn claims_a_field_nonpositive(program: &HirProgram) -> bool {
        use terms::Term;
        let helpers = grow::grow_helpers(program);
        let table = grow::method_table(program);
        invariant::class_invariants(program, &helpers, &table)
            .0
            .values()
            .flatten()
            .any(|&(hi, lo, c)| matches!(hi, Term::Field(_)) && matches!(lo, Term::Zero) && c <= 0)
    }

    /// Test hook for the Stage-2 substrate: does `fn_name`'s body prove
    /// `Param(size_param) < ContainerSize(Param(recv_param))` at every exit, **given**
    /// the assumed entry precondition `Param(size_param) <= ContainerSize(Param(
    /// recv_param))`? This is the intra-procedural half of the interprocedural
    /// discharge — the `if (size < recv.size()) … else recv.add(…)` merge, where the
    /// set-branch guard and the add-branch size-effect shift together tighten the
    /// assumed `<=` into a strict `<`. Validates the `ContainerSize` seeding + the
    /// size-effect call transfers.
    #[cfg(test)]
    pub(crate) fn proves_size_strict_under_precondition(
        program: &HirProgram,
        fn_name: &str,
        recv_param: u32,
        size_param: u32,
    ) -> bool {
        use terms::{Place, Term};
        let helpers = grow::grow_helpers(program);
        let table = grow::method_table(program);
        let effects = size_effect::size_effects(program);
        let size_ctx = size_ctx::SizeCtx::build(program, &effects, &table);
        let Some(f) = program
            .iter_user_functions()
            .find(|f| f.name.rsplit(['.', ':']).next() == Some(fn_name))
        else {
            return false;
        };
        let mut body = f.body.clone();
        let mut scan = cfg::Cfg::new_build(Some(&size_ctx));
        scan.walk(&mut body);
        if scan.bailed() {
            return false;
        }
        let (Some(size_key), Some(cs_key)) = (
            scan.keys.intern(Term::Param(size_param)),
            scan.keys
                .intern(Term::ContainerSize(Place::Param(recv_param))),
        ) else {
            return false;
        };
        let mut nonneg = index_signedness::compute_nonneg_locals(&body);
        nonneg.extend(nonneg::nonneg_locals(&body));
        let grow_keys = grow::node_grow_keys(&mut scan, &helpers, &table);
        let nonneg_edges = consume::nonneg_edges(&scan.keys, &nonneg);
        let kills = node_kills(&scan);
        // Seed the assumed precondition `size <= ContainerSize(recv)` at entry.
        let mut entry = Dbc::new();
        tighten(&mut entry, DiffKey::new(size_key, cs_key), 0);
        let Some(out) = run_dataflow(
            &scan,
            &entry,
            &kills,
            &[],
            &nonneg_edges,
            &grow_keys,
            &[],
            &[],
        ) else {
            return false;
        };
        let exits = scan.exits();
        !exits.is_empty()
            && exits.iter().all(|&e| match &out[e] {
                Lifted::Facts(d) => query_diff(d, size_key, cs_key, MAX_HOPS) <= -1,
                Lifted::Unreached => true,
            })
    }
}
