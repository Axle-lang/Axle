//! Grafting trait default method bodies onto an implementing class.
//!
//! A `trait` method may carry a default body. A class that implements the
//! trait but omits the method should inherit that body. The contract (the
//! method signatures) lowers to `HirTypeDef::Trait`, but the default *body*
//! stays on the AST `TraitDecl` — it can only be lowered against a concrete
//! implementing class (its `this.<method>()` / `this.<field>` references
//! resolve there). So for each implementing class that omits a defaulted
//! method, a free `HirFunction` (leading `self : HeapOwned<User(class)>`) is
//! recorded in `HirProgram::trait_default_impls`. Method-call resolution
//! reads that table as a fallback (`HirCallTarget::Function`), and
//! `hir_analyses::trait_vtables` fills the same body into the class's
//! dispatch row so a call through a trait-typed receiver dispatches to it.
//! Codegen needs no change (CONV-001).
//!
//! The work is split across two passes so a call lowered **before** the
//! class is declared still resolves:
//! - pass 1 ([`preregister_ids`]) reserves the `FunctionId` and records the
//!   `trait_default_impls` entry — the *decision* of which methods to graft,
//!   taken from the AST ([`defaulted_grafts`]) so it needs no class HIR;
//! - pass 3 ([`fill_trait_default_bodies`], from `lower_decls::on_class`)
//!   lowers each reserved entry's body, once the class's members exist.

use super::as_named;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function;
use axle_ast::declaration::{ClassDecl, ClassMember, TraitDecl, TraitMethod};
use axle_diagnostics::Span;
use axle_hir::{
    naming, FunctionId, HirBlock, HirFunction, HirFunctionKind, TraitDefaultImpl, TypeId,
};
use std::collections::{HashMap, HashSet};

/// Reserve a `FunctionId` and record a `trait_default_impls` entry for every
/// defaulted trait method `c` omits. Called from pass 1 (`preregister_ids`):
/// reserving the id and the dispatch entry up front makes the graft visible
/// to a call site lowered before the class is declared, so
/// `try_trait_default_method` resolves it instead of raising `E0015`. The
/// placeholder body is overwritten in pass 3 by [`fill_trait_default_bodies`].
pub(in crate::hir_builder) fn reserve_trait_default_grafts(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    classes: &HashMap<&str, &ClassDecl>,
    span: Span,
) {
    // Collect the names up front so the borrow of the AST maps is released
    // before the placeholder pushes below.
    let methods: Vec<String> = defaulted_grafts(c, traits, classes)
        .iter()
        .map(|m| m.name.clone())
        .collect();
    for method_name in methods {
        let placeholder = HirFunction {
            kind: HirFunctionKind::Free,
            name: naming::qualify(&c.name, &method_name),
            body: HirBlock::empty(span),
            span,
            ..Default::default()
        };
        let function = ctx.program.push_function(placeholder);
        ctx.program.trait_default_impls.push(TraitDefaultImpl {
            class_id,
            method_name,
            function,
        });
    }
}

/// The defaulted trait methods class `c` omits, deduped by name — the set to
/// graft. Decided purely from the AST (the trait map for default bodies, the
/// class map for the base chain), so pass 1 can reserve a `FunctionId` for
/// each before any class HIR exists. A method the class provides (own member
/// or inherited from a base class) is left out: the class body wins.
fn defaulted_grafts<'a>(
    c: &ClassDecl,
    traits: &HashMap<&str, &'a TraitDecl>,
    classes: &HashMap<&str, &ClassDecl>,
) -> Vec<&'a TraitMethod> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<&'a TraitMethod> = Vec::new();
    for tdecl in implemented_traits(c, traits) {
        for m in &tdecl.methods {
            if m.default_body.is_none() {
                continue;
            }
            if ast_class_provides_method(c, classes, &m.name) {
                continue;
            }
            // Reachable through several supertraits — graft only once.
            if seen.insert(m.name.as_str()) {
                out.push(m);
            }
        }
    }
    out
}

/// Fill the body of every trait-default graft pass 1 reserved for `class_id`.
/// Each `trait_default_impls` entry for the class names a method whose default
/// body lives on one of the implemented traits' AST; lower it into the
/// reserved `FunctionId`. Runs in pass 3 after the class's own members are
/// lowered, so the body's `this.<member>` references resolve.
pub(in crate::hir_builder) fn fill_trait_default_bodies(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    // Snapshot the reserved `(fid, method)` pairs so the immutable borrow of
    // `trait_default_impls` is released before the mutable `convert` calls.
    let pending: Vec<(FunctionId, String)> = ctx
        .program
        .trait_default_impls
        .iter()
        .filter(|d| d.class_id == class_id)
        .map(|d| (d.function, d.method_name.clone()))
        .collect();
    if pending.is_empty() {
        return;
    }
    let impl_traits = implemented_traits(c, traits);
    for (fid, method_name) in pending {
        let Some(m) = impl_traits
            .iter()
            .flat_map(|t| &t.methods)
            .find(|m| m.name == method_name && m.default_body.is_some())
        else {
            continue;
        };
        let Some(default_body) = &m.default_body else {
            continue;
        };
        let key = naming::qualify(&c.name, &m.name);
        let hir_fn = function::convert_default_method(ctx, &key, class_id, m, default_body, span);
        ctx.program.set_function(fid, hir_fn);
    }
}

/// Whether class `c` (or any class in its AST base chain) declares a method
/// named `method` as a real member — i.e. provides its own body, which wins
/// over a trait default. A `base` that is not a user class in this unit (a
/// stdlib-synthesised base, absent from `classes`) ends the walk; its native
/// methods carry no dotted name and never satisfy the trait contract by
/// simple name anyway, so the conformance pass already treats them as absent.
fn ast_class_provides_method(
    c: &ClassDecl,
    classes: &HashMap<&str, &ClassDecl>,
    method: &str,
) -> bool {
    let mut current = Some(c);
    let mut seen: HashSet<&str> = HashSet::new();
    while let Some(cd) = current {
        if !seen.insert(cd.name.as_str()) {
            break;
        }
        let declares = cd
            .members
            .iter()
            .any(|m| matches!(m, ClassMember::Method(meth) if meth.name == method));
        if declares {
            return true;
        }
        current = cd
            .base_class
            .as_ref()
            .and_then(as_named)
            .and_then(|name| classes.get(name).copied());
    }
    false
}

/// The transitive set of trait declarations the class implements, resolved
/// by name through the AST trait map (order-independent — it does not read
/// any trait's HIR, which may not be lowered yet). A supertype name that is
/// not a trait (the base class) is simply absent from the map and skipped.
fn implemented_traits<'a>(
    c: &ClassDecl,
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitDecl> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<&'a TraitDecl> = Vec::new();
    let mut stack: Vec<String> = c
        .base_class
        .iter()
        .chain(c.traits.iter())
        .filter_map(|ty| as_named(ty).map(str::to_string))
        .collect();
    while let Some(name) = stack.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(tdecl) = traits.get(name.as_str()) {
            out.push(tdecl);
            for st in &tdecl.supertraits {
                if let Some(sn) = as_named(st) {
                    stack.push(sn.to_string());
                }
            }
        }
    }
    out
}
