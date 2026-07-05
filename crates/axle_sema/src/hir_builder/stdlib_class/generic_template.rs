//! Reconstruct a generic stdlib class's template method / constructor
//! from its carried `generic_body`, re-mapping the stdlib-build ids onto
//! the user program.
//!
//! Pipeline role: user-compilation synthesis of a generic stdlib class
//! (`HashMap` / `ArrayList` / `HashSet`). The class's pure-Axle method
//! bodies are lowered once at stdlib build time and travel in the
//! metadata as a full [`axle_hir::HirFunction`] on
//! [`HirFunctionExport::generic_body`]. Those bodies carry `TypeId` /
//! `FunctionId` ids **relative to the stdlib build program** — opaque
//! here. This module rebuilds each method as a real (non-native)
//! **template** function whose ids are translated into the user program
//! by name, then leaves the per-instantiation `TypeParam → arg`
//! substitution to [`super::instantiate`].
//!
//! Entry/exit invariant: on entry the owning class already has a fresh
//! `TypeId` (`class_id`); on exit each reconstructed function is pushed
//! onto `program.functions`, registered in `naming.ids.functions_by_name`
//! under its HIR name, and has `kind.class` rebound to `class_id`. The body
//! still holds `TypeParam`, so `hir_analyses::template_body` stamps it
//! `is_template_body` and codegen skips it; the concrete, emittable copy is
//! produced later by `clone_method_for_instance`.

use std::collections::HashMap;

use super::body_remap::{remap_stdlib_body, IdDrift, MethodSlotRemapper};
use super::instantiate::map_user_ids;
use super::synthesize;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::{GenericBodyRefs, HirFunctionExport};
use axle_hir::visitor::HirVisitMut;
use axle_hir::{FunctionId, HirFunctionKind, HirType, MethodId, StringId, TypeId};

/// Reconstruct one template method (or constructor) from its
/// `generic_body`, returning the new [`FunctionId`] — or `None` when the
/// export carries no `generic_body`.
///
/// The body's stdlib-relative ids are translated to the user program by
/// name (the only stable key across two independent `HirProgram`s):
/// every `User(stdlib_id)` / call-target class id is remapped via a
/// name table ([`GenericBodyRefs`]), and free-function call targets
/// through the function name table. `HirNodeId`s are re-allocated so the
/// stored template owns a unique id range in the user program.
///
/// Caller contract: both call sites gate on `export.generic_body.is_some()`,
/// so the `None` arm is the defensive floor (the invariant moved into the
/// signature), never a path they take.
pub(super) fn synthesise_generic_template_fn(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    class_name: &str,
    export: &HirFunctionExport,
    span: Span,
) -> Option<FunctionId> {
    let mut f = export.generic_body.clone()?;
    let refs = export.generic_body_refs.clone().unwrap_or_default();

    // `build_type_map` may reentrantly `synthesize` sibling classes (e.g. an
    // exception the body throws), each appending types/functions and advancing
    // the node-id counter — so it runs *before* the allocator is seeded below.
    let type_map = build_type_map(ctx, class_name, class_id, &refs, span);
    let fn_map = build_fn_map(ctx, &refs);
    let string_map = build_string_map(ctx, &refs);

    // The HIR visitor reaches the body tree but not the signature
    // annotations carried on the function struct — rewrite those here.
    let map_t = |t: &HirType| map_user_ids(t, &|id| *type_map.get(&id).unwrap_or(&id));
    for p in &mut f.params {
        p.ty = map_t(&p.ty);
    }
    f.return_type = map_t(&f.return_type);
    f.throws = f.throws.iter().map(&map_t).collect();
    for l in &mut f.locals {
        l.ty = map_t(&l.ty);
    }

    // Walk the body: remap embedded ids + re-allocate node ids from the
    // live lowering counter, then publish the high-water mark back so
    // later allocations stay unique (mirror of `substitute_body_types`).
    let remap = ctx
        .with_node_ids(|ids| remap_stdlib_body(&mut f.body, &type_map, &fn_map, &string_map, ids));
    // A body id with no user-program mapping is metadata drift — a
    // stale `stdlib_meta.bin` against the running compiler. Surface it as
    // a diagnostic rather than let the stdlib-relative id leak into the
    // user program (a wrong string literal / mis-linked call — CONV-001).
    if let Err(drift) = remap {
        let (what, id) = match drift {
            IdDrift::String(sid) => ("string-literal", sid.0),
            IdDrift::Function(fid) => ("function", fid.0),
        };
        ctx.err(SemanticError::stdlib_metadata_id_drift(what, id, span));
        return None;
    }

    // Rebind the method onto the user class. The body arrives non-native
    // and still holding `TypeParam`, so `template_body::run` stamps it as a
    // skipped template (CONV-001 — that pass owns the flag). The one new
    // fact is `carried_body`: the body already holds the stdlib build's
    // drop-insertion / refcount statements (the instance clone inherits the
    // flag), so those transforms must skip it — else the cleanup is inserted
    // twice (a double free). `push_function` assigns the real id.
    f.id = FunctionId::new(0);
    f.kind = rebind_kind_class(f.kind, class_id);
    f.carried_body = true;

    let name = f.name.clone();
    let fid = ctx.program.push_function(f);
    ctx.naming.ids.insert_function(name, fid);
    Some(fid)
}

/// Build the `stdlib TypeId → user TypeId` remap from the body's name
/// table. The body's own class name maps to `class_id` (the class under
/// synthesis); every other class name resolves through the naming table,
/// synthesising on demand (`synthesize` is idempotent and short-circuits
/// on `lookup_type`). An unresolvable name is dropped, leaving its id at
/// identity — a build-relative stdlib `TypeId` that, if it collides with a
/// user `TypeId`, is *not* surfaced by any later analysis and silently
/// reads the wrong class layout. This is only reached on metadata drift
/// (a sibling stdlib class renamed/removed); `synthesize` covers the
/// nominal case. Hardening this into a noisy failure on an unresolved
/// name is tracked in `.claude/roadmap/remaining.md`.
fn build_type_map(
    ctx: &mut LowerCtx,
    class_name: &str,
    class_id: TypeId,
    refs: &GenericBodyRefs,
    span: Span,
) -> HashMap<TypeId, TypeId> {
    let mut map = HashMap::with_capacity(refs.types.len());
    for (stdlib_id, name) in &refs.types {
        let user_id = if name == class_name {
            Some(class_id)
        } else {
            ctx.naming
                .ids
                .lookup_type(name)
                .or_else(|| synthesize(ctx, name, span))
        };
        if let Some(uid) = user_id {
            map.insert(TypeId::new(*stdlib_id), uid);
        }
    }
    map
}

/// Build the `stdlib FunctionId → user FunctionId` remap for the body's
/// free-function call targets, resolving each by its fully-qualified
/// name. Empty for the current collections (they call only their own
/// methods + compiler builtins); kept general so a future generic class
/// that calls a stdlib free function re-links correctly.
fn build_fn_map(ctx: &LowerCtx, refs: &GenericBodyRefs) -> HashMap<FunctionId, FunctionId> {
    let mut map = HashMap::with_capacity(refs.fns.len());
    for (stdlib_fid, qname) in &refs.fns {
        if let Some(uid) = ctx.naming.ids.lookup_function(qname) {
            map.insert(FunctionId::new(*stdlib_fid), uid);
        }
    }
    map
}

/// Re-intern each `StringLiteral` the body references into the user
/// program's string table, building the `stdlib StringId → user StringId`
/// remap. The serialised body's ids index the stdlib build's table; a
/// `throw E("…")` message would otherwise resolve to the wrong (or an
/// out-of-range) entry at codegen.
fn build_string_map(ctx: &mut LowerCtx, refs: &GenericBodyRefs) -> HashMap<StringId, StringId> {
    let mut map = HashMap::with_capacity(refs.strings.len());
    for (stdlib_id, content) in &refs.strings {
        let uid = ctx.program.intern_string(content.clone());
        map.insert(StringId::new(*stdlib_id), uid);
    }
    map
}

/// Re-map the `MethodId` slots of a generic class's reconstructed bodies
/// from the stdlib build's method ordering to the user program's.
///
/// The carried body addresses an internal `this.method(…)` call by
/// `MethodId` — a slot into the class's method table. The stdlib build
/// keeps the ctor in that table (at its source position); the user side
/// filters the ctor out of `export.methods` and appends it, so a stdlib
/// slot N lands at a different user slot. We match by name:
/// `stdlib slot → name` (from `export.method_slots`) →
/// `user slot` (the class's freshly-backfilled method table).
///
/// Runs once per class, **after** `synthesize` backfills the method list.
/// Only self-class (`class == class_id`) `Method` targets are remapped —
/// the bodies of the current collections call only their own methods.
pub(super) fn remap_template_method_slots(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    method_slots: &[String],
) {
    let user_methods: Vec<FunctionId> = match ctx.program.types.get(class_id.0 as usize) {
        Some((_, axle_hir::HirTypeDef::Class { methods, .. })) => methods.clone(),
        _ => return,
    };
    // user short-name → user slot, from the backfilled method table. The
    // name is the match key, so a duplicate short name would silently
    // overwrite a slot and mis-dispatch every internal call to it; a
    // well-formed class has unique member names, so a collision is drift —
    // assert it loudly rather than guess (CONV: debug-only invariant).
    let mut name_to_slot: HashMap<&str, MethodId> = HashMap::new();
    for (slot, fid) in user_methods.iter().enumerate() {
        if let Some(f) = ctx.program.functions.get(fid.0 as usize) {
            let short = axle_hir::naming::short_method_name(&f.name);
            let prev = name_to_slot.insert(short, MethodId::new(slot as u32));
            debug_assert!(
                prev.is_none(),
                "duplicate short method name `{short}` while remapping slots \
                 for type {} — internal calls would mis-dispatch",
                class_id.0
            );
        }
    }
    // stdlib slot → user slot (None when a name has no user counterpart).
    let slot_map: Vec<Option<MethodId>> = method_slots
        .iter()
        .map(|name| name_to_slot.get(name.as_str()).copied())
        .collect();

    for fid in &user_methods {
        let Some(f) = ctx.program.functions.get_mut(fid.0 as usize) else {
            continue;
        };
        if f.is_native {
            continue;
        }
        let mut remap = MethodSlotRemapper {
            class: class_id,
            slot_map: &slot_map,
        };
        remap.visit_block(&mut f.body);
    }
}

/// Rebind a method-shaped `kind` onto the user class id, carrying the
/// `self_param` slot through. `Free` has no class to rebind. Mirror of
/// `method_clone::rebind_kind_class` (kept local so the synthesis path
/// and the instantiation path stay decoupled; both are exhaustive, so a
/// new `HirFunctionKind` breaks both).
fn rebind_kind_class(kind: HirFunctionKind, class_id: TypeId) -> HirFunctionKind {
    match kind {
        HirFunctionKind::Method { self_param, .. } => HirFunctionKind::Method {
            class: class_id,
            self_param,
        },
        HirFunctionKind::StaticMethod { .. } => HirFunctionKind::StaticMethod { class: class_id },
        HirFunctionKind::Constructor { self_param, .. } => HirFunctionKind::Constructor {
            class: class_id,
            self_param,
        },
        HirFunctionKind::Destructor { self_param, .. } => HirFunctionKind::Destructor {
            class: class_id,
            self_param,
        },
        HirFunctionKind::Free => HirFunctionKind::Free,
    }
}
