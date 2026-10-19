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

use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::{GenericBodyRefs, HirFunctionExport};
use axle_hir::visitor::HirVisitMut;
use axle_hir::{naming, FunctionId, HirType, HirTypeDef, MethodId, StringId, TypeId};

use super::abstract_instances::CarriedSlots;
use super::body_remap::{remap_stdlib_body, IdDrift, MethodSlotRemapper, SlotTable};
use super::instantiate::{map_user_ids, rebind_kind_class};
use super::{definition, synthesize};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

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
    // A name it cannot place is drift it has already reported.
    let type_map = build_type_map(ctx, class_name, class_id, &refs, span)?;
    let fn_map = build_fn_map(ctx, &refs, span);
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
            IdDrift::Type(tid) => ("type", tid.0),
            IdDrift::String(sid) => ("string-literal", sid.0),
            IdDrift::Function(fid) => ("function", fid.0),
        };
        ctx.err(SemanticError::stdlib_metadata_id_drift(what, id, span));
        return None;
    }

    // Rebind the method onto the user class. The body arrives non-native and still holding
    // `TypeParam`, so `template_body::run` stamps it as a skipped template. The one new fact
    // is `carried_body`: the body already holds the stdlib build's drop-insertion / refcount
    // statements, so those transforms must skip it or the cleanup is inserted twice (a double free).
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
/// on `lookup_type`).
///
/// Returns `None` when a name has no user id. A build-relative stdlib
/// `TypeId` left at identity is not caught by anything downstream: it
/// names whichever user class inherited the slot, and the template reads
/// that class's layout at every field access and vtable slot. So the miss is
/// **always** reported here, naming the type, whether or not a synthesiser
/// spoke on the way: `synthesize` recurses through parents, field types and
/// traits, so a diagnostic raised during the attempt is as likely to be about
/// another class as about this name, and reading one as "the name was already
/// explained" is how a class comes to dispatch nothing in silence. A second
/// diagnostic on one cause is cheaper than a dropped table with none.
fn build_type_map(
    ctx: &mut LowerCtx,
    class_name: &str,
    class_id: TypeId,
    refs: &GenericBodyRefs,
    span: Span,
) -> Option<HashMap<TypeId, TypeId>> {
    let mut map = HashMap::with_capacity(refs.types.len());
    for (stdlib_id, name) in &refs.types {
        // Resolve the referenced type by name to its user `TypeId`, synthesising it on
        // demand. A generic method's signature/body may name a sibling class, a trait, OR an
        // enum (`sort(dir : Sort)`), so all three synthesisers are tried — resolving only
        // classes left an enum param carrying its unremapped stdlib `TypeId`.
        let user_id = if name == class_name {
            Some(class_id)
        } else {
            ctx.naming
                .ids
                .lookup_type(name)
                .or_else(|| synthesize(ctx, name, span))
                .or_else(|| super::synthesize_value_type(ctx, name, span))
                .or_else(|| super::synthesize_trait(ctx, name, span))
        };
        let Some(uid) = user_id else {
            // Reported unconditionally: the table is never dropped without a
            // diagnostic naming what lost it, and the name is carried because
            // a build-relative id alone names nothing a maintainer can act on.
            ctx.err(SemanticError::stdlib_metadata_id_drift(
                &format!("type `{name}`"),
                *stdlib_id,
                span,
            ));
            return None;
        };
        map.insert(TypeId::new(*stdlib_id), uid);
    }
    Some(map)
}

/// Build the `stdlib FunctionId → user FunctionId` remap for the body's
/// free-function call targets, resolving each by its name.
///
/// A carried body reaches a stdlib free function the user's own code may
/// never name — a helper the generic class calls and nothing else does. The
/// naming table holds no entry for it, so [`super::free_function::synthesize`]
/// registers one on demand: the metadata export becomes a bodiless extern
/// bound to the symbol the stdlib build emitted for it. Skipping it would
/// leave the call target at its stdlib-relative id, which
/// [`remap_stdlib_body`] refuses as drift rather than let it index the wrong
/// user-function slot.
fn build_fn_map(
    ctx: &mut LowerCtx,
    refs: &GenericBodyRefs,
    span: Span,
) -> HashMap<FunctionId, FunctionId> {
    let mut map = HashMap::with_capacity(refs.fns.len());
    for (stdlib_fid, name) in &refs.fns {
        if ctx.naming.ids.lookup_function(name).is_none() {
            super::free_function::synthesize(ctx, name, span);
        }
        if let Some(uid) = ctx.naming.ids.lookup_function(name) {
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

/// The stdlib build's method slot names a carried class's bodies address.
pub(super) struct StdlibSlots<'a> {
    /// The class's own slots (`HirClassExport::method_slots`).
    pub(super) own: &'a [String],
    /// The slots of each abstract instance the class names, keyed by the
    /// instance minted for it.
    pub(super) abstract_instances: &'a CarriedSlots,
}

/// The user-side slot of each stdlib slot of `class`, matching the k-th stdlib
/// occurrence of a name to the k-th user occurrence. `None` when an overload
/// has no user counterpart — only reachable on `stdlib_meta.bin` drift, already
/// diagnosed at registration via `stdlib_method_missing_metadata`.
///
/// A name maps to a *list* of user slots in declaration order: a class may
/// declare several overloads of one name (`sort(self)`, `sort(self, dir)`,
/// `sort(self, cmp)`), in the same order the stdlib build emitted them.
fn slot_table(ctx: &LowerCtx, class: TypeId, stdlib_names: &[String]) -> SlotTable {
    let user_methods: &[FunctionId] = match ctx.program.types.get(class.0 as usize) {
        Some((_, HirTypeDef::Class { methods, .. })) => methods,
        _ => &[],
    };
    let mut user_slots: HashMap<&str, Vec<MethodId>> = HashMap::new();
    for (slot, fid) in user_methods.iter().enumerate() {
        if let Some(f) = ctx.program.functions.get(fid.0 as usize) {
            user_slots
                .entry(naming::short_method_name(&f.name))
                .or_default()
                .push(MethodId::new(slot as u32));
        }
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    stdlib_names
        .iter()
        .map(|name| {
            let occurrence = seen.entry(name.as_str()).or_insert(0);
            let slot = user_slots
                .get(name.as_str())
                .and_then(|slots| slots.get(*occurrence))
                .copied();
            *occurrence += 1;
            slot
        })
        .collect()
}

/// Re-map the `MethodId` slots of a generic class's reconstructed bodies
/// from the stdlib build's method ordering to the user program's.
///
/// The carried body addresses an internal `self.method(…)` call by
/// `MethodId` — a slot into the class's method table. The stdlib build
/// keeps the ctor in that table (at its source position); the user side
/// filters the ctor out of `export.methods` and appends it, so a stdlib
/// slot N lands at a different user slot. We match each stdlib slot to a
/// user slot by (short name, ordinal-within-that-name): the k-th stdlib
/// slot named `sort` maps to the k-th user slot named `sort`. Both sides
/// preserve declaration order (`class_method_names` + `register_methods`),
/// so this stays correct for overload sets (`sort(self)` /
/// `sort(self, dir)` / `sort(self, cmp)`) without a per-signature key.
///
/// Runs once per class, **after** `synthesize` backfills the method list. A
/// `Method` target is retargeted through the table of the class it addresses:
/// the class's own, or one of the abstract instances it names.
///
/// A stdlib slot with no user counterpart is metadata drift — the build's
/// `method_slots` and the class's `methods` disagree about the overloads
/// of one name — and the class gives up its method table over it, as
/// `register_methods` does over a missing body: a slot left at its stdlib
/// value indexes whichever user method inherited it.
pub(super) fn remap_template_method_slots(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    slots: &StdlibSlots<'_>,
    span: Span,
) {
    let user_methods: Vec<FunctionId> = match ctx.program.types.get(class_id.0 as usize) {
        Some((_, HirTypeDef::Class { methods, .. })) => methods.clone(),
        _ => return,
    };
    let mut tables: HashMap<TypeId, SlotTable> = HashMap::new();
    tables.insert(class_id, slot_table(ctx, class_id, slots.own));
    for (instance, names) in slots.abstract_instances {
        tables.insert(*instance, slot_table(ctx, *instance, names));
    }

    let mut drift: Option<MethodId> = None;
    let mut foreign: Option<(TypeId, MethodId)> = None;
    for fid in &user_methods {
        let Some(f) = ctx.program.functions.get_mut(fid.0 as usize) else {
            continue;
        };
        if f.is_native {
            continue;
        }
        let mut remap = MethodSlotRemapper {
            tables: &tables,
            drift: None,
            foreign: None,
        };
        remap.visit_block(&mut f.body);
        if drift.is_none() {
            drift = remap.drift;
        }
        if foreign.is_none() {
            foreign = remap.foreign;
        }
    }
    // Either shape leaves a slot this pass could not place, and a slot left at its stdlib
    // value dispatches to whichever method inherited it on the user side. Both abandon
    // dispatch — but a self-class slot with no counterpart is metadata drift, while a call
    // into another class's table is a body shape this pass is not equipped for.
    let unplaced = match (drift, foreign) {
        (Some(slot), _) => Some(SemanticError::stdlib_metadata_id_drift(
            "method-slot",
            slot.0,
            span,
        )),
        (None, Some((callee, _))) => Some(SemanticError::stdlib_metadata_cross_class_method_slot(
            &class_display_name(ctx, class_id),
            &class_display_name(ctx, callee),
            span,
        )),
        (None, None) => None,
    };
    if let Some(err) = unplaced {
        ctx.err(err);
        definition::abandon_dispatch(ctx, class_id);
    }
}

/// A class's declared name for a diagnostic, or its id when the table has no
/// entry — a `TypeId` a message cannot resolve is still better named than
/// omitted.
fn class_display_name(ctx: &LowerCtx, class: TypeId) -> String {
    ctx.program
        .types
        .get(class.0 as usize)
        .map(|(_, def)| def.name().to_string())
        .unwrap_or_else(|| format!("TypeId({})", class.0))
}
