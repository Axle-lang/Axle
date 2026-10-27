//! The stdlib-trait source of trait-default grafts: a default body that
//! travels in the metadata (`HirTraitMethodExport::default_body`) and is
//! reconstructed against the implementing class.
//!
//! Entry: a class implements a stdlib trait. Exit: a reserved graft per
//! omitted defaulted method (pass 1), and its body rebuilt from the carried
//! export (pass 3) — only for the self-referential primitive bodies the stdlib
//! build admits (`default_body_graftable`).

use std::collections::{HashMap, HashSet};

use axle_ast::declaration::{ClassDecl, TraitDecl};
use axle_diagnostics::Span;
use axle_hir::{
    naming, visitor, FunctionId, HirExpr, HirFunction, HirType, HirVisitMut, NodeIdAllocator,
    TraitDefaultImpl, TypeId,
};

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

/// The defaulted methods the class omits across every stdlib trait it
/// implements (trait plus transitive `extends`), each with the trait's id when
/// the name lookup finds it. A name the scope already resolves — a trait of
/// this unit or of a dependency crate — is skipped: that trait grafts via the
/// AST path.
fn metadata_default_method_names(
    c: &ClassDecl,
    scope: &TraitScope<'_, '_>,
    classes: &HashMap<&str, &ClassDecl>,
) -> Vec<DefaultGraft> {
    let mut out: Vec<DefaultGraft> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = c
        .traits
        .iter()
        .filter_map(|t| as_named(t).map(str::to_string))
        .collect();
    while let Some(name) = stack.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        if scope.node_named(&name).is_some() {
            continue; // an AST trait grafts via the AST path
        }
        let Some((_, export)) = scope.ctx.stdlib_meta.find_trait_any_module(&name) else {
            continue;
        };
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
        for parent in &export.extends {
            stack.push(parent.clone());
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
    method_name: &str,
    fid: FunctionId,
) {
    if let Some(reconstructed) = reconstruct_metadata_default(ctx, c, class_id, method_name) {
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
    method_name: &str,
) -> Option<HirFunction> {
    let mut f = find_metadata_default_export(ctx, c, method_name)?;
    let mut type_map: HashMap<TypeId, TypeId> = HashMap::new();
    if let Some(sid) = f.params.first().and_then(|p| peel_user_id(&p.ty)) {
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

/// The carried default body for `method_name` among the stdlib traits the
/// class implements (trait plus transitive `extends`); cloned to drop the borrow.
fn find_metadata_default_export(
    ctx: &LowerCtx,
    c: &ClassDecl,
    method_name: &str,
) -> Option<HirFunction> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = c
        .traits
        .iter()
        .filter_map(|t| as_named(t).map(str::to_string))
        .collect();
    while let Some(name) = stack.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        let Some((_, export)) = ctx.stdlib_meta.find_trait_any_module(&name) else {
            continue;
        };
        if let Some(body) = export
            .methods
            .iter()
            .find(|m| m.name == method_name)
            .and_then(|m| m.default_body.as_ref())
        {
            return Some(body.clone());
        }
        for parent in &export.extends {
            stack.push(parent.clone());
        }
    }
    None
}

/// Recover the `User(TypeId)` under the carried `self` slot's wrappers.
fn peel_user_id(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(i)
        | HirType::HeapShared(i)
        | HirType::HeapWeak(i)
        | HirType::Borrow(i)
        | HirType::Nullable(i) => peel_user_id(i),
        HirType::ArenaRef(i, _) => peel_user_id(i),
        _ => None,
    }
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
