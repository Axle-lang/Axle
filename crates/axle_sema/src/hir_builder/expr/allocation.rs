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

use super::super::ctx::LowerCtx;
use super::super::types::resolve_type;
use super::convert_expression;
use crate::assignability::AssignContext;
use crate::error::SemanticError;
use axle_ast::expression::FieldInit;
use axle_ast::types::AxleType;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
#[cfg(test)]
use axle_hir::TypeId;
use axle_hir::{
    naming, ArenaId, HirAllocation, HirArenaAllocation, HirExpr, HirExprKind, HirFieldInit,
    HirStructInit, HirType,
};

/// Shape of a named-class allocation — selects the outer HIR type
/// and the `HirExprKind` variant built by [`lower_named_alloc`].
#[derive(Clone, Copy)]
enum AllocShape {
    /// `new ClassName(args)` → `HeapOwned<User(ty)>` + `HeapAlloc`.
    /// Also validates the ctor arity against the registered signature.
    Heap,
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
    span: Span,
    shape: AllocShape,
) -> HirExpr {
    let Some(ty_id) = ctx.lookup_type_or_err(class_name, span) else {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    };
    let hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    match shape {
        AllocShape::Heap => {
            // Stdlib handle classes are i32 registry handles at the
            // LLVM level — `new AtomicInteger(7)` lowers to a direct
            // call to the native `_new(7)` and returns the i32
            // handle verbatim. The resulting expression's type is
            // `User(id)` (no `HeapOwned` wrap) so the declared type
            // of a `let ai : AtomicInteger` matches without a cast.
            if ctx.program.stdlib_handle_classes.contains(&ty_id) {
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
pub fn new_expr(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    lower_named_alloc(ctx, class_name, args, span, AllocShape::Heap)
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
    let fid = ctx.naming.ids.functions_by_name.get(&ctor_name).copied()?;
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
pub fn arena_allocate(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    lower_named_alloc(ctx, class_name, args, span, AllocShape::Arena)
}

/// `malloc<T>(count)` — typed-count array allocation on the heap.
pub fn malloc(ctx: &mut LowerCtx, target: &AxleType, count: &AstExpression, span: Span) -> HirExpr {
    let elem = resolve_type(ctx, target, span);
    let count_hir = convert_expression(ctx, count);
    // The count is the number of elements — it must be integer.
    // Floats / strings / objects / null land here as hard errors
    // (legacy pass2_resolution::expr_malloc).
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
pub fn struct_init(ctx: &mut LowerCtx, name: &str, fields: &[FieldInit], span: Span) -> HirExpr {
    let Some(ty_id) = ctx.lookup_type_or_err(name, span) else {
        for f in fields {
            let _ = convert_expression(ctx, &f.value);
        }
        return ctx.make_error(span, HirType::Unit);
    };
    // Look each written name up in the recorded field layout so the
    // emitted HIR index always matches the struct's declaration
    // order (not the write order). Unknown field names emit E0016
    // and keep lowering so later diagnostics still surface.
    let layout = ctx.naming.sigs.field_layouts.get(&ty_id).cloned();
    let hir_fields = fields
        .iter()
        .map(|f| {
            let value = convert_expression(ctx, &f.value);
            let index = layout
                .as_ref()
                .and_then(|l| l.iter().position(|entry| entry.name == f.name))
                .map(|i| i as u32)
                .unwrap_or_else(|| {
                    ctx.err(SemanticError::field_not_found(name, &f.name, f.span));
                    // Keep a stable but out-of-bounds sentinel so
                    // downstream codegen trips loudly if the
                    // diagnostic is somehow suppressed. u32::MAX is
                    // enough: field_layouts entries are Vec-sized.
                    u32::MAX
                });
            HirFieldInit {
                index,
                value,
                span: f.span,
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
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i64) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    #[test]
    fn new_emits_heap_alloc() {
        let mut ctx = LowerCtx::new();
        let point_id = TypeId::new(0);
        ctx.naming
            .ids
            .types_by_name
            .insert("Point".into(), point_id);
        let e = new_expr(&mut ctx, "Point", &[int(1), int(2)], sp());
        let HirExprKind::HeapAlloc(alloc) = e.kind else {
            panic!("expected HeapAlloc node");
        };
        assert_eq!(alloc.ty, point_id);
        assert_eq!(alloc.args.len(), 2);
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn new_emits_error_for_unknown_type() {
        let mut ctx = LowerCtx::new();
        let e = new_expr(&mut ctx, "Ghost", &[int(1)], sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    #[test]
    fn malloc_wraps_elem_type_in_heap_owned() {
        let mut ctx = LowerCtx::new();
        let e = malloc(&mut ctx, &AxleType::I32, &int(10), sp());
        assert_eq!(e.ty, HirType::HeapOwned(Box::new(HirType::I32)));
        let HirExprKind::MallocArray(m) = e.kind else {
            panic!();
        };
        assert_eq!(m.elem, HirType::I32);
    }

    fn seed_point_layout(ctx: &mut LowerCtx) -> TypeId {
        let id = TypeId::new(0);
        ctx.naming.ids.types_by_name.insert("Point".into(), id);
        ctx.naming.sigs.field_layouts.insert(
            id,
            vec![
                crate::hir_builder::ctx::FieldLayoutEntry {
                    name: "x".into(),
                    ty: HirType::I32,
                    visibility: axle_ast::Visibility::Public,
                },
                crate::hir_builder::ctx::FieldLayoutEntry {
                    name: "y".into(),
                    ty: HirType::I32,
                    visibility: axle_ast::Visibility::Public,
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
            },
            FieldInit {
                name: "y".into(),
                value: int(2),
                span: sp(),
            },
        ];
        let e = struct_init(&mut ctx, "Point", &fields, sp());
        let HirExprKind::StructInit(s) = e.kind else {
            panic!("expected StructInit node");
        };
        assert_eq!(s.fields[0].index, 0);
        assert_eq!(s.fields[1].index, 1);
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
            },
            FieldInit {
                name: "x".into(),
                value: int(1),
                span: sp(),
            },
        ];
        let e = struct_init(&mut ctx, "Point", &fields, sp());
        let HirExprKind::StructInit(s) = e.kind else {
            panic!("expected StructInit node");
        };
        // First init writes field `y`, which the layout says is index 1.
        assert_eq!(s.fields[0].index, 1);
        assert_eq!(s.fields[1].index, 0);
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
        }];
        let _ = struct_init(&mut ctx, "Point", &fields, sp());
        assert_eq!(ctx.errors.len(), 1);
        assert!(ctx.errors[0].message.contains("`z`"));
    }

    #[test]
    fn struct_init_emits_error_for_unknown_type() {
        let mut ctx = LowerCtx::new();
        let fields = vec![FieldInit {
            name: "x".into(),
            value: int(1),
            span: sp(),
        }];
        let e = struct_init(&mut ctx, "Ghost", &fields, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    #[test]
    fn arena_allocate_carries_arena_id() {
        let mut ctx = LowerCtx::new();
        ctx.naming
            .ids
            .types_by_name
            .insert("Point".into(), TypeId::new(0));
        let e = arena_allocate(&mut ctx, "Point", &[int(1)], sp());
        assert!(matches!(e.kind, HirExprKind::ArenaAlloc { .. }));
        assert!(ctx.errors.is_empty());
    }

    #[test]
    fn arena_allocate_emits_error_for_unknown_type() {
        let mut ctx = LowerCtx::new();
        let e = arena_allocate(&mut ctx, "Ghost", &[], sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }
}
