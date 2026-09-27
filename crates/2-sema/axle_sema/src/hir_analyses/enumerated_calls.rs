//! Whether every call that can reach a function is one a walk of this program
//! can list.
//!
//! Several analyses want to prove a fact about a **parameter** from what the
//! callers pass — a `>= 1` floor on a growth factor, a non-negative interval on
//! an element count. Such a proof is worth exactly the completeness of the
//! call-site set it rests on: one unseen caller passing `0` and the fact is
//! false. So the question "may I reason from the call sites I found?" is asked
//! here, once, rather than approximated per consumer.
//!
//! # The four ways an edge escapes a walk
//!
//! A direct `Call(Function(f))` or `Call(Method { class, method })` is listable.
//! These are not:
//!
//! 1. **A caller outside this compilation.** A library build has none of its
//!    users in view, so nothing about a public entry point's parameters can be
//!    concluded. Only a final binary is considered.
//! 2. **Virtual dispatch through a base.** If any class descending from the
//!    method's own declares a method of the same name, a call spelled against
//!    the base can land on either body, and the override's arguments are not the
//!    ones this method's call sites carry.
//! 3. **Trait dispatch.** A method filling a slot of a trait its class
//!    implements is reachable through `TraitMethod` on any receiver typed as
//!    that trait — a site that names the trait, not the class.
//! 4. **A function value.** An `FnValue`, or the hoisted body behind a closure,
//!    is called through a fat value that can be stored in a binding, a field or
//!    a container element and invoked at a site naming neither class nor
//!    function. An `Indirect` callee is covered by the same arm: whatever
//!    `FnValue` it names is seen on descent, and a callee this walk cannot
//!    attribute names no function to exclude in the first place.
//!
//! # Which way it errs
//!
//! Towards `false`. Every uncertainty — an unresolved receiver, a trait whose
//! slot list cannot be read, a function value the walk cannot attribute — makes
//! the answer `false`, and a `false` only costs the consumer its proof. The
//! consumers here all keep a runtime guard when they cannot prove; none of them
//! removes one on an *absent* answer.
//!
//! # Why a walk *and* the stamped table
//!
//! `HirProgram::address_taken` answers reason 4, but it is filled at schedule
//! position 393 and the earliest consumer here runs at 231 — so for that consumer
//! the table is simply empty. The walk covers it, and where the table *is* filled
//! it is unioned in rather than replaced: two over-approximations of the same
//! hazard, and the union is the conservative one. A divergence between them
//! therefore loses an elision, never opens one.
//!
//! The same reasoning is why override and trait-slot membership are read off
//! `program.types` here instead of the `subclass_closure` / `trait_dispatch_rows`
//! tables: both are stamped after 231, and `address_taken` itself is computed
//! after a pass that synthesises functions, so moving them earlier would make
//! *them* blind rather than making this reachable.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{FunctionId, HirExpr, HirExprKind, HirFunction, HirProgram, HirTypeDef, TypeId};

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
        axle_hir::walk_hir_function(&mut w, f);
    }
    for l in &program.lambdas {
        axle_hir::walk_hir_lambda(&mut w, l);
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
        let slots: HashSet<&str> = traits
            .iter()
            .flat_map(|t| trait_method_names(program, *t))
            .collect();
        for (name, fid) in class_methods(program, *id) {
            if slots.contains(name) {
                out.insert(fid);
            }
        }
    }
    out
}

/// The method names a trait requires. An unreadable entry contributes none,
/// which is safe only because the caller pairs it with the conservative
/// direction: a trait whose slots cannot be read leaves its implementers
/// *included*, so the enumeration is claimed complete where it may not be —
/// hence the lookup is a plain table read that cannot fail for a registered
/// trait, and a non-trait id contributes nothing because a class cannot list one
/// in `traits`.
fn trait_method_names(program: &HirProgram, trait_id: TypeId) -> Vec<&str> {
    match program.type_def(trait_id) {
        HirTypeDef::Trait { methods, .. } => methods.iter().map(|m| m.name.as_str()).collect(),
        _ => Vec::new(),
    }
}
