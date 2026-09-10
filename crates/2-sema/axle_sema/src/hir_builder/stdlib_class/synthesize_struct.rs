//! Per-struct synthesis — turn a `HirTypeExportKind::Struct` from the stdlib
//! metadata into an in-program [`HirTypeDef::Struct`] plus the field layout a
//! literal of it is checked against.
//!
//! The twin of [`super::synthesize_trait::synthesize_enum`] for the other
//! value type, and it carries one thing the enum does not: a field's declared
//! default. That is what a struct literal reads when it omits the field, so a
//! synthesised copy without it turns every stdlib option record into one that
//! must be written out in full — E0743 on the fields the author deliberately
//! left to their defaults.
//!
//! Entry: a type name a scope failed to resolve. Exit: either the registered
//! [`TypeId`] with its layout recorded, or `None` when no module exports a
//! struct of that name — in which case the caller's own diagnostic stands.

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::NodeId;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::{ConstDefault, HirTypeExportKind};
use axle_hir::{HirField, HirTypeDef, TypeId};

use super::type_ref::{lower_type_ref, stdlib_visibility_to_ast};
use crate::hir_builder::ctx::{FieldLayoutEntry, LowerCtx};
use crate::hir_builder::module_key::ModuleKey;

/// Synthesise the `struct` named `struct_name` from the stdlib metadata's type
/// exports. Idempotent: a name already registered returns its existing id.
pub(in crate::hir_builder) fn synthesize_struct(
    ctx: &mut LowerCtx,
    struct_name: &str,
    span: Span,
) -> Option<TypeId> {
    if let Some(id) = ctx.naming.ids.lookup_type(struct_name) {
        return Some(id);
    }
    // Global dedup by name, for the reason `synthesize_enum` carries it: the
    // same struct can be reached from two scopes that do not share a name
    // table — a parameter typed `Opts` on a synthesised stdlib method, and a
    // user-written literal of it — and two `TypeId`s for one struct are two
    // layouts the field paths then fail to match on. `program.types` is the
    // one table both sides read.
    if let Some((id, _)) = ctx
        .program
        .types
        .iter()
        .find(|(_, def)| matches!(def, HirTypeDef::Struct { name, .. } if name == struct_name))
    {
        let id = *id;
        ctx.naming.ids.insert_type(struct_name.to_string(), id);
        return Some(id);
    }
    let (module_path, exported) = match ctx.stdlib_meta.find_struct_any_module(struct_name) {
        Some((module, t)) => match &t.kind {
            HirTypeExportKind::Struct { fields } => (module.to_string(), fields.clone()),
            _ => return None,
        },
        None => return None,
    };

    let mut fields: Vec<HirField> = Vec::with_capacity(exported.len());
    let mut layout: Vec<FieldLayoutEntry> = Vec::with_capacity(exported.len());
    for f in &exported {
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
            // Stamped, not derived: the struct is materialised at the site
            // that named it, so its span is in the user's file and a key read
            // off it would name the user's module as the declarer.
            declared_in: ModuleKey::Stdlib,
            declared_by: None,
            // A stdlib struct crosses as a plain record. `readonly` is a
            // constructor-scoped rule and a struct has no constructor.
            is_readonly: false,
            default: f.default.as_ref().map(|c| default_expr(c, span)),
        });
    }

    let type_id = ctx.program.push_type(HirTypeDef::Struct {
        name: struct_name.to_string(),
        fields,
        implements: Vec::new(),
        methods: Vec::new(),
        // Concrete by construction — the build refuses to export a generic
        // struct, since the record carries field types and not a substitution.
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span,
    });
    ctx.naming.sigs.field_layouts.insert(type_id, layout);
    // The module that **declares** the struct, not the one being compiled:
    // the type's identity outside this unit is that pair, and two units that
    // named it from different places would otherwise hold two labels for one
    // record.
    ctx.program.set_type_module(type_id, module_path);
    // The freeze. A stdlib struct crosses the boundary **by value**, and the
    // bodies that read it are already compiled into `stdlib.bc` against the
    // arrangement its own unit chose. `field_layout` permutes a record whose
    // fields it believes are the compiler's to arrange, so a user unit that
    // packed this one would hand a callee its fields in an order that callee
    // never agreed to — the argument arrives with a string where an `i32` is
    // read, and nothing goes red until the load. `is_stdlib_build` holds the
    // producing side of that contract; this set holds the consuming one, and
    // both are required.
    ctx.program.stdlib_classes.insert(type_id);
    ctx.naming.ids.insert_type(struct_name.to_string(), type_id);
    Some(type_id)
}

/// Re-materialise a crossed default as the source expression a literal would
/// otherwise have written.
///
/// A default is evaluated **at the literal's site**, in that scope and with
/// that scope's diagnostics, which is why the layout holds source rather than
/// a lowered node. What crosses the boundary is a constant, so rebuilding the
/// source is rebuilding a literal — and the span is the site that named the
/// struct, the nearest thing to the declaration the user can see.
fn default_expr(constant: &ConstDefault, span: Span) -> Expression {
    let kind = match constant {
        ConstDefault::Int(v) => ExpressionKind::IntLiteral(*v),
        ConstDefault::Float(v) => ExpressionKind::FloatLiteral(*v),
        ConstDefault::Bool(v) => ExpressionKind::BoolLiteral(*v),
        ConstDefault::Text(v) => ExpressionKind::StringLiteral(v.clone()),
    };
    Expression::new(kind, span, NodeId::new(0))
}

/// Resolve `name` as a stdlib **value type** — an `enum` or a `struct`.
///
/// One door for the sites that resolve a type annotation, where the two are
/// written identically (`mode : FileOpenMode`, `opts : RequestOptions`) and
/// the caller has no reason to know which it named. Which synthesiser answers
/// is settled by the export's own `kind`, not by the call site guessing.
pub(in crate::hir_builder) fn synthesize_value_type(
    ctx: &mut LowerCtx,
    name: &str,
    span: Span,
) -> Option<TypeId> {
    super::synthesize_enum(ctx, name, span).or_else(|| synthesize_struct(ctx, name, span))
}
