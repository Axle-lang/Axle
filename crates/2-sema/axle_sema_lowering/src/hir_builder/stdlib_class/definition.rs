//! The type definition a synthesised stdlib class holds: the placeholder it
//! is reserved as, the fields it is given, the provenance stamped on it, and
//! the retraction that leaves it dispatching nothing.
//!
//! Entry: a `HirClassExport` and the `TypeId` [`super::synthesize`] reserved
//! for it. Exit: the parts that definition is assembled from — none of them
//! decides a circuit or wires a table, which is [`super::synthesize`]'s work.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::ClassOrigin;

use axle_hir::program::{HirField, HirTypeDef};
use axle_hir_exports::HirClassExport;

use super::type_ref::{lower_type_ref, stdlib_visibility_to_ast};
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use crate::hir_builder::module_key::ModuleKey;

/// The definition a class holds while its parent and its fields are being
/// lowered: the name and the generic parameters, nothing a reader could lay a
/// layout or a dispatch on.
pub(super) fn placeholder(
    class_name: &str,
    class_export: &HirClassExport,
    span: Span,
) -> HirTypeDef {
    HirTypeDef::Class {
        name: class_name.to_string(),
        base: None,
        traits: Vec::new(),
        fields: Vec::new(),
        methods: Vec::new(),
        type_params: class_export.generic_params.clone(),
        type_args: Vec::new(),
        template_id: None,
        span,
        facts: Default::default(),
    }
}

/// Leave the class `type_id` names with nothing to dispatch through: an
/// empty method list, no `method_tables` entry, no nominated handle ctor.
/// The one verdict for a table that cannot be built in full — a method the
/// metadata carries no body for, a carried body whose slots cannot be placed
/// — so the two sites that reach it cannot leave a class in two different
/// half-states. The `HirFunction`s already pushed for the class stay in the
/// program: they are declarations no call resolves to once the table is
/// gone, and the drift they came from has been reported.
pub(super) fn abandon_dispatch(ctx: &mut LowerCtx, type_id: TypeId) {
    if let Some(def) = ctx.program.types_def_mut(type_id) {
        if let HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. } = def {
            methods.clear();
        }
        if let Some(facts) = def.class_facts_mut() {
            facts.handle_ctor = None;
        }
    }
    ctx.naming.sigs.method_tables.remove(&type_id);
}

/// Record `origin` on the class definition. A no-op for a type that carries no
/// [`axle_hir::program::ClassFacts`] — `HirTypeDef::Exception` is a distinct circuit with
/// no facts slot.
pub(super) fn stamp_origin(ctx: &mut LowerCtx, type_id: TypeId, origin: ClassOrigin) {
    if let Some(facts) = ctx
        .program
        .types_def_mut(type_id)
        .and_then(|d| d.class_facts_mut())
    {
        facts.origin = origin;
    }
}

pub(super) fn lower_fields(
    ctx: &mut LowerCtx,
    export: &HirClassExport,
    span: Span,
) -> (Vec<HirField>, Vec<FieldLayoutEntry>) {
    let mut fields = Vec::with_capacity(export.fields.len());
    let mut layout = Vec::with_capacity(export.fields.len());
    for f in &export.fields {
        let ty = lower_type_ref(ctx, &f.ty, span);
        fields.push(HirField {
            name: f.name.clone(),
            ty: ty.clone(),
            span,
            visibility: f.visibility,
        });
        layout.push(FieldLayoutEntry {
            name: f.name.clone(),
            ty,
            visibility: stdlib_visibility_to_ast(f.visibility),
            // Stamped, never derived: this class is materialised at the
            // `use` site that named it, so its span points at the user's
            // file and a key read off it would report the user's module.
            declared_in: ModuleKey::Stdlib,
            declared_by: None,
            inherited_from: None,
            // Stdlib-synthesised fields are never user-`readonly`, and
            // carry no declaration default.
            is_readonly: false,
            default: None,
        });
    }
    (fields, layout)
}
