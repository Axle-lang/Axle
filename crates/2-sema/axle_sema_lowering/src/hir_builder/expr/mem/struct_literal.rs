//! `StructName { field: value, x, ..base }` — struct-literal lowering.
//!
//! # Pipeline role
//!
//! Entry: a written literal ([`StructLiteral`]) and the struct's recorded
//! field layout. Exit: a `StructInit` whose fields are indexed by
//! **declaration** order rather than write order, wrapped in a value-block
//! when a `..base` had to be evaluated into a temporary.
//!
//! # One slot, one source
//!
//! A field's value comes from the first of three that supplies it — the
//! literal, then `..base`, then the declaration's default — and what remains
//! is E0743. Specific beats general: a base is a statement about *this*
//! construction, a default about every one.
//!
//! Which slots are still open is tracked per slot, not by counting names, and
//! that is not fastidiousness: a repeated field name would otherwise make a
//! literal look complete while a different field was still missing. The same
//! per-slot record is what makes the repeat visible (E0744) for free.

use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::AccessBytes;

use axle_ast::declaration::Mutability;
use axle_ast::expression::Expression as AstExpression;
use axle_ast::expression::FieldInit;
use axle_hir::expr::{HirExpr, HirExprKind, HirFieldInit, HirStructInit};
use axle_hir::program::HirTypeDef;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::slot_fit;
use crate::hir_builder::expr::{coerce, convert_expression};
use crate::hir_builder::tables::FieldLayoutEntry;

/// Fill each unwritten field from its declared default, and report the rest
/// with **E0743**.
///
/// A brace literal is the whole value: codegen stores the slots the literal
/// names and no others, so a field left with neither a written value nor a
/// default keeps its zero-initialised bytes. For a number that reads as `0`,
/// which is merely surprising; for a `string`, an array, or an object
/// reference it is **null** held by a non-nullable type, and the first read of
/// it faults. That is the same hazard E0740 names for a constructor that
/// misses a field on one path — this is the literal's half of it.
///
/// The default is lowered **here**, at the literal, rather than once at the
/// declaration: it stands in for source the author would otherwise have
/// repeated, so it is evaluated where that source would have been, in this
/// scope, with this scope's diagnostics, and with its own `HirNodeId`.
///
/// And through the same door a *written* field goes through, with the field's
/// declared type as the slot. That is what "stands in for source the author
/// would have repeated" means: written in the literal or read off the
/// declaration, the value meets the same slot and must be built in the same
/// shape. Lowered without it, a default took its own width — an `i8` field
/// declared `= -85` held an `i32` — and an array default stayed the headerless
/// inline form the field's free and bounds check cannot read.
///
/// A layout the naming tables could not resolve yields an empty `written`, so
/// nothing is reported: the missing-field question has no answer there, and a
/// diagnostic naming zero fields would be noise on top of the error that
/// already explains why the type is unknown.
fn fill_defaults_and_report_omissions(
    ctx: &mut LowerCtx,
    struct_id: TypeId,
    name: &str,
    layout: Option<&[FieldLayoutEntry]>,
    written: &[bool],
    span: Span,
) -> Vec<HirFieldInit> {
    let Some(layout) = layout else {
        return Vec::new();
    };
    let mut defaulted = Vec::new();
    let mut omitted: Vec<&str> = Vec::new();
    let declaring_scope = ctx
        .naming
        .sigs
        .default_scopes
        .get(&struct_id)
        .cloned()
        .unwrap_or_default();
    for index in unfilled_slots(written) {
        match layout[index.index()].default.clone() {
            Some(expr) => {
                let slot_ty = layout[index.index()].ty.clone();
                let site_scope = ctx.naming.ids.swap_declaring_scope(declaring_scope.clone());
                let value = coerce::into_slot::lower_into_slot(
                    ctx,
                    &expr,
                    Some(&slot_ty),
                    coerce::into_slot::SlotKind::Place,
                );
                ctx.naming.ids.swap_declaring_scope(site_scope);
                defaulted.push(HirFieldInit {
                    index,
                    value,
                    // The default's own span, so a diagnostic about the value
                    // points at the declaration that supplied it rather than
                    // at a literal that never mentioned this field.
                    span: expr.span,
                });
            }
            None => omitted.push(layout[index.index()].name.as_str()),
        }
    }
    if !omitted.is_empty() {
        ctx.err(SemanticError::struct_literal_missing_fields(
            name,
            &render_field_list(&omitted),
            span,
        ));
    }
    defaulted
}

/// The field slots a literal has not filled yet, in declaration order.
///
/// One producer for the two passes that ask — `..base` first, then the
/// declared defaults — so "which fields are still missing" is answered the
/// same way in both, and the answer narrows as each fills what it can.
fn unfilled_slots(written: &[bool]) -> impl Iterator<Item = FieldIndex> + '_ {
    FieldIndex::numbered(written)
        .filter(|(_, filled)| !**filled)
        .map(|(index, _)| index)
}

/// The omitted names as the message reads them — `field `x``, `fields `x` and
/// `y``, `fields `x`, `y`, and `z``. Written out rather than debug-printed so
/// the diagnostic is a sentence; a bare `["x", "y"]` makes the reader parse
/// the compiler's data structure instead of their own mistake.
pub(super) fn render_field_list(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.split_last() {
        None => String::new(),
        Some((last, [])) => format!("field {last}"),
        Some((last, [only])) => format!("fields {only} and {last}"),
        Some((last, rest)) => format!("fields {}, and {last}", rest.join(", ")),
    }
}

/// One written `StructName { … }` literal, as the lowering reads it.
pub(crate) struct StructLiteral<'a> {
    pub name: &'a str,
    pub fields: &'a [FieldInit],
    /// The `..base` operand, if the literal has one.
    pub spread: Option<&'a AstExpression>,
    pub span: Span,
    pub name_span: Span,
}

/// `StructName { field: value, ..base }` — struct literal.
///
/// A field's value comes from the first of these that supplies it: the
/// literal, then `..base`, then the declaration's default. What remains is
/// E0743. The order is the specific-beats-general one a reader expects — a
/// base is a statement about *this* construction, a default about every one.
pub(crate) fn struct_init(ctx: &mut LowerCtx, lit: StructLiteral<'_>) -> HirExpr {
    let StructLiteral {
        name,
        fields,
        spread,
        span,
        name_span,
    } = lit;
    let Some(ty_id) = ctx.lookup_type_or_err(name, span) else {
        for f in fields {
            let _ = convert_expression(ctx, &f.value);
        }
        return ctx.make_error(span, HirType::Error);
    };
    // Brace-init is struct-only syntax. A class (constructor-bearing,
    // RTTI-tagged) reaching here would lower to a tag-less by-value aggregate:
    // its `__type_id` header stays 0 (so `is` / trait dispatch misreads it) and
    // any omitted non-nullable pointer field stays null. A class is built with
    // `new Foo(...)` so its constructor runs and its tag is stamped.
    if matches!(
        ctx.program.try_type_def(ty_id),
        Some(HirTypeDef::Class { .. } | HirTypeDef::Exception { .. })
    ) {
        ctx.err(SemanticError::brace_init_on_class(name, span));
        for f in fields {
            let _ = convert_expression(ctx, &f.value);
        }
        return ctx.make_error(span, HirType::Error);
    }
    // Look each written name up in the recorded field layout so the emitted HIR
    // index matches the struct's declaration order, not the write order. An
    // unknown name emits E0016 and is dropped from the HIR so codegen never sees
    // an out-of-bounds index — the diagnostic is sufficient.
    let layout = ctx.naming.sigs.field_layouts.get(&ty_id).cloned();
    let mut written: Vec<bool> = vec![false; layout.as_ref().map_or(0, |l| l.len())];
    let mut hir_fields: Vec<HirFieldInit> = fields
        .iter()
        .filter_map(|f| {
            let index = layout
                .as_ref()
                .and_then(|l| l.iter().position(|entry| entry.name == f.name));
            // The field's declared type reaches the value *before* lowering, as
            // for an annotated `let`; else an `i8` field is handed an `i32`. A
            // name matching no field has no slot, and the value is still lowered
            // so its subexpressions keep their diagnostics.
            let slot_ty = index.and_then(|idx| layout.as_ref().map(|l| l[idx].ty.clone()));
            let mut value = coerce::into_slot::lower_into_slot(
                ctx,
                &f.value,
                slot_ty.as_ref(),
                coerce::into_slot::SlotKind::Place,
            );
            if let Some(slot) = &slot_ty {
                check_field_assignable(ctx, name, &f.name, &mut value, slot, f.span);
            }
            match index {
                Some(idx) => {
                    // Written-once is tracked per slot rather than by counting:
                    // a repeated name would otherwise make the literal look
                    // complete while a different field is still missing.
                    if mem::replace(&mut written[idx], true) {
                        ctx.err(SemanticError::struct_literal_duplicate_field(
                            name, &f.name, f.span,
                        ));
                    }
                    Some(HirFieldInit {
                        index: FieldIndex::at(idx),
                        value,
                        span: f.span,
                    })
                }
                None => {
                    ctx.err_unknown_field(&HirType::User(ty_id), &f.name, f.span);
                    None
                }
            }
        })
        .collect();
    // `..base` fills what the literal did not, before the declaration's
    // defaults are consulted, and yields the statement that binds the base to
    // a temporary when it had to be evaluated.
    let base_decl = spread
        .and_then(|base| fill_from_spread(ctx, ty_id, base, &mut written, &mut hir_fields, span));
    hir_fields.extend(fill_defaults_and_report_omissions(
        ctx,
        ty_id,
        name,
        layout.as_deref(),
        &written,
        span,
    ));
    let literal = ctx.make_expr(
        span,
        HirType::User(ty_id),
        HirExprKind::StructInit(HirStructInit {
            ty: ty_id,
            fields: hir_fields,
            name_span,
        }),
    );
    match base_decl {
        None => literal,
        // `{ let __struct_base = <base>; StructName { … } }` — the base is one
        // expression, evaluated once, however many fields are read out of it.
        Some(decl) => {
            let ty = literal.ty.clone();
            ctx.make_expr(
                span,
                ty,
                HirExprKind::Block(Box::new(HirBlock::with_result(vec![decl], literal, span))),
            )
        }
    }
}

/// The slot holding a `..base` operand that had to be evaluated.
const SPREAD_BASE_NAME: &str = "__struct_base";

/// Read every still-unwritten field out of `base`, marking each as written.
///
/// Returns the `let` that binds the base, when one was needed. A pure leaf (a
/// local, a parameter, `self`) is re-read per field instead: binding it would
/// move it out of the author's binding, and re-reading a leaf observes no side
/// effect. Anything else is evaluated **once** into a compiler-written
/// binding — a literal spreading `..makeBase()` must call it one time, not
/// once per field it did not supply.
///
/// A base whose type is not this struct is left to the assignability check on
/// the field values it produced; the read itself is still built, so the
/// literal stays complete and the reader gets one diagnostic per mismatch
/// rather than an omission report for fields they did supply.
fn fill_from_spread(
    ctx: &mut LowerCtx,
    ty_id: TypeId,
    base: &AstExpression,
    written: &mut [bool],
    hir_fields: &mut Vec<HirFieldInit>,
    span: Span,
) -> Option<HirStmt> {
    let base_hir = convert_expression(ctx, base);
    // The spread reads by SLOT, so a base of another struct would read whatever
    // sits at that offset — or past a smaller one's end. There is no
    // correspondence to coerce across, so it is refused and the fill skipped:
    // what the base would have supplied then reports as omitted, which is true.
    if base_hir.ty.peel_class_id() != Some(ty_id) && !matches!(base_hir.ty, HirType::Error) {
        let expected = ctx.pretty_type(&HirType::User(ty_id));
        let found = ctx.pretty_type(&base_hir.ty);
        ctx.err(SemanticError::struct_spread_type_mismatch(
            &expected, &found, base.span,
        ));
        return None;
    }
    let unwritten: Vec<FieldIndex> = unfilled_slots(written).collect();
    if unwritten.is_empty() {
        // Nothing to read out of it. The base is still lowered above, so its
        // own subexpressions keep their diagnostics, and it is dropped here
        // rather than bound to a name nothing reads.
        return None;
    }
    let field_ty = |ctx: &LowerCtx, index: FieldIndex| {
        ctx.naming
            .sigs
            .field_layouts
            .get(&ty_id)
            .and_then(|l| l.get(index.index()))
            .map(|e| e.ty.clone())
            .unwrap_or(HirType::Error)
    };
    let (base_ty, leaf, decl) = if base_hir.is_pure_leaf() {
        (base_hir.ty.clone(), base_hir.kind, None)
    } else {
        let local = ctx.alloc_local_id();
        let ty = base_hir.ty.clone();
        ctx.push_local(local, SPREAD_BASE_NAME, ty.clone(), span);
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: SPREAD_BASE_NAME.to_string(),
                ty: ty.clone(),
                init: Some(base_hir),
                mutability: Mutability::Immutable,
            }),
            span,
        );
        (ty, HirExprKind::Local(local), Some(decl))
    };
    for index in unwritten {
        let ty = field_ty(ctx, index);
        // Re-materialised per read rather than cloned, so each carries its own
        // `HirNodeId` — a shared id collides in any pass that memoises on one.
        let receiver = ctx.make_expr(span, base_ty.clone(), leaf.clone());
        let value = ctx.make_expr(
            span,
            ty,
            HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                receiver: Box::new(receiver),
                index,
                origin: ty_id,
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        written[index.index()] = true;
        hir_fields.push(HirFieldInit { index, value, span });
    }
    decl
}

/// Gate a struct-literal field's value against the slot it is written into.
///
/// The same rule every other declared slot follows, through the same door
/// ([`slot_fit::fit_to_declared_slot`]): a primitive is boxed into a trait slot
/// or a named function degrades to a thin `extern "C"` pointer, and whatever is
/// left must be assignable. The first step *stands in* for the check — it makes
/// the types agree, or a refusal has already reported the reason, so running
/// the generic rule after it reports one cause twice.
///
/// `AssignContext::VariableInit` is the context because a field written in a
/// literal is initialised, not reassigned: strict integer widening,
/// `f32`→`f64`, the pointer-wrapper peel, static→dynamic array, nullable
/// widening — the same set a `let x : T = v;` gets.
fn check_field_assignable(
    ctx: &mut LowerCtx,
    type_name: &str,
    field: &str,
    value: &mut HirExpr,
    slot: &HirType,
    span: Span,
) {
    if slot_fit::fit_to_declared_slot(ctx, value, slot).settles_assignability() {
        return;
    }
    if !ctx.is_assignable_in(&value.ty, slot, AssignContext::VariableInit) {
        let found = ctx.pretty_type(&value.ty);
        let expected = ctx.pretty_type(slot);
        ctx.err(SemanticError::struct_literal_field_type_mismatch(
            type_name, field, &expected, &found, span,
        ));
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;

    use axle_ast::declaration::Visibility;
    use axle_ast::expression::ExpressionKind;
    use axle_ast::NodeId;

    use super::*;
    use crate::hir_builder::ctx::FieldLayoutEntry;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> AstExpression {
        AstExpression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    /// A literal with no spread — the shape every test below builds.
    fn literal<'a>(name: &'a str, fields: &'a [FieldInit]) -> StructLiteral<'a> {
        StructLiteral {
            name,
            fields,
            spread: None,
            span: sp(),
            name_span: sp(),
        }
    }

    fn seed_point_layout(ctx: &mut LowerCtx) -> TypeId {
        let id = TypeId::new(0);
        ctx.naming.ids.insert_type("Point".into(), id);
        ctx.naming.sigs.field_layouts.insert(
            id,
            vec![
                FieldLayoutEntry {
                    name: "x".into(),
                    ty: HirType::I32,
                    visibility: Visibility::Public,
                    declared_in: Default::default(),
                    declared_by: None,
                    inherited_from: None,
                    is_readonly: false,
                    default: None,
                },
                FieldLayoutEntry {
                    name: "y".into(),
                    ty: HirType::I32,
                    visibility: Visibility::Public,
                    declared_in: Default::default(),
                    declared_by: None,
                    inherited_from: None,
                    is_readonly: false,
                    default: None,
                },
            ],
        );
        id
    }

    #[test]
    fn struct_init_indexes_fields_in_order() {
        let mut ctx = LowerCtx::new();
        seed_point_layout(&mut ctx);
        let fields = vec![
            FieldInit {
                name: "x".into(),
                value: int(1),
                span: sp(),
                shorthand: false,
            },
            FieldInit {
                name: "y".into(),
                value: int(2),
                span: sp(),
                shorthand: false,
            },
        ];
        let e = struct_init(&mut ctx, literal("Point", &fields));
        let HirExprKind::StructInit(s) = e.kind else {
            panic!("expected StructInit node");
        };
        assert_eq!(s.fields[0].index, FieldIndex::new(0));
        assert_eq!(s.fields[1].index, FieldIndex::new(1));
        assert!(ctx.errors.is_empty());
    }

    // Regression: writing fields out of declaration order must map
    // each name back to its real layout index.
    #[test]
    fn struct_init_respects_field_names_not_write_order() {
        let mut ctx = LowerCtx::new();
        seed_point_layout(&mut ctx);
        let fields = vec![
            FieldInit {
                name: "y".into(),
                value: int(2),
                span: sp(),
                shorthand: false,
            },
            FieldInit {
                name: "x".into(),
                value: int(1),
                span: sp(),
                shorthand: false,
            },
        ];
        let e = struct_init(&mut ctx, literal("Point", &fields));
        let HirExprKind::StructInit(s) = e.kind else {
            panic!("expected StructInit node");
        };
        // First init writes field `y`, which the layout says is index 1.
        assert_eq!(s.fields[0].index, FieldIndex::new(1));
        assert_eq!(s.fields[1].index, FieldIndex::new(0));
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn struct_init_rejects_unknown_field_name() {
        let mut ctx = LowerCtx::new();
        seed_point_layout(&mut ctx);
        let fields = vec![FieldInit {
            name: "z".into(),
            value: int(99),
            span: sp(),
            shorthand: false,
        }];
        let _ = struct_init(&mut ctx, literal("Point", &fields));
        // Two independent facts, each worth its own message: `z` is not a field
        // of `Point`, and the literal supplied neither of the two that are. A
        // name that missed the layout writes no slot, so it cannot stand in for
        // one — reporting only the unknown name would leave the reader thinking
        // a rename is the whole fix.
        assert_eq!(ctx.errors.len(), 2);
        assert!(ctx.errors[0].message.contains("`z`"));
        assert!(
            ctx.errors[1].message.contains("`x`") && ctx.errors[1].message.contains("`y`"),
            "the omission must name both unwritten fields, got {:?}",
            ctx.errors[1].message
        );
    }

    #[test]
    fn struct_init_emits_error_for_unknown_type() {
        let mut ctx = LowerCtx::new();
        let fields = vec![FieldInit {
            name: "x".into(),
            value: int(1),
            span: sp(),
            shorthand: false,
        }];
        let e = struct_init(&mut ctx, literal("Ghost", &fields));
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    /// The omitted-field list is prose, not a debug dump: singular for one,
    /// `and` for two, and an Oxford comma from three on. Rendering is exercised
    /// directly because the shapes past two never appear in a hand-built
    /// `LowerCtx` test and would otherwise be unchecked until a user hit one.
    #[test]
    fn test_render_field_list_reads_as_a_sentence_at_every_arity() {
        assert_eq!(render_field_list(&[]), "");
        assert_eq!(render_field_list(&["x"]), "field `x`");
        assert_eq!(render_field_list(&["x", "y"]), "fields `x` and `y`");
        assert_eq!(
            render_field_list(&["x", "y", "z"]),
            "fields `x`, `y`, and `z`"
        );
    }
}
