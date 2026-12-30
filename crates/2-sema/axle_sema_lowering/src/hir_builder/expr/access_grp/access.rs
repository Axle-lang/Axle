//! Member access: `obj.field`, `obj?.field`.
//!
//! `FieldAccess` lowers to [`HirExprKind::Field`] when the field is
//! found in `ctx.naming.sigs.field_layouts`; unknown fields emit a
//! diagnostic and return `HirExpr::Error` — no sentinel `TypeId(0)`
//! that could silently reach codegen.
//!
//! `SafeFieldAccess` (the `?.` operator) reuses the same field
//! lowering; the null guard is materialised by a later desugar
//! pass rather than at this lowering site.

use axle_common::NodeId;
use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::tables::builtin_properties::builtin_property;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FieldSlot;

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};

use super::builtin_property_lowering::lower_builtin_property;
use super::range_access::{range_field_access, range_field_index};
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::safe_nav;
use crate::hir_builder::expr::mem::shared_array;
use crate::hir_builder::null_scope;
use crate::hir_builder::visibility::is_visible_here;

pub(crate) fn field_access(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    field: &str,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);

    // A prior error already produced `HirType::Error` on the receiver —
    // stay quiet to avoid a second cascade diagnostic (the same
    // anti-cascade guard `tuple_access` carries). Return the error node.
    if matches!(receiver.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }

    // Strict null discipline: a `Nullable<T>` receiver is dereferenced only
    // when sema has proven the binding non-null in the current narrowing frame
    // (`if (x != null) { x.field }`). Elsewhere, surface E0001 and steer the
    // user toward `?.` or an explicit narrowing — codegen would otherwise emit
    // a load that null-derefs at runtime.
    if matches!(receiver.ty, HirType::Nullable(_))
        && !null_scope::receiver_is_proven_non_null(&receiver, ctx)
    {
        let pretty = ctx.pretty_type(&receiver.ty);
        ctx.err(SemanticError::field_on_nullable_receiver(
            field, &pretty, span,
        ));
        return ctx.make_error(span, HirType::Error);
    }

    // Built-in property (`arr.length`, `string.length`) — resolved from the
    // declarative `builtin_properties` table (the SSOT shared with LSP member
    // completion), never an inline field-name check. `None` falls through to
    // user-field / method resolution below.
    let receiver = shared_array::array_view(ctx, receiver);
    if let Some(lowering) = builtin_property(field, &receiver.ty) {
        return lower_builtin_property(ctx, receiver, lowering, span);
    }

    // `size.w` on a tuple whose type named that position. Resolved here rather
    // than in the class-field path because a tuple has no fields to look up:
    // the name becomes the index it stands for, built as the same `TupleAccess`
    // that `size.0` builds, so nothing downstream can tell the two apart.
    if matches!(receiver.ty, HirType::Tuple(_)) {
        return tuple_label_access(ctx, receiver, field, span);
    }
    // `r.start` / `r.end` / `r.inclusive` on a range value. A name that is none
    // of the three falls through to the field lookup, which refuses it.
    if let Some(index) = range_field_index(&receiver.ty, field) {
        return range_field_access(ctx, receiver, index, span);
    }
    let Some(found) = resolve_field_or_error(ctx, &receiver, field, span) else {
        return ctx.make_error(span, HirType::Error);
    };
    let read = HirFieldExpr::of_slot(found.slot, receiver);
    ctx.make_expr(span, found.ty, HirExprKind::Field(read))
}

/// `tuple.name` — read the element the tuple's type named `name`.
///
/// The receiver is already known to be a tuple. A name that resolves
/// produces exactly the node `tuple.N` produces; one that does not is
/// reported against the shape the receiver actually has, so an author who
/// wrote the names on the wrong declaration is told which tuple was reached.
fn tuple_label_access(ctx: &mut LowerCtx, receiver: HirExpr, field: &str, span: Span) -> HirExpr {
    let HirType::Tuple(shape) = &receiver.ty else {
        return ctx.make_error(span, HirType::Error);
    };
    let Some(index) = shape.index_of(field) else {
        if shape.is_labelled() {
            let available = shape
                .label_names()
                .map(|l| format!("`{l}`"))
                .collect::<Vec<_>>()
                .join(", ");
            ctx.err(SemanticError::tuple_label_not_found(
                field, &available, span,
            ));
        } else {
            ctx.err(SemanticError::tuple_has_no_labels(field, shape.len(), span));
        }
        return ctx.make_error(span, HirType::Error);
    };
    let Some(elem_ty) = shape.get(index.index()).cloned() else {
        return ctx.make_error(span, HirType::Error);
    };
    ctx.make_expr(
        span,
        elem_ty,
        HirExprKind::TupleAccess {
            base: Box::new(receiver),
            index,
        },
    )
}

/// `tuple.N` — read the `index`-th element of a tuple value.
///
/// Lowers to [`HirExprKind::TupleAccess`] with the element type pulled from the
/// base's [`HirType::Tuple`].
///
/// The index is bounds- checked here so codegen can `extractvalue`
/// unconditionally; a non-tuple receiver or an out-of-range index emits a
/// diagnostic and returns `HirExpr::Error`.
pub(crate) fn tuple_access(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    index: FieldIndex,
    span: Span,
) -> HirExpr {
    let base = convert_expression(ctx, object);
    let HirType::Tuple(elems) = &base.ty else {
        // A prior error already produced `HirType::Error` — stay
        // quiet there to avoid a cascade; otherwise report.
        if !matches!(base.ty, HirType::Error) {
            let pretty = ctx.pretty_type(&base.ty);
            ctx.err(SemanticError::tuple_access_on_non_tuple(&pretty, span));
        }
        return ctx.make_error(span, HirType::Error);
    };
    let Some(elem_ty) = elems.get(index.index()).cloned() else {
        let arity = elems.len();
        ctx.err(SemanticError::tuple_index_out_of_bounds(index, arity, span));
        return ctx.make_error(span, HirType::Error);
    };
    ctx.make_expr(
        span,
        elem_ty,
        HirExprKind::TupleAccess {
            base: Box::new(base),
            index,
        },
    )
}

/// `obj?.field` — null-guarded read. Shares the same field-lookup machinery as
/// [`field_access`], but emits [`HirExprKind::SafeField`] so codegen can insert
/// the explicit null guard (returning `null` when the receiver is `null`
/// instead of dereferencing).
///
/// The result type is wrapped in `Nullable<T>` so the caller can chain further
/// `?.` reads.
pub(crate) fn safe_field_access(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    field: &str,
    span: Span,
) -> HirExpr {
    let receiver = convert_expression(ctx, object);

    // A prior error already produced `HirType::Error` — stay quiet to avoid a
    // second cascade diagnostic (the `field_access` anti-cascade guard).
    if matches!(receiver.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Error);
    }

    // Built-in property under `?.` (`s?.length`) — null-guarded like
    // `?.method()`: `null` when the receiver is null, otherwise the property,
    // resolved against the *peeled* type since the guard's else-branch proves
    // non-null. Reuses the shared safe-navigation ternary so the two paths
    // cannot drift.
    if let Some(lowering) = builtin_property(field, receiver.ty.peel_nullable()) {
        let object_span = object.span;
        return safe_nav::guard_null(ctx, receiver, span, |ctx, binding| {
            // Read the temp by name, as the method path does: inside the guard it
            // is proven non-null, so the identifier lowering hands back the
            // unwrapped payload. A `Local` assembled from an id and a peeled type
            // would be a second reading that misses the unwrap.
            let recv_ast = AstExpression::new(
                ExpressionKind::Identifier(binding.name.clone()),
                object_span,
                NodeId::new(0),
            );
            let recv_read = convert_expression(ctx, &recv_ast);
            lower_builtin_property(ctx, recv_read, lowering, span)
        });
    }
    let Some(found) = resolve_field_or_error(ctx, &receiver, field, span) else {
        return ctx.make_error(span, HirType::Error);
    };

    // `?.` returns `Nullable<T>` — the receiver may be null, in which
    // case the result is null; otherwise the field load runs normally.
    let ty = match found.ty {
        already @ HirType::Nullable(_) => already,
        other => HirType::Nullable(Box::new(other)),
    };
    let read = HirFieldExpr::of_slot(found.slot, receiver);
    ctx.make_expr(span, ty, HirExprKind::SafeField(read))
}

/// Shared lookup for `field_access` and `safe_field_access`:
///
/// 1. Peel any pointer wrappers off the receiver to find the owning
///    [`TypeId`] (returns `None` if the receiver isn't an object).
/// 2. Look the field name up in the owning type's layout.
///
/// On failure, emits `field_not_found` (E0016) and returns `None`.
/// Both call sites then propagate the error by returning
/// `ctx.make_error(span, HirType::Error)`.
fn resolve_field_or_error(
    ctx: &mut LowerCtx,
    receiver: &HirExpr,
    field: &str,
    span: Span,
) -> Option<FoundField> {
    let Some(class_id) = receiver.ty.peel_class_id() else {
        ctx.err_unknown_field(&receiver.ty, field, span);
        return None;
    };
    let found = lookup_field(ctx, class_id, field, span);
    if found.is_none() {
        ctx.err_unknown_field(&receiver.ty, field, span);
    }
    found
}

/// What a field name resolves to on a class.
pub(in crate::hir_builder::expr) struct FoundField {
    /// The slot, named by the class that placed it: an inherited field has one
    /// slot whichever subclass the access goes through, and every analysis keyed
    /// on a slot counts on it.
    pub slot: FieldSlot,
    pub ty: HirType,
}

/// The field `name` of the class `id` — with its visibility already answered.
///
/// The check lives here, not at the call sites, because a call site can
/// forget one: `obj?.field` did, and so does a destructuring pattern.
/// Every path that reaches a field's index comes through this function,
/// so there is nowhere left to forget it.
///
/// A refused field still resolves: lowering continues on the index it
/// found, so one access yields one diagnostic rather than a cascade.
pub(in crate::hir_builder::expr) fn lookup_field(
    ctx: &mut LowerCtx,
    id: TypeId,
    name: &str,
    span: Span,
) -> Option<FoundField> {
    let (found, sight) = ctx
        .naming
        .sigs
        .field_layouts
        .get(&id)?
        .iter()
        .enumerate()
        .find(|(_, e)| e.name == name)
        .map(|(position, entry)| {
            let slot = FieldSlot {
                origin: entry.owner_in(id),
                index: FieldIndex::at(position),
            };
            let ty = entry.ty.clone();
            (FoundField { slot, ty }, entry.sight())
        })?;
    if !is_visible_here(ctx, sight) {
        // Name the class that *wrote* the field, not the one the access went
        // through: a flattened layout carries a base's fields, and the base's
        // declaration is the one to widen.
        let owner = ctx
            .program
            .type_def(sight.declared_by.unwrap_or(id))
            .name()
            .to_string();
        ctx.err(SemanticError::field_not_visible(
            name,
            &owner,
            sight.visibility,
            span,
        ));
    }
    Some(found)
}

/// `true` iff the field at `index` of type `id` was declared `readonly`.
/// Reads the same `FieldLayoutEntry` table as [`lookup_field`], so the
/// readonly-write check in `lvalue::convert` needs no extra plumbing.
pub(in crate::hir_builder::expr) fn field_is_readonly(
    ctx: &LowerCtx,
    id: TypeId,
    index: FieldIndex,
) -> bool {
    ctx.naming
        .sigs
        .field_layouts
        .get(&id)
        .and_then(|layout| layout.get(index.index()))
        .is_some_and(|e| e.is_readonly)
}

/// Resolved form of `ctx.fn_ctx.current_class.<name>` — the building
/// blocks that both `identifier::check` (rvalue) and
/// `lvalue::convert` (lvalue) need to rewrite a bare name into an
/// implicit `self.field` reference. Factored here so the two call
/// sites don't duplicate the field lookup + self-receiver synthesis.
pub(in crate::hir_builder::expr) struct SelfFieldRef {
    /// The class being lowered, whose rules a write is held to.
    pub class_id: TypeId,
    pub field: FoundField,
    pub receiver: HirExpr,
}

/// If `ctx.fn_ctx.current_class` is set and the enclosing class declares a
/// field named `name`, return everything a caller needs to build an
/// implicit `self.field` access.
///
/// Uses `ctx.fn_ctx.current_self_param` — set by
/// `function::convert_method` — so the `self` receiver is never hardcoded
/// as `ParamId(0)`.
pub(in crate::hir_builder::expr) fn self_field_ref(
    ctx: &mut LowerCtx,
    name: &str,
    span: Span,
) -> Option<SelfFieldRef> {
    let class_id = ctx.fn_ctx.current_class?;
    let self_id = ctx.fn_ctx.current_self_param?;
    let field = lookup_field(ctx, class_id, name, span)?;
    let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
    let receiver = ctx.make_expr(span, self_ty, HirExprKind::Param(self_id));
    Some(SelfFieldRef {
        class_id,
        field,
        receiver,
    })
}

/// Emit `array_index_not_integer` (E0001) when `idx` is not an integer
/// type. Shared by `expr::mem::collections::index_access` (rvalue reads)
/// and `lvalue::index_access_lvalue` (writes) so both surfaces stamp the
/// same "a GEP index is an integer" invariant codegen relies on.
///
/// A recovery placeholder is skipped so the diagnostic isn't doubled on an
/// already-failing sub-expression; a `void` call is a real value of no type
/// and is refused.
pub(in crate::hir_builder::expr) fn require_integer_index(
    ctx: &mut LowerCtx,
    idx: &HirExpr,
    span: Span,
) {
    // Delegate integer classification to `HirType::is_integer` so a new integer
    // width added there is accepted on the write path too — a hard-coded list
    // would reject it silently, a read/write asymmetry.
    if !(idx.ty.is_integer() || idx.is_recovery_placeholder()) {
        let idx_p = ctx.pretty_type(&idx.ty);
        ctx.err(SemanticError::array_index_not_integer(&idx_p, span));
    }
}

/// `true` when `receiver` may be indexed: it has elements to address, and is
/// not a nullable the current narrowing frame leaves unproven.
///
/// A `T[] | null` read through `a[i]` would load through a null the type
/// admits, so it is refused like a field access or a method call on the same
/// receiver, and for the same reason — codegen emits no check of its own.
pub(in crate::hir_builder::expr) fn require_non_null_indexable(
    ctx: &mut LowerCtx,
    receiver: &HirExpr,
    span: Span,
) -> bool {
    if matches!(receiver.ty, HirType::Nullable(_))
        && !null_scope::receiver_is_proven_non_null(receiver, ctx)
    {
        let pretty = ctx.pretty_type(&receiver.ty);
        ctx.err(SemanticError::index_on_nullable_receiver(&pretty, span));
        return false;
    }
    // An array, a pointer to elements or a SIMD vector's lane: anything else
    // has no element to address, and the index would reach codegen untyped.
    let indexable = receiver.ty.peel_indexable().is_some()
        || matches!(
            receiver.ty.peel_nullable(),
            HirType::Vec { .. } | HirType::Error
        );
    if !indexable {
        let pretty = ctx.pretty_type(&receiver.ty);
        ctx.err(SemanticError::index_on_non_indexable(&pretty, span));
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::LocalId;

    use axle_ast::declaration::{Mutability, Visibility};
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::NodeId;

    use super::*;
    use crate::hir_builder::scope::{Symbol, SymbolKind};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn field_access_without_layout_emits_error_and_returns_error_node() {
        // Receiver is an i32 literal — no user type, no layout.
        // Returns HirExpr::Error (not a Field node with sentinel ids).
        let mut ctx = LowerCtx::new();
        let obj = int(1);
        let e = field_access(&mut ctx, &obj, "x", sp());
        assert!(
            matches!(e.kind, HirExprKind::Error),
            "must return Error node"
        );
        assert_eq!(ctx.errors.len(), 1, "field-not-found error must be emitted");
    }

    #[test]
    fn field_access_with_layout_resolves_index_and_type() {
        use crate::hir_builder::ctx::FieldLayoutEntry;
        let mut ctx = LowerCtx::new();
        let point_id = TypeId::new(3);
        ctx.naming.sigs.field_layouts.insert(
            point_id,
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
                    ty: HirType::I64,
                    visibility: Visibility::Public,
                    declared_in: Default::default(),
                    declared_by: None,
                    inherited_from: None,
                    is_readonly: false,
                    default: None,
                },
            ],
        );
        // A receiver of type `User(3)` — we fake one with a cast
        // by directly building an expression.
        ctx.fn_ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(0)),
                ty: HirType::User(point_id),
                mutability: Mutability::Mutable,
            },
        );
        let recv = Expression::new(ExpressionKind::Identifier("p".into()), sp(), NodeId::new(0));
        let e = field_access(&mut ctx, &recv, "y", sp());
        assert_eq!(e.ty, HirType::I64);
        let HirExprKind::Field(f) = e.kind else {
            panic!();
        };
        assert_eq!(f.index, FieldIndex::new(1));
        assert_eq!(f.origin, point_id);
    }

    /// `(1, true).1` — element 1 of a `(i32, bool)` tuple resolves
    /// to `bool` and lowers to a `TupleAccess` node.
    #[test]
    fn tuple_access_in_bounds_resolves_element_type() {
        let mut ctx = LowerCtx::new();
        let b = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let tuple = Expression::new(
            ExpressionKind::TupleInit(vec![int(1), b]),
            sp(),
            NodeId::new(0),
        );
        let e = tuple_access(&mut ctx, &tuple, FieldIndex::new(1), sp());
        assert_eq!(e.ty, HirType::Bool);
        let HirExprKind::TupleAccess { index, .. } = e.kind else {
            panic!("expected TupleAccess node");
        };
        assert_eq!(index, FieldIndex::new(1));
        assert!(ctx.errors.is_empty(), "no diagnostic on a valid index");
    }

    /// An index past the tuple's arity emits a diagnostic and
    /// returns an `Error` node — never an out-of-range access.
    #[test]
    fn tuple_access_out_of_bounds_emits_error() {
        let mut ctx = LowerCtx::new();
        let tuple = Expression::new(
            ExpressionKind::TupleInit(vec![int(1), int(2)]),
            sp(),
            NodeId::new(0),
        );
        let e = tuple_access(&mut ctx, &tuple, FieldIndex::new(5), sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1, "out-of-bounds index must be reported");
    }

    /// `.N` on a non-tuple receiver is a type error, not a silent
    /// pass-through.
    #[test]
    fn tuple_access_on_non_tuple_emits_error() {
        let mut ctx = LowerCtx::new();
        let not_a_tuple = int(7);
        let e = tuple_access(&mut ctx, &not_a_tuple, FieldIndex::new(0), sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1, "non-tuple receiver must be reported");
    }
}

/// Source-level refusals and acceptances for field, nullable, property and
/// tuple access. Each runs through the whole front end, so the visibility and
/// null-narrowing decisions that the helpers in this file call are part of the
/// answer.
#[cfg(test)]
mod source_access_tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    /// `a` is readable from anywhere; `secret` is readable only inside `Wrap`.
    /// The constructor writes both so neither is left unassigned.
    const WRAP_CLASS: &str =
        r#"class Wrap { pub a : i32; secret : i32; Wrap() { self.a = 1; self.secret = 2; } }"#;

    /// `size` returns a labelled tuple, the shape the tuple-label cases read.
    const LABELLED_SIZE: &str = "fn size() : (w: i32, h: i32) { return (1280, 720); }\n";

    fn with_wrap(main_source: &str) -> String {
        format!("{}{}", WRAP_CLASS, main_source)
    }

    fn assert_refused_with(source: &str, code: ErrorCode) {
        let errs = analyze_code(source).expect_err("the fixture must be refused");
        assert!(
            errs.iter().any(|e| e.code == code),
            "expected {code:?} among {errs:?}"
        );
    }

    /// The refusal must carry `code` *and* a message containing `fragment`.
    /// A code two different refusals share cannot tell them apart on its own.
    fn assert_refused_with_message(source: &str, code: ErrorCode, fragment: &str) {
        let errs = analyze_code(source).expect_err("the fixture must be refused");
        assert!(
            errs.iter()
                .any(|e| e.code == code && e.message.contains(fragment)),
            "expected {code:?} with a message containing {fragment:?}, got {errs:?}"
        );
    }

    fn assert_accepted(source: &str) {
        if let Err(errs) = analyze_code(source) {
            panic!("the fixture must be accepted, got {errs:?}");
        }
    }

    #[test]
    fn test_field_read_on_unproven_nullable_receiver_is_refused() {
        assert_refused_with(
            &with_wrap("fn main() : i32 { let w : Wrap | null = null; return w.a; }"),
            ErrorCode::E0001,
        );
    }

    #[test]
    fn test_field_read_under_null_narrowing_is_accepted() {
        assert_accepted(&with_wrap(
            "fn main() : i32 { let w : Wrap | null = new Wrap(); if (w != null) { return w.a; } return 0; }",
        ));
    }

    #[test]
    fn test_safe_field_result_assigned_to_non_nullable_is_refused() {
        assert_refused_with(
            &with_wrap(
                "fn main() : i32 { let w : Wrap | null = null; let v : i32 = w?.a; return v; }",
            ),
            ErrorCode::E0001,
        );
    }

    #[test]
    fn test_safe_field_result_assigned_to_nullable_is_accepted() {
        assert_accepted(&with_wrap(
            "fn main() : i32 { let w : Wrap | null = null; let v : i32 | null = w?.a; return 0; }",
        ));
    }

    #[test]
    fn test_field_of_nullable_call_result_is_refused() {
        assert_refused_with(
            &with_wrap(
                "fn find() : Wrap | null { return null; }\nfn main() : i32 { return find().a; }",
            ),
            ErrorCode::E0001,
        );
    }

    #[test]
    fn test_length_property_on_nullable_class_is_refused() {
        assert_refused_with(
            &with_wrap("fn main() : i32 { let w : Wrap | null = null; return w.length as i32; }"),
            ErrorCode::E0001,
        );
    }

    #[test]
    fn test_field_read_on_scalar_is_refused_as_missing_field() {
        assert_refused_with(
            "fn main() : i32 { let n : i32 = 5; return n.a; }",
            ErrorCode::E0016,
        );
    }

    #[test]
    fn test_length_property_on_scalar_is_refused() {
        assert_refused_with(
            "fn main() : i32 { let n : i32 = 5; return n.length as i32; }",
            ErrorCode::E0016,
        );
    }

    /// A two-element tuple has positions 0 and 1; position 2 is the first one past
    /// the arity, the off-by-one an index guard most often gets wrong.
    #[test]
    fn test_tuple_index_equal_to_arity_is_refused() {
        assert_refused_with(
            "fn main() : i32 { let t : (i32, i32) = (1, 2); return t.2; }",
            ErrorCode::E0016,
        );
    }

    #[test]
    fn test_tuple_index_on_class_instance_is_refused() {
        assert_refused_with(
            &with_wrap("fn main() : i32 { let w : Wrap = new Wrap(); return w.0; }"),
            ErrorCode::E0001,
        );
    }

    #[test]
    fn test_tuple_label_differing_only_by_case_is_refused() {
        let source = format!("{LABELLED_SIZE}fn main() : i32 {{ let s = size(); return s.W; }}");
        assert_refused_with_message(&source, ErrorCode::E0016, "no element named `W`");
    }

    #[test]
    fn test_tuple_name_on_unlabelled_tuple_is_refused() {
        assert_refused_with_message(
            "fn main() : i32 { let t : (i32, i32) = (1, 2); return t.w; }",
            ErrorCode::E0016,
            "have no names",
        );
    }

    #[test]
    fn test_tuple_declared_label_is_accepted() {
        let source = format!("{LABELLED_SIZE}fn main() : i32 {{ let s = size(); return s.h; }}");
        assert_accepted(&source);
    }

    #[test]
    fn test_private_field_read_from_outside_its_class_is_refused() {
        assert_refused_with(
            &with_wrap("fn main() : i32 { let w : Wrap = new Wrap(); return w.secret; }"),
            ErrorCode::E0004,
        );
    }

    #[test]
    fn test_public_field_read_from_outside_its_class_is_accepted() {
        assert_accepted(&with_wrap(
            "fn main() : i32 { let w : Wrap = new Wrap(); return w.a; }",
        ));
    }
}
