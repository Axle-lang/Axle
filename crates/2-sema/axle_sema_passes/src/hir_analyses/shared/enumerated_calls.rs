//! Whether every call that can reach a function is one a walk of this program can
//! list.
//!
//! Several analyses want to prove a fact about a **parameter** from what the callers
//! pass — a `>= 1` floor on a growth factor, a non-negative interval on an element
//! count. Such a proof is worth exactly the completeness of the call-site set it
//! rests on: one unseen caller passing `0` and the fact is false. So "may I reason
//! from the call sites I found?" is asked here, once, not approximated per consumer.
//!
//! # The four ways an edge escapes a walk
//!
//! A direct `Call(Function(f))` or `Call(Method { class, method })` is listable.
//! These are not:
//!
//! 1. **A caller outside this compilation.** A library build has none of its users in
//!    view, so nothing about a public entry point's parameters can be concluded. Only
//!    a final binary is considered.
//! 2. **Virtual dispatch through a base.** If any class descending from the method's
//!    own declares a method of the same name, a call spelled against the base can
//!    land on either body.
//! 3. **Trait dispatch.** A method filling a slot of a trait its class implements is
//!    reachable through `TraitMethod` on any receiver typed as that trait — a site
//!    naming the trait, not the class.
//! 4. **A function value.** An `FnValue`, or the hoisted body behind a closure, is
//!    called through a fat value storable in a binding, a field or a container
//!    element and invocable at a site naming neither class nor function. An
//!    `Indirect` callee is covered by the same arm.
//!
//! # Which way it errs
//!
//! Towards `false`. Every uncertainty — an unresolved receiver, a trait whose slot
//! list cannot be read, an unattributable function value — makes the answer `false`,
//! and a `false` only costs the consumer its proof. The consumers all keep a runtime
//! guard when they cannot prove; none removes one on an *absent* answer.
//!
//! # Why a walk *and* the stamped table
//!
//! `HirProgram::address_taken` answers reason 4, but it is filled at schedule
//! position 393 and the earliest consumer runs at 231 — so for that consumer the
//! table is empty. The walk covers it, and where the table *is* filled it is unioned
//! in rather than replaced: two over-approximations of the same hazard, the union the
//! conservative one. The same reasoning reads override and trait-slot membership off
//! `program.types` here instead of `subclass_closure` / `trait_dispatch_rows`: both
//! are stamped after 231.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// The functions whose complete set of incoming edges a program walk can list.
///
/// Built once per consumer run; membership is the licence to reason from call
/// sites, never a fact about the function's body.
pub(crate) struct EnumeratedCalls {
    ok: HashSet<FunctionId>,
}

impl EnumeratedCalls {
    /// Classify every function in `program`.
    ///
    /// An empty set is returned for anything but a final binary — see reason 1
    /// in the module docs.
    pub(crate) fn build(program: &HirProgram) -> Self {
        if !is_final_binary(program) {
            return Self { ok: HashSet::new() };
        }
        // The walk and the stamped table, unioned: see the module docs.
        let mut escaped = functions_used_as_values(program);
        escaped.extend(program.address_taken.iter().copied());
        let overridden = overridden_methods(program);
        let trait_bound = trait_slot_methods(program);
        let ok = program
            .functions
            .iter()
            .filter(|f| {
                !f.is_native
                    && !f.is_async
                    && f.async_frame.is_none()
                    && f.link_symbol.is_none()
                    && f.type_params.is_empty()
                    && !f.is_template_body
                    && !f.is_program_entry()
                    && !escaped.contains(&f.id)
                    && !overridden.contains(&f.id)
                    && !trait_bound.contains(&f.id)
            })
            .map(|f| f.id)
            .collect();
        Self { ok }
    }

    /// `true` when a walk of this program lists every call into `id`.
    pub(crate) fn complete(&self, id: FunctionId) -> bool {
        self.ok.contains(&id)
    }
}

/// `true` when this compilation is the whole program — it declares a `main`.
///
/// A library build sees none of its callers, so no parameter fact can be
/// concluded from the call sites it happens to contain.
fn is_final_binary(program: &HirProgram) -> bool {
    program.functions.iter().any(|f| f.is_program_entry())
}

/// Every function whose identity is taken as a **value** anywhere in the
/// program: an `FnValue`, or the callee of an `Indirect` call that names one.
///
/// Such a function can be invoked through a binding, a field or a container
/// element, at a site that names none of the two.
fn functions_used_as_values(program: &HirProgram) -> HashSet<FunctionId> {
    let mut w = ValueUses {
        out: HashSet::new(),
    };
    for f in &program.functions {
        axle_hir::visitor::walk_hir_function(&mut w, f);
    }
    for l in &program.lambdas {
        axle_hir::visitor::walk_hir_lambda(&mut w, l);
    }
    w.out
}

struct ValueUses {
    out: HashSet<FunctionId>,
}

impl HirVisit for ValueUses {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::FnValue(fid) => {
                self.out.insert(*fid);
            }
            HirExprKind::Closure(c) => {
                // The hoisted body carrying the closure ABI is called through
                // the fat value, never by name.
                self.out.insert(c.fid);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Every method a descendant class re-declares under the same name, **and** the
/// ancestor it shadows.
///
/// Both ends are excluded. A call spelled against the base can land on the
/// override, so the base's own call sites are not the whole story; and the
/// override is reached through sites that name the base, which a search for its
/// own `(class, method)` pair never finds.
fn overridden_methods(program: &HirProgram) -> HashSet<FunctionId> {
    let mut out = HashSet::new();
    for (id, def) in program.types.iter() {
        let HirTypeDef::Class { base: Some(_), .. } = def else {
            continue;
        };
        // A chain the walk could not finish proves nothing about the levels it
        // never reached, and this set is read as "these are overridden" — an
        // absence licenses treating a method as completely enumerated, which
        // seeds a bound. Skip the class rather than answer from a prefix.
        let Some(chain) = ancestors(program, *id) else {
            continue;
        };
        for anc in chain {
            for (name, fid) in class_methods(program, *id) {
                for (anc_name, anc_fid) in class_methods(program, anc) {
                    if name == anc_name {
                        out.insert(fid);
                        out.insert(anc_fid);
                    }
                }
            }
        }
    }
    out
}

/// The chain of base classes above `class`, nearest first.
///
/// `base_chain` rather than a local walk: it is bounded by the same
/// inheritance-depth limit, and it recognises `Exception` as well as `Class` —
/// the hand-rolled version stopped at the first exception and reported it as a
/// root, which is a shorter ancestor list than the program has.
fn ancestors(program: &HirProgram, class: TypeId) -> Option<Vec<TypeId>> {
    program.all_ancestors(class)
}

/// `(method name, id)` for each method `class` declares.
fn class_methods(program: &HirProgram, class: TypeId) -> Vec<(&str, FunctionId)> {
    let HirTypeDef::Class { methods, .. } = program.type_def(class) else {
        return Vec::new();
    };
    methods
        .iter()
        .filter_map(|fid| {
            let f = program.functions.get(fid.0 as usize)?;
            Some((method_name(f), f.id))
        })
        .collect()
}

/// The bare method name, without the `Class.` qualification the HIR carries.
fn method_name(f: &HirFunction) -> &str {
    match f.name.rsplit_once('.') {
        Some((_, bare)) => bare,
        None => f.name.as_str(),
    }
}

/// Every method that fills a slot of a trait its own class implements.
///
/// Such a method is reachable through a `TraitMethod` call on any receiver typed
/// as the trait, and that site names the trait rather than the class — so a
/// search for the class's own calls misses it.
fn trait_slot_methods(program: &HirProgram) -> HashSet<FunctionId> {
    let mut out = HashSet::new();
    for (id, def) in program.types.iter() {
        let HirTypeDef::Class { traits, .. } = def else {
            continue;
        };
        if traits.is_empty() {
            continue;
        }
        let slots = trait_slot_names(program, traits);
        for (name, fid) in class_methods(program, *id) {
            let fills_a_slot = match &slots {
                Some(slots) => slots.contains(name),
                None => true,
            };
            if fills_a_slot {
                out.insert(fid);
            }
        }
    }
    out
}

/// The slot names of every trait in `traits`, joined; `None` as soon as one
/// entry is not a trait, for the reason [`trait_method_names`] gives.
fn trait_slot_names<'p>(program: &'p HirProgram, traits: &[TypeId]) -> Option<HashSet<&'p str>> {
    let mut slots = HashSet::new();
    for trait_id in traits {
        slots.extend(trait_method_names(program, *trait_id)?);
    }
    Some(slots)
}

/// The method names a trait requires, or `None` when the entry is not a trait.
///
/// `None` makes the caller count every method of the implementing class as a
/// slot: an entry whose slots cannot be read could be reached through any of
/// them, and counting too many only costs a bound, where counting too few
/// claims an enumeration complete that is not.
fn trait_method_names(program: &HirProgram, trait_id: TypeId) -> Option<Vec<&str>> {
    match program.type_def(trait_id) {
        HirTypeDef::Trait { methods, .. } => {
            Some(methods.iter().map(|m| m.name.as_str()).collect())
        }
        _ => None,
    }
}
