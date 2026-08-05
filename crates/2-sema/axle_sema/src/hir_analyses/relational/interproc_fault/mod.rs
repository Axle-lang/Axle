//! Interprocedural **entry facts** — what a function may assume about its
//! parameters because every caller guarantees it.
//!
//! Per closed-world function this computes one [`Dbc`] over its canonical
//! interface keys (κ0, each parameter, its length, its size): the kernel
//! [`intersect`] of what each call site proves about the actuals. An edge in it
//! is any difference relation — `size ≤ recv.size()`, `i < recv.length`,
//! `off ≤ n` — and the consumer *queries* the store rather than reading a
//! pre-computed answer about one distinguished pair.
//!
//! That generality is the whole point of the shape. An earlier form carried
//! `(size_param, recv_param, class, field, len_bits)`: a relation welded to the
//! codegen metadata for reading a length. Because the carrier of the fact also
//! had to carry the emission shape, it could express exactly one relation
//! between exactly two container-shaped parameters. The two are now separate —
//! the relation here, the metadata in [`RecvMeta`].
//!
//! **Soundness (paramount — the discharge retargets to an unchecked access).**
//! Three gates, all fail-closed:
//!
//! - **Closed world.** The program must be a first-order executable — a `main`
//!   exists and no call is `Indirect` or `TraitMethod` — so every caller is
//!   present and enumerable. A trait-dispatched call reaches the same callee
//!   through a vtable while escaping the call-site scan, so the precondition
//!   would be discharged on the statically-typed callers alone.
//! - **Every** site must establish a relation for it to survive: a site the
//!   harvest never reached contributes the empty store, and meeting with ⊤ drops
//!   it.
//! - **Invalidating parameters are forgotten.** A parameter the body reassigns
//!   or takes the address of no longer holds its entry value, and a container
//!   the body can *shrink* invalidates any bound stated against its size — the
//!   consumer re-checks against the fixed entry value, never a live size. Both
//!   are expressed as [`forget_keys`] over the interface keys, so they constrain
//!   *every* fact the store carries rather than one relation.
mod call_site;
use call_site::{collect_call_sites, site_facts, CallArgs};

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram, HirType,
    TypeId,
};

use axle_sema_kernel::relational::{forget_keys, intersect, Dbc};

use crate::hir_analyses::relational::grow::method_table;
use crate::hir_analyses::relational::interface;
use crate::hir_analyses::relational::size_effect::{
    length_accessor_fids, size_effects, size_field_by_class,
};
use crate::hir_analyses::relational::terms::{Place, Term};
use crate::hir_analyses::relational::trace::{self, rel_trace};

/// What a synthesised length-guard needs to *emit* a read of a container
/// parameter's length: its class, the field holding the length, and the width
/// the accessor returns it at.
///
/// Deliberately separate from the relational entry facts. Bundling the two is
/// what previously made the interprocedural tier able to express exactly one
/// relation — a size bound between one pair of parameters — because the carrier
/// of the *fact* also had to carry the *codegen shape*. A relation is a relation;
/// this is type metadata, looked up from the parameter's declared type.
#[derive(Clone, Copy)]
pub(super) struct RecvMeta {
    pub(super) class: TypeId,
    pub(super) field: u32,
    pub(super) len_bits: u32,
}

/// Per function, per parameter position, the [`RecvMeta`] of a length-exposing
/// container parameter (`None` for anything else).
pub(super) fn receiver_meta(program: &HirProgram) -> HashMap<FunctionId, Vec<Option<RecvMeta>>> {
    let size_fields = size_field_by_class(program);
    let accessor_bits = accessor_return_bits(program, &size_fields);
    program
        .iter_user_functions()
        .map(|f| {
            let per_param = f
                .params
                .iter()
                .map(|p| {
                    let class = class_of(&p.ty)?;
                    Some(RecvMeta {
                        class,
                        field: *size_fields.get(&class)?,
                        len_bits: *accessor_bits.get(&class)?,
                    })
                })
                .collect();
            (f.id, per_param)
        })
        .collect()
}

/// The entry facts every closed-world function may assume, keyed by function —
/// a [`Dbc`] over its canonical interface keys carrying whatever *every* caller
/// guarantees. Empty when the program is not a first-order executable.
pub(super) fn entry_facts(program: &HirProgram) -> HashMap<FunctionId, Dbc> {
    if !is_closed_world(program) {
        rel_trace!("entry_facts: not a closed world (no main / indirect call) — no bounds");
        return HashMap::new();
    }
    // The dataflow witness (2b): per call site, everything the caller's relational
    // analysis proved about the actuals, over the callee's canonical interface
    // keys — a caller guard `if (n <= v.size())` establishes the size relation
    // where the argument is not syntactically `v.size()`. Harvested by
    // `relational::run` in the single per-function solve it already performs and
    // stashed on the program, so `fault_lower` never re-runs the forward
    // dataflow.
    //
    // **Borrowed, not taken.** Consuming it would leave the published field
    // empty for whoever reads it next — a later pass, or the LSP — and that
    // reader would silently prove less, with no test to notice. The returned
    // map is owned, so the borrow ends here and a caller keeps its `&mut`.
    let df = &program.call_interface_facts;
    let table = method_table(program);
    let accessors = length_accessor_fids(program);
    // Each function's own size-effect on every parameter: the entry-fact
    // `n <= recv.size()` is proven at *entry*, but the consumer retargets a read
    // inside a loop whose header re-checks `i < n` against the fixed `n` — never a
    // live `recv.size()`. If the body shrinks `recv` (an `Unknown` effect: a
    // `recv.clear()` / `recv.pop()`), `recv.size()` can fall below `n` on a later
    // iteration and the retargeted raw read runs past the end. A body that only
    // grows / reads `recv` (`AtLeast(k)`) keeps `n <= size_entry <= size_now`, so
    // the entry-fact stays live. Consume the bound only for a provably
    // non-shrinking container (locked by the shrinking-loop run sample).
    let self_effects = size_effects(program);

    // Every direct call site's argument list, keyed by resolved callee.
    let mut sites: HashMap<FunctionId, Vec<CallArgs>> = HashMap::new();
    collect_call_sites(program, &table, &mut sites);

    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        let Some(call_sites) = sites.get(&f.id) else {
            continue; // never called ⟹ no witnesses ⟹ no bound.
        };
        if call_sites.is_empty() {
            continue;
        }
        // What EVERY caller guarantees: the meet of the per-site facts. A site the
        // harvest never reached contributes the empty store, and meeting with ⊤
        // empties the result — so one un-analysed caller drops the whole entry
        // fact, which is the fail-closed direction.
        let per_site: Vec<Dbc> = call_sites
            .iter()
            .map(|site| site_facts(site, df, &accessors, &table))
            .collect();
        let mut entry = intersect(&per_site);
        if entry.is_empty() {
            continue;
        }
        // Two soundness gates, both expressed as "forget these interface keys"
        // rather than as conditions on one distinguished relation — so they
        // constrain *every* fact the entry store carries, present and future.
        //
        // A parameter reassigned or address-taken in the body no longer holds its
        // entry value, so nothing stated about it survives: `n = 1000` before a
        // `while (i < n)` would retarget a read the entry `n <= h.size()` never
        // covered. And a container the body can **shrink** invalidates any bound
        // stated against its size past the first mutating iteration — the loop
        // header re-checks against the fixed entry value, never a live size.
        let mut doomed: Vec<u32> = Vec::new();
        for p in mutated_or_addressed_params(f) {
            doomed.extend(interface::param_keys(p));
        }
        for (pos, _) in f.params.iter().enumerate() {
            if !self_effects.effect(f.id, pos).is_non_shrinking() {
                if let Some(k) =
                    interface::canonical_key(Term::ContainerSize(Place::Param(pos as u32)))
                {
                    doomed.push(k);
                }
            }
        }
        forget_keys(&mut entry, &doomed);
        if !entry.is_empty() {
            trace::entry_bounds(&f.name, entry.len());
            out.insert(f.id, entry);
        }
    }
    out
}

/// A first-order executable: a `main` exists and no call anywhere is indirect,
/// so every function's callers are enumerable in this compilation.
pub(super) fn is_closed_world(program: &HirProgram) -> bool {
    let has_main = program.iter_user_functions().any(|f| f.name == "main");
    if !has_main {
        return false;
    }
    struct Scan(bool);
    impl HirVisit for Scan {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                // Both dynamic-dispatch escapes open the world: an `Indirect`
                // call through a function value, AND a `TraitMethod` call whose
                // body codegen selects at runtime via the receiver's vtable. A
                // trait call resolves to the same `FunctionId` as a direct call
                // to the impl, but `collect_call_sites` cannot record it (it
                // resolves only `Function` / `Method` targets), so the callee's
                // entry precondition would be discharged on the statically-typed
                // callers alone — a trait-typed caller passing a violating `n`
                // (`p.process(v, 100)` on a size-3 list) then reads out of bounds.
                if matches!(
                    c.target,
                    HirCallTarget::Indirect(_) | HirCallTarget::TraitMethod { .. }
                ) {
                    self.0 = true;
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut scan = Scan(false);
    for f in program.iter_user_functions() {
        for s in &f.body.stmts {
            axle_hir::visitor::walk_hir_stmt(&mut scan, s);
        }
        if let Some(r) = &f.body.result {
            scan.visit_expr(r);
        }
    }
    !scan.0
}

/// A class → the bit-width of its length accessor's return type.
fn accessor_return_bits(
    program: &HirProgram,
    size_fields: &HashMap<TypeId, u32>,
) -> HashMap<TypeId, u32> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        let Some(class) = f.kind.class() else {
            continue;
        };
        if !size_fields.contains_key(&class) {
            continue;
        }
        if let Some(bits) = int_bits(&f.return_type) {
            // A length accessor returns the size field; record its width.
            out.entry(class).or_insert(bits);
        }
    }
    out
}

/// The parameter indices `f` reassigns, compound-assigns, `++`/`--`s, or takes
/// the address of anywhere in its body — the parameters whose value may differ
/// from their entry value, so no entry-fact about them may be consumed. Every
/// channel that could rebind or alias a parameter drops it; an unrecognised
/// channel never adds one, so the set is a conservative over-approximation.
fn mutated_or_addressed_params(f: &HirFunction) -> std::collections::HashSet<u32> {
    struct W(std::collections::HashSet<u32>);
    impl W {
        fn note_lvalue(&mut self, lv: &HirLValue) {
            if let HirLValue::Param(id) = lv {
                self.0.insert(id.0);
            }
        }
    }
    impl HirVisit for W {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Assign(a) = &e.kind {
                self.note_lvalue(&a.target);
            } else if let HirExprKind::Compound(c) = &e.kind {
                self.note_lvalue(&c.target);
            } else if let HirExprKind::IncDec(d) = &e.kind {
                self.note_lvalue(&d.target);
            } else if let HirExprKind::AddrOf(inner) = &e.kind {
                if let HirExprKind::Param(id) = &inner.kind {
                    self.0.insert(id.0);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W(std::collections::HashSet::new());
    for s in &f.body.stmts {
        axle_hir::visitor::walk_hir_stmt(&mut w, s);
    }
    if let Some(r) = &f.body.result {
        w.visit_expr(r);
    }
    w.0
}

fn class_of(ty: &HirType) -> Option<TypeId> {
    if let HirType::User(id) = ty {
        Some(*id)
    } else if let HirType::HeapOwned(i)
    | HirType::HeapShared(i)
    | HirType::HeapWeak(i)
    | HirType::Borrow(i)
    | HirType::Nullable(i) = ty
    {
        class_of(i)
    } else if let HirType::ArenaRef(i, _) = ty {
        class_of(i)
    } else if let HirType::Ptr(Some(i)) = ty {
        class_of(i)
    } else {
        None
    }
}

fn int_bits(ty: &HirType) -> Option<u32> {
    if matches!(ty, HirType::I8) {
        Some(8)
    } else if matches!(ty, HirType::I16) {
        Some(16)
    } else if matches!(ty, HirType::I32) {
        Some(32)
    } else if matches!(ty, HirType::I64) {
        Some(64)
    } else {
        None
    }
}
