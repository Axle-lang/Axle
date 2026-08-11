//! Relational bounds-check elision — stamp `BoundsCheckPolicy::Elided` on an
//! `arr[i]` access whose index a chain of difference relations proves within
//! `[0, len(arr))`, where the per-value `range` pass cannot.
//!
//! # Pipeline role
//!
//! A read-only analysis (runs after `range` / `bounds_dom` / `bounds_redundancy`,
//! so it only ever upgrades a still-`Checked` access). Where those bound an
//! index against *constants*, this pass reasons **between variables**: an outer
//! guard `if (n <= a.length)` and a loop guard `i < n` compose — through the
//! kernel difference-bound domain ([`axle_sema_kernel::relational`]) — to
//! `i < a.length`, and a merge where *both* arms establish `size < cap` (the
//! grow-capacity staircase) proves `size < cap` after the merge. Codegen reads
//! the stamped `check` at `mem/index/gep.rs` exactly as for `range` — no
//! codegen change (CONV-001).
//!
//! # Method
//!
//! A forward **must** dataflow over a per-function CFG ([`cfg`]): each block is
//! a node, an `if`/`while` guard becomes a synthetic assume-node carrying its
//! polarised difference edges, and a write invalidates every relation naming
//! the written binding. The merge operator is *intersection* (a fact survives
//! only when proven on every incoming path), so the analysis is only ever
//! trusted **when it converges** — a non-converged solve keeps every guard
//! (sound by omission). At each access the accumulated edges are composed by
//! [`query_diff`]; a proven `i < len` (upper) with `i ≥ 0` (lower, from the
//! nonneg proof or a `≥ 0` guard) elides the check.
//!
//! # Soundness (paramount)
//!
//! Eliding a guard whose bound is not actually proven is an out-of-bounds
//! access. Every rule keeps the check when in doubt: an undischarged or
//! invalidated relation is dropped, an unmodelled statement bails the function,
//! a non-converged fixpoint elides nothing, and the pass only ever writes
//! `Elided`. An un-run pass leaves every guard `Checked`.

mod accessor_stamp;
mod cfg;
mod cfg_types;
mod class_invariant;
mod consume;
mod decompose;
mod external_write;
mod extract;
mod fault_lower;
mod fault_stamp;
mod fault_summary;
mod field_mutation;
mod flow;
mod grow;

/// Conditional-fault elision — retarget a `recv.f(i) ?? d` whose fault this
/// pass's proof discharges to `f`'s happy-path access. Runs after `run`.
pub(crate) use accessor_stamp::stamp as stamp_accessor_shapes;
#[cfg(test)]
pub(crate) use fault_lower::recognised_bounded_writes;
pub(crate) use fault_lower::run as elide_conditional_faults;
/// The condition node of a function's leading fault-guard clause — the one
/// question `hir_analyses::cold_fn` asks of this module's recognition.
pub(crate) use fault_summary::leading_fault_guard;
mod grow_precondition;
mod interface;
mod interproc_fault;
mod invariant;
mod invariant_solve;
mod nonneg;
mod place_inv;
mod positivity;
mod positivity_discharge;
mod positivity_local;
mod record;
mod seed;
mod size_ctx;
mod size_effect;
mod terms;
mod trace;
mod ty_facts;
mod units;
mod whole_program;

use axle_hir::HirProgram;
use axle_sema_kernel::bounds::{verdict, Bound, Index, Intervals, Obligation, Stores};
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{query_diff, tighten, Dbc, DiffKey};
use flow::in_state;
use std::collections::{HashMap, HashSet};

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
pub(super) use axle_common::limits::REL_MAX_HOPS as MAX_HOPS;

/// The must-analysis state: a node not yet reached on any path (⊥, the identity
/// for the intersection merge), or the difference edges proven to hold there.
///
/// The kernel's reachability lift over the difference-bound domain — so the
/// merge, the order and the widening are the lattice's, not this pass's. The
/// distinction it encodes is load-bearing: an unreached node is *not* a node
/// reached with contradictory facts, and only the former may be the identity of
/// the merge.
type St = axle_sema_kernel::dataflow::lattice::Lifted<Dbc>;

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
    let closed_world = interproc_fault::is_closed_world(program);
    let (solved, _verified) = whole_program::refine(&mut units, &helpers, &table, closed_world);

    // Phase 3 — the final solve under those assumptions, harvesting what the
    // consumers read.
    let mut discharged_faults: HashSet<axle_hir::HirNodeId> = HashSet::new();
    let mut interface_facts: InterfaceFacts = HashMap::new();
    let mut elisions: HashMap<axle_hir::FunctionId, HashSet<usize>> = HashMap::new();
    for (unit, state) in units.iter().zip(&solved) {
        let (elide, discharged, facts) = solve(unit, state);
        discharged_faults.extend(discharged);
        interface_facts.extend(facts);
        if !elide.is_empty() {
            elisions.insert(unit.fid, elide);
        }
    }
    // The dataflow-proven conditional-fault discharges — read by `fault_lower`
    // to retarget those faults to the happy path. Written on each call node as
    // well, so a discharge travels with the call it describes rather than with
    // an id a clone will not reproduce.
    fault_stamp::stamp(program, &discharged_faults);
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
    let local_solved = whole_program::solve_locally(&mut local, &helpers, &table);
    for (unit, state) in local.iter().zip(&local_solved) {
        let (elide, _, _) = solve(unit, state);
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

/// Read the elisions, fault discharges and interface facts off a unit's
/// **already solved** state — the whole-program phase produced it under the
/// converged assumptions, so nothing is re-solved here.
fn solve(
    unit: &whole_program::Unit,
    solved: &whole_program::UnitState,
) -> (HashSet<usize>, HashSet<axle_hir::HirNodeId>, InterfaceFacts) {
    let fname = unit.name.as_str();
    let Some((entry, out)) = solved else {
        // No convergence ⟹ nothing trusted — no elision, and no interface fact
        // for this function's call sites (fail closed).
        trace::no_converge(fname);
        return (HashSet::new(), HashSet::new(), HashMap::new());
    };
    let scan = &unit.scan;
    // No per-term intervals — see [`stores`]. The proven-non-negative locals
    // reach the solver through the difference store, as the κ0 edges
    // `consume::nonneg_edges` injects at every node.
    let intervals = Intervals::new();

    // At each access, the facts holding are the node's IN-state (the merge of
    // predecessor out-states), before the node's own write.
    let mut elide = HashSet::new();
    for rec in scan.accesses() {
        let Lifted::Facts(d) = in_state(scan, out, entry, rec.node) else {
            trace::bounds_unlifted(fname, rec.seq, rec.node);
            continue;
        };
        let o = Obligation {
            index: Index {
                base: rec.idx_key,
                shift: rec.shift_key,
                off: rec.off as i128,
            },
            bound: Bound::Key(rec.len_key),
        };
        // Asked through `verdict` rather than `discharge` so the two halves reach
        // the trace. `discharge` *is* `verdict(..).proven()`, so this is the same
        // decision taken on the same evidence — only the reason survives it.
        let v = verdict(&o, stores(&intervals, &d), MAX_HOPS);
        trace::bounds_decision(fname, rec.seq, rec.node, &o, v);
        if v.proven() {
            elide.insert(rec.seq);
        }
    }

    // The bridge to `fault_lower` (§ get/set idiom): a `recv.get(i)` / `recv.set(i,
    // v)` call is present in the CFG as a `CallSiteRec` with its `HirNodeId` and
    // per-arg keys (recv = arg 0, its `ContainerSize` key `args[0].1`; the index
    // actual = arg 1, its term key `args[1].0`). Where the dataflow proves
    // `0 <= i < ContainerSize(recv)` at the call node, record the node id so
    // `fault_lower` can retarget the fault to the raw access — a proof its
    // syntactic dominating-guard walk cannot reach. A non-get/set call is
    // harmlessly recorded too; `fault_lower` only consumes the id for a resolved
    // bounded accessor.
    //
    // The interface facts (§ entry preconditions): at the same call node, the
    // whole set of difference relations the caller proves among the actuals,
    // renamed into the callee's canonical interface key space. The callee's
    // analysis meets these over all its call sites to get what *every* caller
    // guarantees. Harvested here — in the solve `run` already performs — so the
    // forward dataflow is computed once per function, never re-run downstream.
    let mut discharged: HashSet<axle_hir::HirNodeId> = HashSet::new();
    let mut facts: InterfaceFacts = HashMap::new();
    for cs in scan.call_sites() {
        let Lifted::Facts(d) = in_state(scan, out, entry, cs.node) else {
            continue;
        };
        // The get/set bridge: upper `i < ContainerSize(recv)` (`i − cs ≤ −1`) AND
        // lower `i ≥ 0` (`0 − i ≤ 0`). Both proven ⟹ `fault_lower` retargets to
        // the raw access. Present only for a get/set-shaped call (recv = arg 0's
        // `ContainerSize`, index = arg 1's term key).
        if let (Some(recv_cs), Some(k)) = (
            cs.args.first().and_then(|a| a.container_size),
            cs.args.get(1).and_then(|a| a.own),
        ) {
            // The very same obligation an `arr[i]` poses — `0 ≤ i < size` — with
            // the container's logical size standing in for the array length. It
            // is asked through the same solver so the two cannot drift: a
            // `recv.get(i)` and the `arr[i]` next to it in the same body are
            // proven by identical means or by neither.
            let o = Obligation {
                index: Index::plain(k),
                bound: Bound::Key(recv_cs),
            };
            let v = verdict(&o, stores(&intervals, &d), MAX_HOPS);
            trace::fault_discharge(fname, cs.hir_node, v);
            if v.proven() {
                discharged.insert(cs.hir_node);
            }
        }
        let site = interface_facts_at(fname, cs, &d);
        if !site.is_empty() {
            facts.insert(cs.hir_node, site);
        }
    }

    (elide, discharged, facts)
}

/// The caller's proven relations among one call's actuals, stated over the
/// callee's canonical interface keys.
///
/// Each actual contributes the interface terms it can name — its own value
/// (`Param(i)`) and, when it is a bare place, its logical size
/// (`ContainerSize(Param(i))`). Every ordered pair of those is queried against
/// the caller's state and a finite bound is recorded, so the store carries
/// whatever holds — `i < recv.size()`, `off ≤ n`, `lo ≤ hi` — rather than one
/// distinguished relation. κ0 is included, so non-negativity crosses the
/// boundary like anything else.
fn interface_facts_at(fname: &str, cs: &cfg_types::CallSiteRec, d: &Dbc) -> Dbc {
    // (caller-side key, callee-side canonical key) for every interface term this
    // call site can name.
    let mut pairs: Vec<(u32, u32)> = vec![(0, 0)]; // κ0 maps to itself
    for (pos, arg) in cs.args.iter().enumerate() {
        let i = pos as u32;
        if let (Some(k), Some(c)) = (arg.own, interface::canonical_key(terms::Term::Param(i))) {
            pairs.push((k, c));
        }
        let size_term = terms::Term::ContainerSize(terms::Place::Param(i));
        if let (Some(k), Some(c)) = (arg.container_size, interface::canonical_key(size_term)) {
            pairs.push((k, c));
        }
    }
    let mut out = Dbc::new();
    for &(hi_caller, hi_iface) in &pairs {
        for &(lo_caller, lo_iface) in &pairs {
            if hi_iface == lo_iface {
                continue;
            }
            let c = query_diff(d, hi_caller, lo_caller, MAX_HOPS);
            if c < axle_sema_kernel::interval::POS_INF {
                trace::interface_edge(fname, cs.hir_node, hi_iface, lo_iface, c);
                tighten(&mut out, DiffKey::new(hi_iface, lo_iface), c);
            }
        }
    }
    out
}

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
    let closed_world = interproc_fault::is_closed_world(program);
    whole_program::refine(&mut units, &helpers, &table, closed_world).1
}

#[cfg(test)]
pub(crate) use test_support::*;

#[cfg(test)]
mod test_support {
    use super::flow::{node_kills, run_dataflow};
    use super::*;
    use axle_sema_kernel::relational::{tighten, DiffKey};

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
        let mut nonneg = crate::hir_analyses::index_signedness::compute_nonneg_locals(&body);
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
