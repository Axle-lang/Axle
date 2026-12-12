//! The stdlib-trait source of trait-default grafts: a default body that
//! travels in the metadata (`HirTraitMethodExport::default_body`) and is
//! reconstructed against the implementing class.
//!
//! Entry: a class implements a stdlib trait. Exit: a reserved graft per
//! omitted defaulted method (pass 1), and its body rebuilt from the carried
//! export (pass 3) — only for the self-referential primitive bodies the stdlib
//! build admits (`default_body_graftable`).

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::naming;

use axle_ast::declaration::{ClassDecl, TraitDecl};

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, NodeIdAllocator, TraitDefaultImpl};
use axle_hir::visitor;
use axle_hir::visitor::HirVisitMut;
use axle_hir_exports::HirTraitExport;

use axle_hir_core::ty::hierarchy::{walk_ordered, Order};

use super::as_named;
use super::trait_default::ast_class_provides_method;
use super::trait_source::{DefaultGraft, TraitScope};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::stdlib_class::{map_user_ids, rebind_kind_class, remap_signature_ids};

/// Reserve a graft for every defaulted method a **stdlib trait** the class
/// implements carries a body for and the class omits. The metadata mirror of
/// the AST reservation `reserve_trait_default_grafts` makes, deduped against
/// grafts already recorded.
pub(super) fn reserve_metadata_grafts(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    classes: &HashMap<&str, &ClassDecl>,
    span: Span,
) {
    let scope = TraitScope {
        local: traits,
        ctx: &*ctx,
    };
    let names = metadata_default_method_names(c, &scope, classes);
    for graft in names {
        let already = ctx
            .program
            .trait_default_impls
            .iter()
            .any(|d| d.class_id == class_id && d.method_name == graft.method);
        if already {
            continue;
        }
        let placeholder = HirFunction::placeholder(naming::qualify(&c.name, &graft.method), span);
        let function = ctx.program.push_function(placeholder);
        ctx.program.record_trait_default_impl(TraitDefaultImpl {
            class_id,
            method_name: graft.method,
            trait_id: graft.trait_id,
            function,
        });
    }
}

/// A stdlib trait reached from a class's supertype list, with the name the
/// walk reached it by.
struct StdlibTrait<'m> {
    name: String,
    export: &'m HirTraitExport,
}

impl TraitScope<'_, '_> {
    /// The stdlib export a name denotes, unless this unit already resolves the
    /// name — a trait of the unit or of a dependency crate grafts via the AST
    /// path, and its supertraits belong to that path's walk, not this one.
    fn stdlib_export_named(&self, name: &str) -> Option<&HirTraitExport> {
        if self.node_named(name).is_some() {
            return None;
        }
        self.ctx
            .stdlib_meta
            .find_trait_any_module(name)
            .map(|(_, export)| export)
    }

    /// The stdlib traits class `c` implements, trait plus transitive `extends`,
    /// each once, in visit order: last-named first, the order the AST walk in
    /// [`super::supertypes`] resolves a default in. Reservation and fill both
    /// read it, so the trait that supplies a method is the same in both passes.
    #[must_use]
    fn stdlib_trait_closure(&self, c: &ClassDecl) -> Vec<StdlibTrait<'_>> {
        // `walk_ordered` visits its first seed first; the rule is last-named-wins.
        let mut seeds: Vec<String> = c
            .traits
            .iter()
            .filter_map(|t| as_named(t).map(str::to_string))
            .collect();
        seeds.reverse();
        let visited = walk_ordered(seeds, Order::Depth, |name: String| {
            self.stdlib_export_named(&name)
                .map(|export| export.extends.clone())
                .unwrap_or_default()
        });
        visited
            .into_iter()
            .filter_map(|name| {
                let export = self.stdlib_export_named(&name)?;
                Some(StdlibTrait { name, export })
            })
            .collect()
    }
}

/// The defaulted methods the class omits across every stdlib trait it
/// implements, each with the trait's id when the name lookup finds it.
fn metadata_default_method_names(
    c: &ClassDecl,
    scope: &TraitScope<'_, '_>,
    classes: &HashMap<&str, &ClassDecl>,
) -> Vec<DefaultGraft> {
    let mut out: Vec<DefaultGraft> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for StdlibTrait { name, export } in scope.stdlib_trait_closure(c) {
        let trait_id = scope.ctx.naming.ids.lookup_type(&name);
        for m in &export.methods {
            if m.default_body.is_none() {
                continue;
            }
            if ast_class_provides_method(c, classes, &m.name) {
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

/// Fill a graft reserved by [`reserve_metadata_grafts`] from the carried
/// metadata default body. A miss (carry-only state) leaves the reserved
/// placeholder's empty body — conformance already accepted the omission.
pub(super) fn fill_metadata_default(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    method_name: &str,
    fid: FunctionId,
) {
    if let Some(reconstructed) = reconstruct_metadata_default(ctx, c, class_id, traits, method_name)
    {
        ctx.program.set_function(fid, reconstructed);
    }
}

/// Reconstruct the carried default body of `method_name` onto the user class
/// `class_id`: its build-time `self` slot names the stdlib implementing class,
/// so map that id onto `class_id`; the build-guarded primitive body then needs
/// only a fresh-node-id walk (bounded cousin of `stdlib_class::generic_template`).
fn reconstruct_metadata_default(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    method_name: &str,
) -> Option<HirFunction> {
    let scope = TraitScope {
        local: traits,
        ctx: &*ctx,
    };
    let mut f = find_metadata_default_export(&scope, c, method_name)?;
    let mut type_map: HashMap<TypeId, TypeId> = HashMap::new();
    if let Some(sid) = f.params.first().and_then(|p| p.ty.peel_user_id()) {
        type_map.insert(sid, class_id);
    }
    remap_signature_ids(&mut f, &|id| type_map.get(&id).copied().unwrap_or(id));
    // Fresh node ids + node-type re-map, publishing the high-water mark back.
    ctx.with_node_ids(|ids| {
        MetaBodyRemap {
            type_map: &type_map,
            ids,
        }
        .visit_block(&mut f.body);
    });
    // Rebind onto the user class; `carried_body` keeps later transforms from
    // re-inserting the already-lowered body's cleanup (double-free).
    f.kind = rebind_kind_class(f.kind, class_id);
    f.name = naming::qualify(&c.name, method_name);
    f.carried_body = true;
    Some(f)
}

/// The carried default body for `method_name` from the first stdlib trait of
/// the class's closure that carries one; cloned to drop the borrow.
fn find_metadata_default_export(
    scope: &TraitScope<'_, '_>,
    c: &ClassDecl,
    method_name: &str,
) -> Option<HirFunction> {
    scope.stdlib_trait_closure(c).into_iter().find_map(|t| {
        t.export
            .methods
            .iter()
            .find(|m| m.name == method_name)
            .and_then(|m| m.default_body.clone())
    })
}

/// `HirVisitMut` re-allocating each expression's node id and re-mapping its
/// type — enough for the build-guarded primitive default body.
struct MetaBodyRemap<'a> {
    type_map: &'a HashMap<TypeId, TypeId>,
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for MetaBodyRemap<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        expr.id = self.ids.fresh();
        expr.ty = map_user_ids(&expr.ty, &|id| {
            self.type_map.get(&id).copied().unwrap_or(id)
        });
        visitor::walk_hir_expr_mut(self, expr);
    }
}
