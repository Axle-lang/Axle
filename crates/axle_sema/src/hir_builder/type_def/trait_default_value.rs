//! Grafting trait default method bodies onto an implementing struct.
//!
//! Value-type sibling of [`super::trait_default`]. A `trait` method may carry
//! a default body; a struct that implements the trait but omits the method
//! inherits it. The default *body* stays on the AST `TraitDecl` (its
//! `this.<method>()` / `this.<field>` references resolve only against a
//! concrete implementer), so for each implementing struct that omits a
//! defaulted method a free `HirFunction` (leading `self : HeapOwned<User>`,
//! the struct's pointer receiver) is recorded in
//! `HirProgram::trait_default_impls`. The value→trait box shim reads that
//! table (`trait_default_impl_for`) so a call through a trait-typed receiver
//! reaches the grafted body, and conformance treats the omission as satisfied.
//!
//! Work is split like the class path: pass 1 ([`reserve_struct_default_grafts`],
//! from `preregister_ids::on_struct`) reserves the `FunctionId` and records the
//! decision from the AST; pass 3 ([`fill_struct_default_bodies`], from
//! `lower_decls::on_struct`) lowers each reserved body once the struct's own
//! members exist. Enums use a by-value receiver and are not grafted here.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function;
use axle_ast::declaration::{StructDecl, TraitDecl, TraitMethod};
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, HirFunction, TraitDefaultImpl, TypeId};
use std::collections::{HashMap, HashSet};

/// Reserve a `FunctionId` and record a `trait_default_impls` entry for every
/// defaulted trait method struct `s` omits — the graft decision, taken from
/// the AST so a call site lowered before the struct is declared still resolves.
/// The placeholder body is filled in pass 3 by [`fill_struct_default_bodies`].
pub(in crate::hir_builder) fn reserve_struct_default_grafts(
    ctx: &mut LowerCtx,
    s: &StructDecl,
    struct_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    let methods: Vec<String> = defaulted_grafts(s, traits)
        .iter()
        .map(|m| m.name.clone())
        .collect();
    for method_name in methods {
        let placeholder = HirFunction::placeholder(naming::qualify(&s.name, &method_name), span);
        let function = ctx.program.push_function(placeholder);
        ctx.program.trait_default_impls.push(TraitDefaultImpl {
            class_id: struct_id,
            method_name,
            function,
        });
    }
}

/// Fill the body of every trait-default graft pass 1 reserved for `struct_id`.
/// Runs in pass 3 after the struct's own members are lowered, so the default
/// body's `this.<member>` references resolve.
pub(in crate::hir_builder) fn fill_struct_default_bodies(
    ctx: &mut LowerCtx,
    s: &StructDecl,
    struct_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    let pending: Vec<(FunctionId, String)> = ctx
        .program
        .trait_default_impls
        .iter()
        .filter(|d| d.class_id == struct_id)
        .map(|d| (d.function, d.method_name.clone()))
        .collect();
    if pending.is_empty() {
        return;
    }
    let impl_traits = implemented_traits(s, traits);
    for (fid, method_name) in pending {
        let ast_method = impl_traits
            .iter()
            .flat_map(|t| &t.methods)
            .find(|m| m.name == method_name && m.default_body.is_some());
        if let Some(m) = ast_method {
            if let Some(default_body) = &m.default_body {
                let key = naming::qualify(&s.name, &m.name);
                let hir_fn =
                    function::convert_default_method(ctx, &key, struct_id, m, default_body, span);
                ctx.program.set_function(fid, hir_fn);
            }
        }
    }
}

/// The defaulted trait methods struct `s` omits, deduped by name — the set to
/// graft. Decided purely from the AST: a method the struct declares as its own
/// member wins over the default and is left out.
fn defaulted_grafts<'a>(
    s: &StructDecl,
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitMethod> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<&'a TraitMethod> = Vec::new();
    for tdecl in implemented_traits(s, traits) {
        for m in &tdecl.methods {
            if m.default_body.is_none() {
                continue;
            }
            if struct_provides_method(s, &m.name) {
                continue;
            }
            if seen.insert(m.name.as_str()) {
                out.push(m);
            }
        }
    }
    out
}

/// Whether struct `s` declares an inherent method named `method`, which wins
/// over a trait default.
fn struct_provides_method(s: &StructDecl, method: &str) -> bool {
    s.methods.iter().any(|m| m.name == method)
}

/// The transitive set of trait declarations struct `s` implements, resolved by
/// name through the AST trait map (order-independent — reads no trait HIR).
fn implemented_traits<'a>(
    s: &StructDecl,
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitDecl> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<&'a TraitDecl> = Vec::new();
    let mut stack: Vec<String> = s.implements.clone();
    while let Some(name) = stack.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(tdecl) = traits.get(name.as_str()) {
            out.push(tdecl);
            for st in &tdecl.supertraits {
                if let Some(sn) = super::as_named(st) {
                    stack.push(sn.to_string());
                }
            }
        }
    }
    out
}
