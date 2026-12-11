//! Grafting trait default method bodies onto an implementing struct or enum.
//!
//! Value-type sibling of [`super::trait_default`]. A `trait` method may carry
//! a default body; a value type that implements the trait but omits the method
//! inherits it. The default *body* stays on the AST `TraitDecl` (its
//! `self.<method>()` / `self.<field>` references resolve only against a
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
//!
//! The traits come from the same [`super::trait_source::TraitScope`] the class
//! path reads, so a trait of a dependency crate grafts onto a value type exactly
//! as onto a class.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;

use axle_ast::declaration::{EnumDecl, FunctionDecl, StructDecl, TraitDecl};
use axle_hir::program::{HirFunction, TraitDefaultImpl};

use super::supertypes::value_traits;
use super::trait_default_carry::DependencyGraft;
use super::trait_source::{DefaultGraft, TraitScope, VisibleTrait};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::{self, DefaultReceiver};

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
/// the default body's `self.<member>` references resolve.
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
        DefaultReceiver::Pointer,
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
        DefaultReceiver::Value,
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
    let scope = TraitScope {
        local: traits,
        ctx: &*ctx,
    };
    let method_names = defaulted_grafts(decl, &scope);
    for graft in method_names {
        let placeholder = HirFunction::placeholder(naming::qualify(decl.name, &graft.method), span);
        let function = ctx.program.push_function(placeholder);
        ctx.program.record_trait_default_impl(TraitDefaultImpl {
            class_id: type_id,
            method_name: graft.method,
            trait_id: graft.trait_id,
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
    receiver: DefaultReceiver,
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
    let scope = TraitScope {
        local: traits,
        ctx: &*ctx,
    };
    let impl_traits = value_traits(decl.implements, &scope);
    for (fid, method_name) in pending {
        let ast_method = impl_traits
            .iter()
            .find_map(|visible| Some((visible, visible.defaulted_method(&method_name)?)));
        let Some((visible, m)) = ast_method else {
            continue;
        };
        let Some(default_body) = &m.default_body else {
            continue;
        };
        let lowered = match visible {
            VisibleTrait::Local(trait_decl) => {
                let serves = ctx.naming.ids.lookup_type(&trait_decl.name);
                let key = naming::qualify(decl.name, &m.name);
                Some(function::convert_default_method(
                    ctx,
                    function::LocalDefault {
                        key: &key,
                        owner: type_id,
                        receiver,
                        method: m,
                        body: default_body,
                        serves,
                    },
                    span,
                ))
            }
            VisibleTrait::Dependency { id, .. } => DependencyGraft {
                owner_name: decl.name,
                owner: type_id,
                receiver,
                trait_id: *id,
                method: m,
            }
            .lower(ctx, span),
        };
        if let Some(hir_fn) = lowered {
            ctx.program.set_function(fid, hir_fn);
        }
    }
}

/// The names of the defaulted trait methods a value type omits, deduped — the
/// set to graft. Decided purely from the AST: a method the type declares as its
/// own member wins over the default and is left out.
fn defaulted_grafts(decl: &ValueTypeDecl, scope: &TraitScope<'_, '_>) -> Vec<DefaultGraft> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<DefaultGraft> = Vec::new();
    for visible in value_traits(decl.implements, scope) {
        let trait_id = match &visible {
            VisibleTrait::Local(decl) => scope.ctx.naming.ids.lookup_type(&decl.name),
            VisibleTrait::Dependency { id, .. } => Some(*id),
        };
        for m in &visible.decl().methods {
            if m.default_body.is_none() {
                continue;
            }
            if type_provides_method(decl.methods, &m.name) {
                continue;
            }
            if seen.insert(m.name.clone()) {
                out.push(DefaultGraft {
                    method: m.name.clone(),
                    trait_id,
                });
            }
        }
    }
    out
}

/// Whether the value type declares an inherent method named `method`, which
/// wins over a trait default.
fn type_provides_method(methods: &[FunctionDecl], method: &str) -> bool {
    methods.iter().any(|m| m.member_name() == method)
}
