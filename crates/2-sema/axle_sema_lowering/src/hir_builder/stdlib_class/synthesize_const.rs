//! Per-constant synthesis — turn a `HirConstExport` from the stdlib metadata
//! into a global of the consuming program.
//!
//! Pipeline role: reached from the `use` directive when its leaf names a
//! module-level `pub const`. Entry: a name a scope failed to resolve. Exit:
//! either a registered [`axle_hir_core::ids::GlobalId`] the ordinary identifier path
//! then reads, or `false` when no module exports a constant of that name.
//!
//! # Why a constant is not a type
//!
//! The other synthesisers mint a `HirTypeDef` and register a `TypeId`. A
//! constant has no definition to mint: what crosses is a value, and what the
//! consuming side needs is the thing every locally-declared `const` already
//! becomes — a [`axle_hir::program::HirGlobal`] whose `init` a `HirExprKind::Global`
//! read materialises inline. So this registers a global and nothing else, and
//! the identifier path that resolves a local `const` resolves this one without
//! knowing the difference.
//!
//! # Why the value crosses as a literal
//!
//! For the reason a struct field's default does: an expression would need its
//! whole environment to come with it. A stdlib `pub const` whose value is not
//! a literal fails the build where it is declared, so nothing arrives here
//! half-formed.

use axle_diagnostics::Span;
use axle_hir_core::ids::GlobalId;

use axle_hir::program::{HirConstValue, HirGlobal};
use axle_hir_exports::ConstDefault;

use super::type_ref::lower_type_ref;
use crate::hir_builder::ctx::LowerCtx;

/// Register the stdlib constant named `name` as a global of this program.
///
/// `true` when the name is now bound — including when it already was, so a
/// directive naming it twice is idempotent rather than a second global that
/// the last write would win.
pub(in crate::hir_builder) fn synthesize_const(ctx: &mut LowerCtx, name: &str, span: Span) -> bool {
    if ctx.naming.ids.lookup_global(name).is_some() {
        return true;
    }
    let Some((_, export)) = ctx.stdlib_meta.find_const_any_module(name) else {
        return false;
    };
    let (ty_ref, value) = (export.ty.clone(), export.value.clone());
    let span = super::imported_at(span);
    let ty = lower_type_ref(ctx, &ty_ref, span);
    let init = const_value(ctx, &value);
    let id = ctx.program.push_global(HirGlobal {
        id: GlobalId::default(),
        name: name.to_string(),
        ty: ty.clone(),
        init,
        span,
    });
    ctx.naming.ids.insert_global(name.to_string(), id, ty);
    true
}

/// The crossed value as this program's own constant.
///
/// Text is **re-interned**: a `HirConstValue::Str` holds a `StringId` into the
/// table of the program that built it, and the stdlib's table is not this
/// one. Carrying the id across would name whichever string happens to sit at
/// that index here.
fn const_value(ctx: &mut LowerCtx, value: &ConstDefault) -> HirConstValue {
    match value {
        ConstDefault::Int(v) => HirConstValue::Int(*v),
        ConstDefault::Float(v) => HirConstValue::Float(*v),
        ConstDefault::Bool(v) => HirConstValue::Bool(*v),
        ConstDefault::Text(v) => HirConstValue::Str(ctx.intern_string(v.clone())),
    }
}
