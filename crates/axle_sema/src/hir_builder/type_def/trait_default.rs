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
//!
//! A second source is a **stdlib trait** the class `implements`: its default
//! bodies are carried in the metadata (`HirTraitMethodExport::default_body`),
//! so the same two-pass graft reconstructs them cross-crate
//! ([`reserve_metadata_grafts`] / [`fill_metadata_default`]). That path
//! relocates only the self-referential primitive bodies the build carries
//! (guarded by `default_body_graftable`); richer ones need a shared remapper.

use super::as_named;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function;
use axle_ast::declaration::{ClassDecl, ClassMember, TraitDecl, TraitMethod};
use axle_diagnostics::Span;
use axle_hir::{
    naming, FunctionId, HirBlock, HirExpr, HirFunction, HirFunctionKind, HirType, HirVisitMut,
    NodeIdAllocator, TraitDefaultImpl, TypeId,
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
    reserve_metadata_grafts(ctx, c, class_id, traits, classes, span);
}

/// Reserve a graft for every defaulted method a **stdlib trait** the class
/// implements carries a body for and the class omits. The metadata mirror of
/// the AST reservation above, deduped against grafts already recorded.
fn reserve_metadata_grafts(
    ctx: &mut LowerCtx,
    c: &ClassDecl,
    class_id: TypeId,
    traits: &HashMap<&str, &TraitDecl>,
    classes: &HashMap<&str, &ClassDecl>,
    span: Span,
) {
    let names = metadata_default_method_names(ctx, c, traits, classes);
    for method_name in names {
        let already = ctx
            .program
            .trait_default_impls
            .iter()
            .any(|d| d.class_id == class_id && d.method_name == method_name);
        if already {
            continue;
        }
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

/// Names of the defaulted methods the class omits across every stdlib trait
/// it implements (trait plus transitive `extends`). A name already in the AST
/// trait map is skipped — that trait grafts via the AST path.
fn metadata_default_method_names(
    ctx: &LowerCtx,
    c: &ClassDecl,
    ast_traits: &HashMap<&str, &TraitDecl>,
    classes: &HashMap<&str, &ClassDecl>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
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
        if ast_traits.contains_key(name.as_str()) {
            continue; // an AST trait grafts via the AST path
        }
        let Some((_, export)) = ctx.stdlib_meta.find_trait_any_module(&name) else {
            continue;
        };
        for m in &export.methods {
            if m.default_body.is_none() {
                continue;
            }
            if ast_class_provides_method(c, classes, &m.name) {
                continue;
            }
            if seen.insert(m.name.clone()) {
                out.push(m.name.clone());
            }
        }
        for parent in &export.extends {
            stack.push(parent.clone());
        }
    }
    out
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
        let ast_method = impl_traits
            .iter()
            .flat_map(|t| &t.methods)
            .find(|m| m.name == method_name && m.default_body.is_some());
        match ast_method {
            Some(m) => {
                let Some(default_body) = &m.default_body else {
                    continue;
                };
                let key = naming::qualify(&c.name, &m.name);
                let hir_fn =
                    function::convert_default_method(ctx, &key, class_id, m, default_body, span);
                ctx.program.set_function(fid, hir_fn);
            }
            // No AST default — the reserved graft came from a stdlib trait;
            // reconstruct the carried metadata body.
            None => fill_metadata_default(ctx, c, class_id, &method_name, fid),
        }
    }
}

/// Fill a graft reserved by [`reserve_metadata_grafts`] from the carried
/// metadata default body. A miss (carry-only state) leaves the reserved
/// placeholder's empty body — conformance already accepted the omission.
fn fill_metadata_default(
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
    // Signature annotations the body walk does not reach.
    for p in &mut f.params {
        p.ty = remap_type(&p.ty, &type_map);
    }
    f.return_type = remap_type(&f.return_type, &type_map);
    f.throws = f.throws.iter().map(|t| remap_type(t, &type_map)).collect();
    for l in &mut f.locals {
        l.ty = remap_type(&l.ty, &type_map);
    }
    // Fresh node ids + node-type re-map, publishing the high-water mark back.
    let mut ids = NodeIdAllocator::new(ctx.next_hir_node_id());
    MetaBodyRemap {
        type_map: &type_map,
        ids: &mut ids,
    }
    .visit_block(&mut f.body);
    let next = ids.high_water();
    ctx.program.next_node_id = next;
    ctx.set_next_hir_node_id(next);
    // Rebind onto the user class; `carried_body` keeps later transforms from
    // re-inserting the already-lowered body's cleanup (double-free).
    let self_param = match &f.kind {
        HirFunctionKind::Method { self_param, .. } => Some(*self_param),
        _ => None,
    };
    if let Some(self_param) = self_param {
        f.kind = HirFunctionKind::Method {
            class: class_id,
            self_param,
        };
    }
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

/// Rebuild a type with every `User(stdlib_id)` translated through `map`
/// (identity for an unmapped id). Only the wrappers the carried `self` slot
/// can wear are rebuilt — the sole place the stdlib-class id appears in a
/// build-guarded default's signature; any other shape falls through unchanged.
fn remap_type(ty: &HirType, map: &HashMap<TypeId, TypeId>) -> HirType {
    let m = |id: TypeId| map.get(&id).copied().unwrap_or(id);
    match ty {
        HirType::User(id) => HirType::User(m(*id)),
        HirType::HeapOwned(i) => HirType::HeapOwned(Box::new(remap_type(i, map))),
        HirType::HeapShared(i) => HirType::HeapShared(Box::new(remap_type(i, map))),
        HirType::HeapWeak(i) => HirType::HeapWeak(Box::new(remap_type(i, map))),
        HirType::Borrow(i) => HirType::Borrow(Box::new(remap_type(i, map))),
        HirType::Nullable(i) => HirType::Nullable(Box::new(remap_type(i, map))),
        HirType::ArenaRef(i, r) => HirType::ArenaRef(Box::new(remap_type(i, map)), *r),
        other => other.clone(),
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
        expr.ty = remap_type(&expr.ty, self.type_map);
        axle_hir::visitor::walk_hir_expr_mut(self, expr);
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
