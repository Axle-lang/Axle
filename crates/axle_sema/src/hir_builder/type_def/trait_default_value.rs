//! Grafting trait default method bodies onto an implementing struct or enum.
//!
//! Value-type sibling of [`super::trait_default`]. A `trait` method may carry
//! a default body; a value type that implements the trait but omits the method
//! inherits it. The default *body* stays on the AST `TraitDecl` (its
//! `this.<method>()` / `this.<field>` references resolve only against a
//! concrete implementer), so for each implementer that omits a defaulted
//! method a free `HirFunction` is recorded in `HirProgram::trait_default_impls`.
//! The value→trait box shim reads that table (`trait_default_impl_for`) so a
//! call through a trait-typed receiver reaches the grafted body, and
//! conformance treats the omission as satisfied.
//!
//! The two value kinds differ only in the receiver shape of the grafted body:
//! a **struct** takes `self` by pointer (`self : HeapOwned<User>`, like an
//! inherent struct method), an **enum** takes it **by value** (`self : User`,
//! like an inherent enum method) so `match this` in the default reads the
//! variant tag. The box shim inspects the grafted body's own `self` slot and
//! passes the receiver in that shape.
//!
//! Work is split like the class path: pass 1 ([`reserve_struct_default_grafts`]
//! / [`reserve_enum_default_grafts`], from `preregister_ids`) reserves the
//! `FunctionId` and records the decision from the AST; pass 3
//! ([`fill_struct_default_bodies`] / [`fill_enum_default_bodies`], from
//! `lower_decls`) lowers each reserved body once the value type's own members
//! exist.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function;
use axle_ast::declaration::{EnumDecl, FunctionDecl, StructDecl, TraitDecl, TraitMethod};
use axle_diagnostics::Span;
use axle_hir::{naming, FunctionId, HirFunction, TraitDefaultImpl, TypeId};
use std::collections::{HashMap, HashSet};

/// The value-type members the graft reads: its name, the traits it names, and
/// the inherent methods that win over a default. A cohesive view over the
/// common shape of `StructDecl` / `EnumDecl` so the two paths share one graft
/// machinery instead of threading three parallel slices (CONV-014).
struct ValueTypeDecl<'a> {
    name: &'a str,
    implements: &'a [String],
    methods: &'a [FunctionDecl],
}

impl<'a> ValueTypeDecl<'a> {
    fn of_struct(s: &'a StructDecl) -> Self {
        Self {
            name: &s.name,
            implements: &s.implements,
            methods: &s.methods,
        }
    }

    fn of_enum(e: &'a EnumDecl) -> Self {
        Self {
            name: &e.name,
            implements: &e.implements,
            methods: &e.methods,
        }
    }
}

/// Receiver shape of a grafted default body — a struct takes `self` by
/// pointer, an enum by value. Decides which `function::convert_*` builds the
/// body in pass 3.
#[derive(Clone, Copy)]
enum GraftReceiver {
    /// `self : HeapOwned<User(struct)>` — an inherent-struct-method receiver.
    Pointer,
    /// `self : User(enum)` — a by-value enum receiver.
    Value,
}

/// Reserve a `FunctionId` and record a `trait_default_impls` entry for every
/// defaulted trait method struct `s` omits.
pub(in crate::hir_builder) fn reserve_struct_default_grafts(
    ctx: &mut LowerCtx,
    s: &StructDecl,
    struct_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    reserve_default_grafts(ctx, &ValueTypeDecl::of_struct(s), struct_id, traits, span);
}

/// Reserve a `FunctionId` and record a `trait_default_impls` entry for every
/// defaulted trait method enum `e` omits — the value-type mirror of
/// [`reserve_struct_default_grafts`] for the enum body.
pub(in crate::hir_builder) fn reserve_enum_default_grafts(
    ctx: &mut LowerCtx,
    e: &EnumDecl,
    enum_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    reserve_default_grafts(ctx, &ValueTypeDecl::of_enum(e), enum_id, traits, span);
}

/// Fill the body of every trait-default graft pass 1 reserved for struct
/// `struct_id`. Runs in pass 3 after the struct's own members are lowered, so
/// the default body's `this.<member>` references resolve.
pub(in crate::hir_builder) fn fill_struct_default_bodies(
    ctx: &mut LowerCtx,
    s: &StructDecl,
    struct_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    fill_default_bodies(
        ctx,
        &ValueTypeDecl::of_struct(s),
        struct_id,
        traits,
        GraftReceiver::Pointer,
        span,
    );
}

/// Fill the body of every trait-default graft pass 1 reserved for enum
/// `enum_id`, with a by-value receiver so `match this` reads the variant tag.
pub(in crate::hir_builder) fn fill_enum_default_bodies(
    ctx: &mut LowerCtx,
    e: &EnumDecl,
    enum_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    fill_default_bodies(
        ctx,
        &ValueTypeDecl::of_enum(e),
        enum_id,
        traits,
        GraftReceiver::Value,
        span,
    );
}

/// Shared pass-1 reservation over a value type — the graft *decision*, taken
/// from the AST so a call site lowered before the type is declared still
/// resolves the default. The placeholder body is filled in pass 3 by
/// [`fill_default_bodies`].
fn reserve_default_grafts(
    ctx: &mut LowerCtx,
    decl: &ValueTypeDecl,
    type_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    span: Span,
) {
    let method_names: Vec<String> = defaulted_grafts(decl, traits)
        .iter()
        .map(|m| m.name.clone())
        .collect();
    for method_name in method_names {
        let placeholder = HirFunction::placeholder(naming::qualify(decl.name, &method_name), span);
        let function = ctx.program.push_function(placeholder);
        ctx.program.trait_default_impls.push(TraitDefaultImpl {
            class_id: type_id,
            method_name,
            function,
        });
    }
}

/// Shared pass-3 body fill. Looks up each reserved graft for `type_id`,
/// re-resolves its AST default body, and lowers it with the receiver shape the
/// value kind demands.
fn fill_default_bodies(
    ctx: &mut LowerCtx,
    decl: &ValueTypeDecl,
    type_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    receiver: GraftReceiver,
    span: Span,
) {
    let pending: Vec<(FunctionId, String)> = ctx
        .program
        .trait_default_impls
        .iter()
        .filter(|d| d.class_id == type_id)
        .map(|d| (d.function, d.method_name.clone()))
        .collect();
    if pending.is_empty() {
        return;
    }
    let impl_traits = implemented_traits(decl.implements, traits);
    for (fid, method_name) in pending {
        let ast_method = impl_traits
            .iter()
            .flat_map(|t| &t.methods)
            .find(|m| m.name == method_name && m.default_body.is_some());
        let Some(m) = ast_method else { continue };
        let Some(default_body) = &m.default_body else {
            continue;
        };
        let key = naming::qualify(decl.name, &m.name);
        let hir_fn = match receiver {
            GraftReceiver::Pointer => {
                function::convert_default_method(ctx, &key, type_id, m, default_body, span)
            }
            GraftReceiver::Value => {
                function::convert_default_method_value(ctx, &key, type_id, m, default_body, span)
            }
        };
        ctx.program.set_function(fid, hir_fn);
    }
}

/// The defaulted trait methods a value type omits, deduped by name — the set to
/// graft. Decided purely from the AST: a method the type declares as its own
/// member wins over the default and is left out.
fn defaulted_grafts<'a>(
    decl: &ValueTypeDecl,
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitMethod> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out: Vec<&'a TraitMethod> = Vec::new();
    for tdecl in implemented_traits(decl.implements, traits) {
        for m in &tdecl.methods {
            if m.default_body.is_none() {
                continue;
            }
            if type_provides_method(decl.methods, &m.name) {
                continue;
            }
            if seen.insert(m.name.as_str()) {
                out.push(m);
            }
        }
    }
    out
}

/// Whether the value type declares an inherent method named `method`, which
/// wins over a trait default.
fn type_provides_method(methods: &[FunctionDecl], method: &str) -> bool {
    methods.iter().any(|m| m.name == method)
}

/// The transitive set of trait declarations a value type implements, resolved
/// by name through the AST trait map (order-independent — reads no trait HIR).
fn implemented_traits<'a>(
    implements: &[String],
    traits: &HashMap<&str, &'a TraitDecl>,
) -> Vec<&'a TraitDecl> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<&'a TraitDecl> = Vec::new();
    let mut stack: Vec<String> = implements.to_vec();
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
