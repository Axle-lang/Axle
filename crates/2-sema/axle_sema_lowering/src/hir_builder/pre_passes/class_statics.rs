//! A class's `static` fields, registered as globals in pass 1.
//!
//! # Why a global and not a field
//!
//! A `static` field is one slot for the class, not one per instance: it takes
//! no space in an object and no GEP offset. What it *is* is a named constant
//! whose key happens to be qualified by the class — which is exactly a
//! [`HirGlobal`](axle_hir::program::HirGlobal). Registering it as one means the read is
//! the same `HirExprKind::Global` node a top-level `const` produces, resolved
//! through the same table, and codegen needs nothing new.
//!
//! # Why pass 1
//!
//! Here, with the other globals, so `Class::FIELD` resolves by the same rule
//! and in the same order as a `const`: a static field declared after its first
//! use is not a different question from a `const` declared after its first use.
//! Ids are write-once and frozen before bodies lower, so a later registration
//! would have nowhere to go.
//!
//! # What the key cannot collide with
//!
//! [`naming::static_field_of`] spells it `Class::FIELD`. `::` is not a
//! character an identifier may contain, so no top-level declaration can claim
//! that name; the duplicate check below is against a *second* static field of
//! the same class and the same name.

use axle_hir_core::ids::GlobalId;
use axle_hir_core::naming;

use axle_ast::declaration::StructField;

use super::folded_const::FoldedConst;
use super::global_const_eval::eval_static_field_const;
use super::global_constants::GlobalConstants;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Register `field` — a `static` member of class `class_name` — as the global
/// its qualified name keys.
pub(super) fn register(
    ctx: &mut LowerCtx,
    constants: &mut GlobalConstants,
    class_name: &str,
    field: &StructField,
) {
    let key = naming::static_field_of(class_name, &field.name);
    if ctx.naming.ids.is_name_taken(&key).is_some() {
        ctx.err(SemanticError::duplicate_declaration(&key, field.span));
        return;
    }
    let FoldedConst { ty, value: init } = eval_static_field_const(
        ctx,
        constants,
        &key,
        &field.field_type,
        field.default.as_deref(),
        field.span,
    );
    let id = ctx.program.push_global(axle_hir::program::HirGlobal {
        id: GlobalId::default(),
        name: key.clone(),
        ty: ty.clone(),
        init,
        span: field.span,
    });
    ctx.naming.ids.insert_global(key, id, ty);
}
