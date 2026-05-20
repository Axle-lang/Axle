//! Heap / arena / stack allocation expressions: `new`, `malloc`,
//! arena-allocated constructors, and struct literals.
//!
//! These variants decide **where** a value is stored. The AST has
//! already tagged which flavour by the syntactic form; HIR keeps
//! the distinction in its variant (`HeapAlloc`, `ArenaAlloc`,
//! `MallocArray`, `StructInit`) so later passes can reason about
//! ownership directly from the HIR shape.
//!
//! As with calls, the `TypeId` for the allocated type is a
//! placeholder until the type table on `HirProgram` is populated —
//! the children of the expression are still walked so their type
//! info propagates.

use super::super::super::ctx::LowerCtx;
use super::super::super::stdlib_class;
use super::super::super::types::resolve_type;
use super::super::convert_expression;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use axle_ast::expression::FieldInit;
use axle_ast::types::AxleType;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    naming, ArenaId, HirAllocation, HirArenaAllocation, HirExpr, HirExprKind, HirFieldInit,
    HirStructInit, HirType, TypeId,
};

/// Shape of a named-class allocation — selects the outer HIR type
/// and the `HirExprKind` variant built by [`lower_named_alloc`].
#[derive(Clone, Copy)]
enum AllocShape {
    /// `new ClassName(args)` → `HeapOwned<User(ty)>` + `HeapAlloc`.
    /// Also validates the ctor arity against the registered signature.
    Heap,
    /// `new shared ClassName(args)` → `HeapShared<User(ty)>` +
    /// `SharedAlloc`. Routes through the atomic-refcount runtime.
    Shared,
    /// Compiler-inserted arena allocation → `ArenaRef<User(ty), 0>` +
    /// `ArenaAlloc`.
    Arena,
}

/// Factored lowering for `new` and arena allocations. The two share
/// the full shape: resolve class type → on miss, walk args for
/// errors and emit `HirExpr::Error` → otherwise lower args, build
/// the outer wrapper type, emit the correct `HirExprKind` variant.
fn lower_named_alloc(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    generic_args: &[AxleType],
    span: Span,
    shape: AllocShape,
) -> HirExpr {
    // `new Foo<T>(args)` must resolve to the per-T instantiation
    // TypeId, not the template's, so the ctor + method tables on
    // the receiver are the cloned ones. Route through
    // `try_instantiate` for the generic case; fall back to the
    // standard type lookup otherwise.
    let resolved: Option<TypeId> = if generic_args.is_empty() {
        ctx.lookup_type_or_err(class_name, span)
    } else {
        match stdlib_class::try_instantiate(ctx, class_name, generic_args, span) {
            Some(HirType::User(id)) => Some(id),
            // Both `Error` (diagnostic already emitted) and `None`
            // (template not found) fail the allocation site silently.
            _ => None,
        }
    };
    let Some(ty_id) = resolved else {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    };
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    match shape {
        AllocShape::Shared => {
            check_ctor_signature(ctx, class_name, &hir_args, span);
            ctx.make_expr(
                span,
                HirType::HeapShared(Box::new(HirType::User(ty_id))),
                HirExprKind::SharedAlloc(HirAllocation {
                    ty: ty_id,
                    args: hir_args,
                }),
            )
        }
        AllocShape::Heap => {
            // Stdlib handle classes are i32 registry handles at the
            // LLVM level — `new AtomicInteger(7)` lowers to a direct
            // call to the native `_new(7)` and returns the i32
            // handle verbatim. The resulting expression's type is
            // `User(id)` (no `HeapOwned` wrap) so the declared type
            // of a `let ai : AtomicInteger` matches without a cast.
            if ctx.program.stdlib_handle_classes.contains(&ty_id) {
                // Validate the user-supplied arg count + types
                // against the synthetic ctor — stdlib handle
                // classes were silently accepting wrong-arity calls
                // before this guard.
                check_ctor_signature(ctx, class_name, &hir_args, span);
                return ctx.make_expr(
                    span,
                    HirType::User(ty_id),
                    HirExprKind::HeapAlloc(HirAllocation {
                        ty: ty_id,
                        args: hir_args,
                    }),
                );
            }
            check_ctor_signature(ctx, class_name, &hir_args, span);
            ctx.make_expr(
                span,
                HirType::HeapOwned(Box::new(HirType::User(ty_id))),
                HirExprKind::HeapAlloc(HirAllocation {
                    ty: ty_id,
                    args: hir_args,
                }),
            )
        }
        AllocShape::Arena => ctx.make_expr(
            span,
            HirType::ArenaRef(Box::new(HirType::User(ty_id)), ArenaId::new(0)),
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: ty_id,
                args: hir_args,
                arena: ArenaId::new(0),
            }),
        ),
    }
}

/// `new ClassName(args)` → heap-allocated object with a known type.
/// `generic_args` carries `<T, ...>` when the call site is on a
/// generic class — empty for non-generic constructors.
///
/// `shared = true` selects the refcounted tier: emits
/// `HirExprKind::SharedAlloc` typed `HeapShared<T>`. Default
/// (`shared = false`) emits `HeapAlloc` typed `HeapOwned<T>`.
pub(crate) fn new_expr(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    generic_args: &[AxleType],
    shared: bool,
    span: Span,
) -> HirExpr {
    let shape = if shared {
        AllocShape::Shared
    } else {
        AllocShape::Heap
    };
    lower_named_alloc(ctx, class_name, args, generic_args, span, shape)
}

/// Validate `new Class(args)` against the class's constructor signature.
///
/// The constructor lives as a top-level `HirFunction` named
/// `Class::__ctor` after synthesis (`naming::ctor_of`). Its first
/// parameter is the receiver `this`, which `new Class(…)` supplies
/// implicitly — user args compare against `params.len() - 1`. No-op
/// when the ctor hasn't been registered yet (forward reference /
/// parameterless default).
fn check_ctor_signature(ctx: &mut LowerCtx, class_name: &str, args: &[HirExpr], span: Span) {
    let Some(param_types) = ctor_user_param_types(ctx, class_name) else {
        return;
    };
    if !check_arity(ctx, param_types.len(), args.len(), span) {
        return;
    }
    check_arg_types(ctx, args, &param_types);
}

/// Look up the constructor's user-visible parameter types (i.e.
/// every parameter except the implicit `this` receiver). Returns
/// `None` when the ctor symbol or its lowered slot isn't reachable
/// yet — both cases are silent on purpose.
fn ctor_user_param_types(ctx: &LowerCtx, class_name: &str) -> Option<Vec<HirType>> {
    let ctor_name = naming::ctor_of(class_name);
    let fid = ctx.naming.ids.lookup_function(&ctor_name)?;
    let func = ctx.program.functions.get(fid.0 as usize)?;
    Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect())
}

/// Compare expected vs found arity at a call site. Emits E0006 and
/// returns `false` on mismatch so the caller can skip per-arg type
/// validation (which would only produce noise).
fn check_arity(ctx: &mut LowerCtx, expected: usize, found: usize, span: Span) -> bool {
    if expected == found {
        return true;
    }
    ctx.err(SemanticError::wrong_argument_count(expected, found, span));
    false
}

/// Per-argument assignability check, mirroring
/// `expr::calls::check_call_signature` but specialised for the
/// `new` site so the ctor's user-visible param list (no implicit
/// receiver) feeds the loop directly.
fn check_arg_types(ctx: &mut LowerCtx, args: &[HirExpr], param_types: &[HirType]) {
    for (arg, pty) in args.iter().zip(param_types.iter()) {
        if ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            continue;
        }
        let exp = ctx.pretty_type(pty);
        let got = ctx.pretty_type(&arg.ty);
        ctx.err(SemanticError::argument_type_mismatch(&exp, &got, arg.span));
    }
}

/// Compiler-inserted arena allocation (pass 5 decides to keep an
/// object stack-local in its arena).
pub(crate) fn arena_allocate(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    generic_args: &[AxleType],
    span: Span,
) -> HirExpr {
    lower_named_alloc(ctx, class_name, args, generic_args, span, AllocShape::Arena)
}

/// `malloc<T>(count)` — typed-count array allocation on the heap.
pub(crate) fn malloc(
    ctx: &mut LowerCtx,
    target: &AxleType,
    count: &AstExpression,
    span: Span,
) -> HirExpr {
    let elem = resolve_type(ctx, target, span);
    let count_hir = convert_expression(ctx, count);
    // The count is the number of elements — it must be integer.
    // Floats / strings / objects / null land here as hard errors.
    if !count_hir.ty.is_integer() && !matches!(count_hir.ty, HirType::Unit) {
        let found = ctx.pretty_type(&count_hir.ty);
        ctx.err(SemanticError::malloc_count_not_integer(
            &found,
            count_hir.span,
        ));
    }
    ctx.make_expr(
        span,
        HirType::HeapOwned(Box::new(elem.clone())),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem,
            count: Box::new(count_hir),
        }),
    )
}

/// `StructName { field: value, ... }` — struct literal.
pub(crate) fn struct_init(
    ctx: &mut LowerCtx,
    name: &str,
    fields: &[FieldInit],
    span: Span,
) -> HirExpr {
    let Some(ty_id) = ctx.lookup_type_or_err(name, span) else {
        for f in fields {
            let _ = convert_expression(ctx, &f.value);
        }
        return ctx.make_error(span, HirType::Unit);
    };
    // Look each written name up in the recorded field layout so the
    // emitted HIR index always matches the struct's declaration
    // order (not the write order). Unknown field names emit E0016;
    // the field is then dropped from the HIR so codegen never sees
    // an out-of-bounds index — the diagnostic is sufficient.
    let layout = ctx.naming.sigs.field_layouts.get(&ty_id).cloned();
    let hir_fields = fields
        .iter()
        .filter_map(|f| {
            let value = convert_expression(ctx, &f.value);
            let index = layout
                .as_ref()
                .and_then(|l| l.iter().position(|entry| entry.name == f.name))
                .map(|i| i as u32);
            match index {
                Some(idx) => Some(HirFieldInit {
                    index: idx,
                    value,
                    span: f.span,
                }),
                None => {
                    ctx.err(SemanticError::field_not_found(name, &f.name, f.span));
                    None
                }
            }
        })
        .collect();
    ctx.make_expr(
        span,
        HirType::User(ty_id),
        HirExprKind::StructInit(HirStructInit {
            ty: ty_id,
            fields: hir_fields,
        }),
    )
}

#[cfg(test)]
#[path = "allocation_tests.rs"]
mod tests;
