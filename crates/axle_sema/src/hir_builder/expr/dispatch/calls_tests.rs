//! Unit tests for function and method call lowering.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::*;
use axle_ast::{Expression, ExpressionKind, NodeId};
use axle_diagnostics::Span;
use axle_hir::{FunctionId, HirCallTarget, HirExprKind, MethodId, TypeId};

fn sp() -> Span {
    Span::new(0, 1)
}

fn int(v: i64) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

#[test]
fn function_call_with_two_args_resolves_known_function() {
    let mut ctx = LowerCtx::new();
    // Pre-register "f" so the callee resolves.
    ctx.naming
        .ids
        .insert_function("f".into(), axle_hir::FunctionId::new(0));
    let callee = Expression::new(ExpressionKind::Identifier("f".into()), sp(), NodeId::new(0));
    let e = function_call(&mut ctx, &callee, &[int(1), int(2)], sp());
    let HirExprKind::Call(c) = e.kind else {
        panic!("expected Call node");
    };
    assert!(matches!(c.target, HirCallTarget::Function(id) if id.0 == 0));
    assert_eq!(c.args.len(), 2);
    assert!(ctx.errors.is_empty(), "no errors for a known function");
}

#[test]
fn function_call_emits_error_for_unknown_function() {
    let mut ctx = LowerCtx::new();
    let callee = Expression::new(
        ExpressionKind::Identifier("ghost".into()),
        sp(),
        NodeId::new(0),
    );
    let e = function_call(&mut ctx, &callee, &[int(1)], sp());
    assert!(
        matches!(e.kind, HirExprKind::Error),
        "must return error node"
    );
    assert_eq!(ctx.errors.len(), 1, "one error emitted");
}

#[test]
fn function_call_emits_error_for_non_identifier_callee() {
    let mut ctx = LowerCtx::new();
    // An integer literal is not a callable expression.
    let e = function_call(&mut ctx, &int(1), &[], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

#[test]
fn method_call_emits_error_when_receiver_has_no_method() {
    let mut ctx = LowerCtx::new();
    // Receiver is i32 — no method table → error.
    let e = method_call(&mut ctx, &int(1), "inc", sp(), &[int(2)], sp());
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

/// A builtin-class method whose builtin carries a real return type
/// (`string_byte_len` → `i64`) must be typed by that return shape, not a
/// flat `Unit`. A `Unit`-typed value would corrupt every downstream
/// typecheck and hand codegen a void where an `i64` is expected.
#[test]
fn builtin_class_method_call_uses_real_return_type() {
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirType;

    let mut meta = StdlibMetadata::empty();
    // Register a builtin class named `Bytes` (the value maps to its
    // module qualifier; only key presence matters for dispatch).
    meta.prelude
        .builtin_classes
        .insert("Bytes".into(), "std/text".into());
    let mut ctx = LowerCtx::with_stdlib_metadata(meta);

    // `Bytes::string_byte_len("x")` — static access via `::`; the builtin
    // returns i64.
    let namespace = Expression::new(
        ExpressionKind::Identifier("Bytes".into()),
        sp(),
        NodeId::new(0),
    );
    let callee = Expression::new(
        ExpressionKind::ScopedPath {
            namespace: Box::new(namespace),
            name: "string_byte_len".into(),
        },
        sp(),
        NodeId::new(0),
    );
    let arg = Expression::new(
        ExpressionKind::StringLiteral("x".into()),
        sp(),
        NodeId::new(0),
    );
    let e = function_call(&mut ctx, &callee, &[arg], sp());
    let HirExprKind::Call(c) = &e.kind else {
        panic!("expected Call node, got {:?}", e.kind);
    };
    assert!(
        matches!(c.target, HirCallTarget::Builtin(_)),
        "expected Builtin target"
    );
    assert_eq!(e.ty, HirType::I64, "builtin return type must propagate");
}

/// Two overloads of `m` whose single parameter is an *unrelated*
/// user class must not be conflated: `c.m(b)` where `b : B` resolves
/// to the `m(B)` overload, never the first-declared `m(A)`. The old
/// `(User, User) => true` slack picked `m(A)` and handed codegen a
/// `B` where an `A` was expected — a silent miscompile.
#[test]
fn method_call_picks_overload_by_unrelated_class_arg() {
    use crate::hir_builder::ctx::MethodEntry;
    use crate::hir_builder::scope::{Symbol, SymbolKind};
    use axle_hir::{
        HirFunction, HirFunctionKind, HirParameter, HirType, HirTypeDef, LocalId, ParamId,
    };

    let recv_cls = TypeId::new(0); // C — the receiver class.
    let cls_a = TypeId::new(1);
    let cls_b = TypeId::new(2);

    fn empty_class(id: TypeId) -> (TypeId, axle_hir::HirTypeDef) {
        (
            id,
            HirTypeDef::Class {
                name: format!("T{}", id.0),
                is_abstract: false,
                base: None,
                interfaces: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: sp(),
            },
        )
    }

    fn self_param(cls: TypeId) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "self".into(),
            ty: HirType::User(cls),
            ownership: Default::default(),
            span: sp(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
        }
    }

    fn arg_param(id: u32, cls: TypeId) -> HirParameter {
        HirParameter {
            id: ParamId::new(id),
            name: "x".into(),
            ty: HirType::User(cls),
            ownership: Default::default(),
            span: sp(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
        }
    }

    fn method_fn(id: u32, recv_cls: TypeId, param_cls: TypeId) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: "m".into(),
            kind: HirFunctionKind::Method {
                class: recv_cls,
                self_param: ParamId::new(0),
            },
            params: vec![self_param(recv_cls), arg_param(1, param_cls)],
            return_type: HirType::I32,
            body: axle_hir::HirBlock::empty(sp()),
            ..Default::default()
        }
    }

    let mut ctx = LowerCtx::new();
    ctx.program.types = vec![
        empty_class(recv_cls),
        empty_class(cls_a),
        empty_class(cls_b),
    ];
    // fn 0 = m(self: C, A); fn 1 = m(self: C, B).
    ctx.program.functions = vec![method_fn(0, recv_cls, cls_a), method_fn(1, recv_cls, cls_b)];
    let mut table = std::collections::HashMap::new();
    table.insert(
        "m".to_string(),
        vec![
            MethodEntry {
                method: MethodId::new(0),
                function: FunctionId::new(0),
            },
            MethodEntry {
                method: MethodId::new(1),
                function: FunctionId::new(1),
            },
        ],
    );
    ctx.naming.sigs.method_tables.insert(recv_cls, table);

    // Receiver `c : C` and argument `b : B`.
    ctx.fn_ctx.scope.declare(
        "c".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::User(recv_cls),
            mutability: axle_ast::Mutability::Mutable,
        },
    );
    ctx.fn_ctx.scope.declare(
        "b".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(1)),
            ty: HirType::User(cls_b),
            mutability: axle_ast::Mutability::Mutable,
        },
    );
    let recv = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let arg = Expression::new(ExpressionKind::Identifier("b".into()), sp(), NodeId::new(0));
    let e = method_call(&mut ctx, &recv, "m", sp(), &[arg], sp());
    let HirExprKind::Call(c) = e.kind else {
        panic!("expected Call node");
    };
    let HirCallTarget::Method { method, .. } = c.target else {
        panic!("expected Method target");
    };
    // Must select the B-typed overload (MethodId 1), not the first (A).
    assert_eq!(method, MethodId::new(1), "{:?}", ctx.errors);
    assert!(
        ctx.errors.is_empty(),
        "no diagnostic for a matching call: {:?}",
        ctx.errors
    );
}

#[test]
fn method_call_resolves_class_and_method_from_tables() {
    use crate::hir_builder::ctx::MethodEntry;
    use crate::hir_builder::scope::{Symbol, SymbolKind};
    use axle_hir::{HirType, LocalId};
    let mut ctx = LowerCtx::new();
    let counter_id = TypeId::new(5);
    let mut table = std::collections::HashMap::new();
    table.insert(
        "inc".to_string(),
        vec![MethodEntry {
            method: MethodId::new(1),
            function: FunctionId::new(9),
        }],
    );
    ctx.naming.sigs.method_tables.insert(counter_id, table);
    // Receiver `c: Counter`.
    ctx.fn_ctx.scope.declare(
        "c".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::User(counter_id),
            mutability: axle_ast::Mutability::Mutable,
        },
    );
    let recv = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let e = method_call(&mut ctx, &recv, "inc", sp(), &[], sp());
    let HirExprKind::Call(c) = e.kind else {
        panic!();
    };
    let HirCallTarget::Method { class, method } = c.target else {
        panic!("expected Method target");
    };
    assert_eq!(class, counter_id);
    assert_eq!(method, MethodId::new(1));
}
