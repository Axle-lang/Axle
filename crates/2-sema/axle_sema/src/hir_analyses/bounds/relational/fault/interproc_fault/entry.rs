//! The entry-fact driver: per sealed function, the meet of what every call site
//! proves about the actuals, minus what the body invalidates.
//!
//! **Entry**: a program whose relational pass has published `call_interface_facts`.
//! **Exit**: one [`Dbc`] per function that keeps a fact, over its canonical
//! interface keys; absent for a function with no recorded witness.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{FunctionId, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram};

use axle_sema_kernel::relational::{forget_keys, intersect, Dbc};

use super::call_site::{collect_call_sites, site_facts, CallArgs};
use crate::hir_analyses::relational::domain::terms::{Place, Term};
use crate::hir_analyses::relational::interproc::interface;
use crate::hir_analyses::relational::interproc::sealed_callees::{RecordedCallers, SealedCallees};
use crate::hir_analyses::relational::interproc::size_effect::{
    size_effects_with, LengthTable, SizeEffects,
};
use crate::hir_analyses::relational::methods::MethodTable;
use crate::hir_analyses::relational::trace::{self, rel_trace};

/// The entry facts every sealed function may assume, keyed by function —
/// a [`Dbc`] over its canonical interface keys carrying whatever *every* caller
/// guarantees. Empty when the program is not a first-order executable.
pub(crate) fn entry_facts(program: &HirProgram) -> HashMap<FunctionId, Dbc> {
    let table = MethodTable::build(program);
    let sealed = SealedCallees::build(program, &table, RecordedCallers::EveryBody);
    if !sealed.is_first_order() {
        rel_trace!("entry_facts: not a closed world (no main / indirect call) — no bounds");
        return HashMap::new();
    }
    // The dataflow witness: per call site, everything the caller's relational
    // analysis proved about the actuals, over the callee's canonical interface keys.
    // Harvested by `relational::run` in its one per-function solve, stashed on the
    // program so `fault_lower` never re-runs the forward dataflow.
    //
    // **Borrowed, not taken.** Consuming it would leave the published field
    // empty for whoever reads it next — a later pass, or the LSP — and that
    // reader would silently prove less, with no test to notice. The returned
    // map is owned, so the borrow ends here and a caller keeps its `&mut`.
    let harvested = &program.call_interface_facts;
    // One length-accessor recognition for this pass — the accessor id set the
    // site reading needs and the size-slot view `size_effects_with` reads are two
    // views of the same scan.
    let lengths = LengthTable::build(program);
    let accessors = lengths.fids().clone();
    let effects = size_effects_with(program, &lengths);

    // Every direct call site's argument list, keyed by resolved callee.
    let mut sites: HashMap<FunctionId, Vec<CallArgs>> = HashMap::new();
    collect_call_sites(program, &table, &mut sites);

    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        if !sealed.permits(f.id) {
            continue;
        }
        // Never called ⟹ no witnesses ⟹ no bound.
        let Some(call_sites) = sites.get(&f.id).filter(|sites| !sites.is_empty()) else {
            continue;
        };
        // What EVERY caller guarantees: the meet of the per-site facts. A site the
        // harvest never reached contributes the empty store, and meeting with ⊤
        // empties the result — so one un-analysed caller drops the whole entry
        // fact, which is the fail-closed direction.
        let per_site: Vec<Dbc> = call_sites
            .iter()
            .map(|site| site_facts(site, harvested, &accessors, &table))
            .collect();
        let mut entry = intersect(&per_site);
        if entry.is_empty() {
            continue;
        }
        forget_keys(&mut entry, &keys_the_body_invalidates(f, &effects));
        if !entry.is_empty() {
            trace::entry_bounds(&f.name, entry.len());
            out.insert(f.id, entry);
        }
    }
    out
}

/// The interface keys no entry fact may keep for `f`, expressed as "forget these"
/// rather than as conditions on one distinguished relation — so they constrain
/// *every* fact the entry store carries, present and future.
///
/// A parameter reassigned or address-taken no longer holds its entry value, so
/// nothing stated about it survives: `n = 1000` before `while (i < n)` would
/// retarget a read the entry `n <= h.size()` never covered. A body that can shrink
/// a container invalidates any bound stated against its size, because the consumer
/// retargets a read whose loop header re-checks the fixed `n`.
fn keys_the_body_invalidates(f: &HirFunction, effects: &SizeEffects) -> Vec<u32> {
    let mutated = mutated_or_addressed_params(f);
    let mut doomed: Vec<u32> = mutated
        .iter()
        .flat_map(|&param| interface::param_keys(param))
        .collect();
    // The receiver's group, same rule. A method's `self` is parameter 0, so a body
    // that can rebind it or take its address no longer holds the storage the
    // caller named — the gate drops the whole group, not one field. A *field*
    // write is not this case: `kill_keys` already retires it at the write.
    if mutated.contains(&0) {
        doomed.extend(interface::receiver_field_keys());
    }
    let shrinkable_sizes = (0..f.params.len())
        .filter(|&pos| !effects.effect(f.id, pos).is_non_shrinking())
        .filter_map(|pos| interface::canonical_key(Term::ContainerSize(Place::Param(pos as u32))));
    doomed.extend(shrinkable_sizes);
    doomed
}

/// The parameter indices `f` reassigns, compound-assigns, `++`/`--`s, or takes
/// the address of anywhere in its body — the parameters whose value may differ
/// from their entry value, so no entry-fact about them may be consumed. Every
/// channel that could rebind or alias a parameter drops it; an unrecognised
/// channel never adds one, so the set is a conservative over-approximation.
fn mutated_or_addressed_params(f: &HirFunction) -> HashSet<u32> {
    let mut walk = MutatedParams::default();
    for stmt in &f.body.stmts {
        walk_hir_stmt(&mut walk, stmt);
    }
    if let Some(result) = &f.body.result {
        walk.visit_expr(result);
    }
    walk.params
}

#[derive(Default)]
struct MutatedParams {
    params: HashSet<u32>,
}

impl MutatedParams {
    fn note_lvalue(&mut self, target: &HirLValue) {
        if let HirLValue::Param(id) = target {
            self.params.insert(id.0);
        }
    }
}

impl HirVisit for MutatedParams {
    fn visit_expr(&mut self, e: &HirExpr) {
        if let HirExprKind::Assign(a) = &e.kind {
            self.note_lvalue(&a.target);
        } else if let HirExprKind::Compound(c) = &e.kind {
            self.note_lvalue(&c.target);
        } else if let HirExprKind::IncDec(d) = &e.kind {
            self.note_lvalue(&d.target);
        } else if let HirExprKind::AddrOf(inner) = &e.kind {
            if let HirExprKind::Param(id) = &inner.kind {
                self.params.insert(id.0);
            }
        }
        walk_hir_expr(self, e);
    }
}
