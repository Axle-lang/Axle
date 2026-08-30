//! Member access: `obj.field`, `obj?.field`.
//!
//! `FieldAccess` lowers to `HirExprKind::Field` when the field is
//! found in `ctx.naming.sigs.field_layouts`; unknown fields emit a
//! diagnostic and return `HirExpr::Error` — no sentinel `TypeId(0)`
//! that could silently reach codegen.
//! `SafeFieldAccess` (the `?.` operator) reuses the same field
//! lowering; the null guard is materialised by a later desugar
//! pass rather than at this lowering site.

use super::builtin_property_lowering::lower_builtin_property;
use crate::error::SemanticError;
use crate::hir_builder::ctx::{FieldSight, LowerCtx};
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::safe_nav;
use crate::hir_builder::module_key::ModuleKey;
use crate::hir_builder::null_scope::NullKey;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::builtin_properties::builtin_property;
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
    ctx.make_expr(
        span,
        ty,
        HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), index, class_id)),
    )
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
    match lookup_field(ctx, class_id, field, span) {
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

/// Whether the access being lowered may see this field.
///
/// Four rungs name a place, nested — the declaring class, its file, its
/// crate, everywhere — and `pub(derived)` names a set of types instead,
/// so it is answered by the inheritance relation rather than by the
/// module key.
///
/// The unmarked rung is the declaring class for a `class` member and the
/// declaring file for a `struct` one; the two are told apart when the
/// declaration is lowered, so what arrives here is already the resolved
/// rung.
fn is_field_visible_here(ctx: &LowerCtx, sight: FieldSight) -> bool {
    // The stdlib compiling itself reaches its own fields. The flag is set
    // only when the *source* being compiled is a stdlib module, so it
    // grants user code nothing — and it is what keeps 44 files that
    // declare no marker at all compiling.
    if ctx.is_stdlib_module {
        return true;
    }
    let FieldSight {
        visibility,
        declared_in,
        declared_by,
    } = sight;
    match visibility {
        axle_ast::Visibility::Public => true,
        axle_ast::Visibility::Crate => match (declared_in, ctx.current_module) {
            (ModuleKey::User { krate: a, .. }, ModuleKey::User { krate: b, .. }) => a == b,
            // A stdlib field never reaches a user crate, whatever it is
            // marked: the two are not the same crate.
            _ => false,
        },
        axle_ast::Visibility::File => declared_in == ctx.current_module,
        // The two rungs below refuse on a missing owner rather than
        // admitting: an unattributable field is one the compiler
        // synthesised, and no user source names one. Refusing costs a
        // diagnostic nobody can trigger; admitting would open every
        // synthesised field to every module.
        // The class being lowered, or one that derives from the declaring
        // one — `is_subclass_or_same` answers for a subclass and for a
        // trait implementer alike.
        axle_ast::Visibility::Derived => match (declared_by, ctx.fn_ctx.current_class) {
            (Some(owner), Some(here)) => ctx.is_subclass_or_same(here, owner),
            _ => false,
        },
        // Without a marker a field is its own declaration's. Keyed on
        // `declared_by` rather than on the class the layout belongs to: a
        // flattened layout carries a base's fields, and inheriting one
        // does not grant the subclass a reach its author never gave.
        axle_ast::Visibility::Private => match (declared_by, ctx.fn_ctx.current_class) {
            (Some(owner), Some(here)) => owner == here,
            _ => false,
        },
    }
}

/// The field's index and type — with its visibility already answered.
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
) -> Option<(u32, HirType)> {
    let (index, ty, sight) = ctx
        .naming
        .sigs
        .field_layouts
        .get(&id)?
        .iter()
        .enumerate()
        .find(|(_, e)| e.name == name)
        .map(|(idx, e)| (idx as u32, e.ty.clone(), e.sight()))?;
    if !is_field_visible_here(ctx, sight) {
        // The class to name is the one that *wrote* the field, not the one
        // the access went through: a flattened layout carries a base's
        // fields, and the declaration the reader must go widen is the
        // base's.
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
    Some((index, ty))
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
    let (index, field_ty) = lookup_field(ctx, class_id, name, span)?;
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
                    declared_in: Default::default(),
                    declared_by: None,
                    is_readonly: false,
                    default: None,
                },
                FieldLayoutEntry {
                    name: "y".into(),
                    ty: HirType::I64,
                    visibility: axle_ast::Visibility::Public,
                    declared_in: Default::default(),
                    declared_by: None,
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
