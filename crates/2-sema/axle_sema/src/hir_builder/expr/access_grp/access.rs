//! Member access: `obj.field`, `obj?.field`.
//!
//! `FieldAccess` lowers to `HirExprKind::Field` when the field is
//! found in `ctx.naming.sigs.field_layouts`; unknown fields emit a
//! diagnostic and return `HirExpr::Error` — no sentinel `TypeId(0)`
//! that could silently reach codegen.
//! `SafeFieldAccess` (the `?.` operator) reuses the same field
//! lowering; the null guard is materialised by a later desugar
//! pass rather than at this lowering site.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::{lower_property_call, safe_nav};
use crate::hir_builder::null_scope::NullKey;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::builtin_properties::{builtin_property, PropertyLowering};
use axle_hir::{HirExpr, HirExprKind, HirFieldExpr, HirType, TypeId};

/// Placeholder "type name" passed to [`SemanticError::field_not_found`]
/// when a field access targets a non-object receiver (a primitive, a
/// pointer, …). Shared by the rvalue (`access`) and lvalue paths so the
/// two report the same wording. The real class name is used whenever the
/// receiver *is* an object whose field is simply missing.
pub(super) const NON_OBJECT_TYPE_LABEL: &str = "(non-object type)";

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
        return ctx.make_error(span, HirType::Unit);
    }
    // Strict null discipline: a `Nullable<T>` receiver can only be
    // dereferenced when sema has proven the binding non-null in the
    // current narrowing frame (`if (x != null) { x.field }`). Anywhere
    // else, surface E0001 and steer the user toward `?.` or an
    // explicit `if (x != null)` narrowing — codegen would otherwise
    // emit a load that null-derefs at runtime.
    if matches!(receiver.ty, HirType::Nullable(_)) && !is_receiver_proven_non_null(&receiver, ctx) {
        let pretty = ctx.pretty_type(&receiver.ty);
        ctx.err(SemanticError::field_on_nullable_receiver(
            field, &pretty, span,
        ));
        return ctx.make_error(span, HirType::Unit);
    }
    // Built-in property (`arr.length`, `string.length`) — resolved from the
    // declarative `builtin_properties` table (the SSOT shared with LSP member
    // completion), never an inline field-name check. `None` falls through to
    // user-field / method resolution below.
    if let Some(lowering) = builtin_property(field, &receiver.ty) {
        return lower_builtin_property(ctx, receiver, lowering, span);
    }
    // `size.w` on a tuple whose type named that position. Resolved here
    // rather than in the class-field path because a tuple has no fields to
    // look up: the name is turned into the index it stands for, and what is
    // built is the same `TupleAccess` that `size.0` builds. Nothing
    // downstream can tell the two spellings apart, which is the point.
    if matches!(receiver.ty, HirType::Tuple(_)) {
        return tuple_label_access(ctx, receiver, field, span);
    }
    let Some((index, ty, class_id)) = resolve_field_or_error(ctx, &receiver, field, span) else {
        return ctx.make_error(span, HirType::Unit);
    };
    enforce_field_visibility(ctx, class_id, field, span);
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), index, class_id)),
    )
}

/// `<receiver>.length` — the element count of an indexable, as `i64`.
///
/// The length source is read through the same classifier the indexed
/// access uses, so `arr.length` and the guard on `arr[i]` can never mean
/// different lengths. Shared with the array `for-of` desugar
/// (`stmt::loops::for_of_array`), which builds the same read for its loop bound: one
/// producer, so the bound the loop counts to is the bound the guard is
/// proven against.
pub(crate) fn array_len_of(ctx: &mut LowerCtx, receiver: HirExpr, span: Span) -> HirExpr {
    let len_source = crate::hir_builder::bounds::len_source_of(&receiver.ty);
    ctx.make_expr(
        span,
        HirType::I64,
        HirExprKind::ArrayLen(axle_hir::HirArrayLen {
            receiver: Box::new(receiver),
            len_source,
        }),
    )
}

/// Lower a resolved built-in property to its HIR form: the `ArrayLen`
/// intrinsic (`i64`) for an indexable's element count, or a stdlib call on the
/// receiver for a `StdlibCall` property (`string.length` → the codepoint-count
/// helper). A `StdlibCall` whose helper isn't in scope (bootstrap harness)
/// yields an error node of the property's return type.
fn lower_builtin_property(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    lowering: PropertyLowering,
    span: Span,
) -> HirExpr {
    match lowering {
        PropertyLowering::ArrayLen => array_len_of(ctx, receiver, span),
        PropertyLowering::StdlibCall { symbol, ret } => {
            lower_property_call(ctx, receiver, symbol, ret.clone(), span)
                .unwrap_or_else(|| ctx.make_error(span, ret))
        }
    }
}

/// `tuple.name` — read the element the tuple's type named `name`.
///
/// The receiver is already known to be a tuple. A name that resolves
/// produces exactly the node `tuple.N` produces; one that does not is
/// reported against the shape the receiver actually has, so an author who
/// wrote the names on the wrong declaration is told which tuple was reached.
fn tuple_label_access(ctx: &mut LowerCtx, receiver: HirExpr, field: &str, span: Span) -> HirExpr {
    let HirType::Tuple(shape) = &receiver.ty else {
        return ctx.make_error(span, HirType::Unit);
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
        return ctx.make_error(span, HirType::Unit);
    };
    let Some(elem_ty) = shape.get(index as usize).cloned() else {
        return ctx.make_error(span, HirType::Unit);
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
/// Lowers to [`HirExprKind::TupleAccess`] with the element type
/// pulled from the base's `HirType::Tuple`. The index is bounds-
/// checked here so codegen can `extractvalue` unconditionally; a
/// non-tuple receiver or an out-of-range index emits a diagnostic
/// and returns `HirExpr::Error`.
pub(crate) fn tuple_access(
    ctx: &mut LowerCtx,
    object: &AstExpression,
    index: u32,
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
        return ctx.make_error(span, HirType::Unit);
    };
    let Some(elem_ty) = elems.get(index as usize).cloned() else {
        let arity = elems.len();
        ctx.err(SemanticError::tuple_index_out_of_bounds(index, arity, span));
        return ctx.make_error(span, HirType::Unit);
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

/// `true` when the receiver is a `Local` / `Param` binding that the
/// current null-narrowing scope has proven non-null. Field access
/// chains (`a.b.c`) and call results don't have a stable identity
/// to track, so they always read as "unproven" — the caller must
/// fall back to `?.` for those.
fn is_receiver_proven_non_null(receiver: &HirExpr, ctx: &LowerCtx) -> bool {
    let key = match &receiver.kind {
        HirExprKind::Local(id) => NullKey::Local(*id),
        HirExprKind::Param(id) => NullKey::Param(*id),
        _ => return false,
    };
    ctx.fn_ctx.null_scope.is_non_null(key)
}

/// `obj?.field` — null-guarded read. Shares the same field-lookup
/// machinery as [`field_access`], but emits [`HirExprKind::SafeField`]
/// so codegen can insert the explicit null guard (returning `null`
/// when the receiver is `null` instead of dereferencing). The result
/// type is wrapped in `Nullable<T>` so the caller can chain further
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
        return ctx.make_error(span, HirType::Unit);
    }
    // Built-in property under `?.` (`s?.length`) — null-guarded exactly like
    // `?.method()`: `null` when the receiver is null, otherwise the property.
    // Resolved against the *peeled* (non-null) type, since the else-branch of
    // the guard has proven the receiver non-null. Reuses the shared
    // safe-navigation ternary so the two paths cannot drift.
    if let Some(lowering) = builtin_property(field, receiver.ty.peel_nullable()) {
        return safe_nav::guard_null(ctx, receiver, span, |ctx, binding| {
            let recv_read = ctx.make_expr(
                span,
                binding.ty.peel_nullable().clone(),
                HirExprKind::Local(binding.tmp),
            );
            lower_builtin_property(ctx, recv_read, lowering, span)
        });
    }
    let Some((index, base_ty, class_id)) = resolve_field_or_error(ctx, &receiver, field, span)
    else {
        return ctx.make_error(span, HirType::Unit);
    };
    // `?.` returns `Nullable<T>` — the receiver may be null, in which
    // case the result is null; otherwise the field load runs normally.
    let ty = match base_ty {
        HirType::Nullable(_) => base_ty,
        other => HirType::Nullable(Box::new(other)),
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::SafeField(HirFieldExpr::new(Box::new(receiver), index, class_id)),
    )
}

/// Shared lookup for `field_access` and `safe_field_access`:
///
/// 1. Peel any pointer wrappers off the receiver to find the owning
///    `TypeId` (returns `None` if the receiver isn't an object).
/// 2. Look the field name up in the owning type's layout.
///
/// On failure, emits `field_not_found` (E0016) and returns `None`.
/// Both call sites then propagate the error by returning
/// `ctx.make_error(span, HirType::Unit)`.
fn resolve_field_or_error(
    ctx: &mut LowerCtx,
    receiver: &HirExpr,
    field: &str,
    span: Span,
) -> Option<(u32, HirType, TypeId)> {
    let Some(class_id) = receiver.ty.peel_class_id() else {
        ctx.err(SemanticError::field_not_found(
            NON_OBJECT_TYPE_LABEL,
            field,
            span,
        ));
        return None;
    };
    match lookup_field(ctx, class_id, field) {
        Some((idx, ty)) => Some((idx, ty, class_id)),
        None => {
            ctx.err(SemanticError::field_not_found(
                &ctx.pretty_type_id(class_id),
                field,
                span,
            ));
            None
        }
    }
}

/// Visibility enforcement. The field is reachable if either:
/// public, we're inside the stdlib, or the owning type was
/// declared in the current compile unit (single-file sema keeps
/// this via `ctx.naming.ids.types_by_name`). The last clause
/// becomes a real cross-module check once sema tracks multi-
/// module state.
pub(in crate::hir_builder::expr) fn enforce_field_visibility(
    ctx: &mut LowerCtx,
    class_id: TypeId,
    field: &str,
    span: Span,
) {
    let Some(entry) = ctx
        .naming
        .sigs
        .field_layouts
        .get(&class_id)
        .and_then(|layout| layout.iter().find(|e| e.name == field))
    else {
        return;
    };
    if !is_field_visible_here(ctx, class_id, entry.visibility) {
        let visibility = entry.visibility;
        ctx.err(SemanticError::field_not_visible(field, visibility, span));
    }
}

/// Visibility check. "Same module" collapses to "declared in the current
/// compile unit" since sema is single-file; a real cross-module check lands
/// with `ctx.current_module`.
fn is_field_visible_here(ctx: &LowerCtx, owner: TypeId, visibility: axle_ast::Visibility) -> bool {
    match visibility {
        axle_ast::Visibility::Public => true,
        axle_ast::Visibility::Private | axle_ast::Visibility::Protected => {
            if ctx.is_stdlib_module {
                return true;
            }
            // Only a class declared in *this* unit (the `local` view) may
            // reach its own `private`/`protected` field — a stdlib class
            // pulled in through `base` (populated on a workspace build) must
            // not have its private fields readable from user code. On a
            // single-crate build `base` is empty, so `local` is the whole
            // set and behaviour is unchanged.
            ctx.naming.ids.contains_local_type_id(owner)
        }
    }
}

pub(in crate::hir_builder::expr) fn lookup_field(
    ctx: &LowerCtx,
    id: TypeId,
    name: &str,
) -> Option<(u32, HirType)> {
    let layout = ctx.naming.sigs.field_layouts.get(&id)?;
    layout
        .iter()
        .enumerate()
        .find(|(_, e)| e.name == name)
        .map(|(idx, e)| (idx as u32, e.ty.clone()))
}

/// `true` iff the field at `index` of type `id` was declared `readonly`.
/// Reads the same `FieldLayoutEntry` table as [`lookup_field`], so the
/// readonly-write check in `lvalue::convert` needs no extra plumbing.
pub(in crate::hir_builder::expr) fn field_is_readonly(
    ctx: &LowerCtx,
    id: TypeId,
    index: u32,
) -> bool {
    ctx.naming
        .sigs
        .field_layouts
        .get(&id)
        .and_then(|layout| layout.get(index as usize))
        .is_some_and(|e| e.is_readonly)
}

/// Resolved form of `ctx.fn_ctx.current_class.<name>` — the building
/// blocks that both `identifier::check` (rvalue) and
/// `lvalue::convert` (lvalue) need to rewrite a bare name into an
/// implicit `self.field` reference. Factored here so the two call
/// sites don't duplicate the field lookup + self-receiver synthesis.
pub(in crate::hir_builder::expr) struct SelfFieldRef {
    pub class_id: TypeId,
    pub index: u32,
    pub field_ty: HirType,
    pub receiver: HirExpr,
}

/// If `ctx.fn_ctx.current_class` is set and the enclosing class declares a
/// field named `name`, return everything a caller needs to build an
/// implicit `self.field` access. Uses `ctx.fn_ctx.current_self_param` — set by
/// `function::convert_method` — so the `self` receiver is never hardcoded
/// as `ParamId(0)`.
pub(in crate::hir_builder::expr) fn self_field_ref(
    ctx: &mut LowerCtx,
    name: &str,
    span: Span,
) -> Option<SelfFieldRef> {
    let class_id = ctx.fn_ctx.current_class?;
    let self_id = ctx.fn_ctx.current_self_param?;
    let (index, field_ty) = lookup_field(ctx, class_id, name)?;
    let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
    let receiver = ctx.make_expr(span, self_ty, HirExprKind::Param(self_id));
    Some(SelfFieldRef {
        class_id,
        index,
        field_ty,
        receiver,
    })
}

/// Emit `array_index_not_integer` (E0001) when `idx` is not an integer
/// type. Shared by `expr::mem::collections::index_access` (rvalue reads)
/// and `lvalue::index_access_lvalue` (writes) so both surfaces stamp the
/// same "a GEP index is an integer" invariant codegen relies on. `Unit`
/// / `Error` are post-error sentinels and skipped so the diagnostic
/// isn't doubled on an already-failing sub-expression.
pub(in crate::hir_builder::expr) fn require_integer_index(
    ctx: &mut LowerCtx,
    idx: &HirExpr,
    span: Span,
) {
    // Delegate integer classification to the single source of truth
    // (`HirType::is_integer`) so a future integer width added there is
    // accepted on the write path too — a hard-coded list would silently
    // reject it, creating a read/write asymmetry. `Unit`/`Error` are
    // post-error sentinels absorbed here so the diagnostic isn't doubled.
    if !(idx.ty.is_integer() || matches!(idx.ty, HirType::Unit | HirType::Error)) {
        let idx_p = ctx.pretty_type(&idx.ty);
        ctx.err(SemanticError::array_index_not_integer(&idx_p, span));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn field_access_without_layout_emits_error_and_returns_error_node() {
        // Receiver is an i32 literal — no user type, no layout.
        // Now returns HirExpr::Error (not a Field node with sentinel ids).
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
                    visibility: axle_ast::Visibility::Public,
                    is_readonly: false,
                    default: None,
                },
                FieldLayoutEntry {
                    name: "y".into(),
                    ty: HirType::I64,
                    visibility: axle_ast::Visibility::Public,
                    is_readonly: false,
                    default: None,
                },
            ],
        );
        // A receiver of type `User(3)` — we fake one with a cast
        // by directly building an expression.
        ctx.fn_ctx.scope.declare(
            "p".into(),
            crate::hir_builder::scope::Symbol {
                kind: crate::hir_builder::scope::SymbolKind::Local(axle_hir::LocalId::new(0)),
                ty: HirType::User(point_id),
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let recv = Expression::new(ExpressionKind::Identifier("p".into()), sp(), NodeId::new(0));
        let e = field_access(&mut ctx, &recv, "y", sp());
        assert_eq!(e.ty, HirType::I64);
        let HirExprKind::Field(f) = e.kind else {
            panic!();
        };
        assert_eq!(f.index, 1);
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
        let e = tuple_access(&mut ctx, &tuple, 1, sp());
        assert_eq!(e.ty, HirType::Bool);
        let HirExprKind::TupleAccess { index, .. } = e.kind else {
            panic!("expected TupleAccess node");
        };
        assert_eq!(index, 1);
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
        let e = tuple_access(&mut ctx, &tuple, 5, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1, "out-of-bounds index must be reported");
    }

    /// `.N` on a non-tuple receiver is a type error, not a silent
    /// pass-through.
    #[test]
    fn tuple_access_on_non_tuple_emits_error() {
        let mut ctx = LowerCtx::new();
        let not_a_tuple = int(7);
        let e = tuple_access(&mut ctx, &not_a_tuple, 0, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1, "non-tuple receiver must be reported");
    }
}
