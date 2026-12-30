//! `recv.method(args)` lowering: tables, overloads, inheritance, statics.

use axle_hir_core::positions::TypeParamIndex;

use std::collections::HashMap;

use super::*;

#[test]
fn method_call_emits_error_when_receiver_has_no_method() {
    let mut ctx = LowerCtx::new();
    // Receiver is i32 — no method table → error.
    let e = method_call(
        &mut ctx,
        &int(1),
        CalledMethod {
            method: "inc",
            method_span: sp(),
            args: &[int(2)],
            span: sp(),
        },
    );
    assert!(matches!(e.kind, HirExprKind::Error));
    assert_eq!(ctx.errors.len(), 1);
}

/// A builtin-class method whose builtin carries a real return type
/// (`string_byte_len` → `i64`) must be typed by that return shape, not a
/// flat `Unit`. A `Unit`-typed value would corrupt every downstream
/// typecheck and hand codegen a void where an `i64` is expected.
#[test]
fn builtin_class_method_call_uses_real_return_type() {
    use axle_hir_core::ty::HirType;

    use axle_hir_exports::StdlibMetadata;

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
            generic_args: Vec::new(),
        },
        sp(),
        NodeId::new(0),
    );
    let arg = Expression::new(
        ExpressionKind::StringLiteral("x".into()),
        sp(),
        NodeId::new(0),
    );
    let e = function_call(&mut ctx, &callee, &[arg], &[], sp());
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
    use axle_hir_core::ids::{LocalId, ParamId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::{HirFunction, HirParameter, HirTypeDef};

    use crate::hir_builder::ctx::MethodEntry;
    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let recv_cls = TypeId::new(0); // C — the receiver class.
    let cls_a = TypeId::new(1);
    let cls_b = TypeId::new(2);

    fn empty_class(id: TypeId) -> (TypeId, axle_hir::program::HirTypeDef) {
        (
            id,
            HirTypeDef::Class {
                name: format!("T{id}"),
                base: None,
                traits: Vec::new(),
                fields: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: sp(),
                facts: Default::default(),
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
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            ..Default::default()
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
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            ..Default::default()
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
            body: HirBlock::empty(sp()),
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
    let mut table = HashMap::new();
    table.insert(
        "m".to_string(),
        vec![
            MethodEntry {
                visibility: Visibility::Public,
                declared_in: Default::default(),
                method: MethodId::new(0),
                function: FunctionId::new(0),
            },
            MethodEntry {
                visibility: Visibility::Public,
                declared_in: Default::default(),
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
            mutability: Mutability::Mutable,
        },
    );
    ctx.fn_ctx.scope.declare(
        "b".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(1)),
            ty: HirType::User(cls_b),
            mutability: Mutability::Mutable,
        },
    );
    let recv = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let arg = Expression::new(ExpressionKind::Identifier("b".into()), sp(), NodeId::new(0));
    let e = method_call(
        &mut ctx,
        &recv,
        CalledMethod {
            method: "m",
            method_span: sp(),
            args: &[arg],
            span: sp(),
        },
    );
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

/// A generic method inherited from a base must substitute the
/// *receiver's* `type_args`, not the defining base's. `Box<T>` declares
/// `get(self) -> T`; `IntBox extends Box` is the concrete `T = i32`
/// instantiation. `intBox.get()` resolves `get` on the base (defining
/// class) but its return type must come out as `i32` — driven by the
/// receiver instantiation's `type_args`, never the base's (which are
/// empty). Keying the substitution on the defining class instead silently
/// leaves the return type as `TypeParam(0)`.
#[test]
fn method_call_inherited_generic_method_substitutes_receiver_type_args() {
    use axle_hir_core::ids::{LocalId, ParamId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::{HirFunction, HirParameter, HirTypeDef};

    use crate::hir_builder::ctx::MethodEntry;
    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let base_id = TypeId::new(0); // Box<T> — declares `get`, no type_args.
    let derived_id = TypeId::new(1); // IntBox extends Box, type_args = [i32].

    fn self_param(cls: TypeId) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "self".into(),
            ty: HirType::User(cls),
            ownership: Default::default(),
            span: sp(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            ..Default::default()
        }
    }

    // `get(self: Box) -> TypeParam(0)` — the generic accessor declared on
    // the base. Its return type is the class type-parameter.
    let get_fn = HirFunction {
        id: FunctionId::new(0),
        name: "get".into(),
        kind: HirFunctionKind::Method {
            class: base_id,
            self_param: ParamId::new(0),
        },
        params: vec![self_param(base_id)],
        return_type: HirType::TypeParam(TypeParamIndex::new(0)),
        body: HirBlock::empty(sp()),
        ..Default::default()
    };

    let base_def = (
        base_id,
        HirTypeDef::Class {
            name: "Box".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: vec![FunctionId::new(0)],
            type_params: vec!["T".into()],
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        },
    );
    let derived_def = (
        derived_id,
        HirTypeDef::Class {
            name: "IntBox".into(),
            base: Some(base_id),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            // The concrete instantiation: T = i32. This is what the
            // substitution must read, not the base's empty `type_args`.
            type_args: vec![HirType::I32],
            template_id: Some(base_id),
            span: sp(),
            facts: Default::default(),
        },
    );

    let mut ctx = LowerCtx::new();
    ctx.program.types = vec![base_def, derived_def];
    ctx.program.functions = vec![get_fn];
    let mut table = HashMap::new();
    table.insert(
        "get".to_string(),
        vec![MethodEntry {
            visibility: Visibility::Public,
            declared_in: Default::default(),
            method: MethodId::new(0),
            function: FunctionId::new(0),
        }],
    );
    // The method table is keyed on the *defining* class (Box). Resolution
    // walks the receiver's base chain to find it there.
    ctx.naming.sigs.method_tables.insert(base_id, table);

    // Receiver `b : IntBox` — the concrete instantiation.
    ctx.fn_ctx.scope.declare(
        "b".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::User(derived_id),
            mutability: Mutability::Mutable,
        },
    );
    let recv = Expression::new(ExpressionKind::Identifier("b".into()), sp(), NodeId::new(0));
    let e = method_call(
        &mut ctx,
        &recv,
        CalledMethod {
            method: "get",
            method_span: sp(),
            args: &[],
            span: sp(),
        },
    );
    let HirExprKind::Call(c) = &e.kind else {
        panic!("expected Call node, got {:?}", e.kind);
    };
    // Dispatch target stays the defining class (Box).
    assert!(
        matches!(c.target, HirCallTarget::Method { class, .. } if class == base_id),
        "dispatch target must be the defining class"
    );
    // The return type must be substituted to the receiver's `T = i32`,
    // never left as the raw `TypeParam(0)`.
    assert_eq!(
        e.ty,
        HirType::I32,
        "inherited generic method must substitute the receiver's type_args: {:?}",
        ctx.errors
    );
}

/// CONV-012: a `static fn` resolved on a value receiver must NOT receive
/// a synthesised `self` — the Call's args are exactly the user args. A
/// receiver prepended on the static path is one argument too many → an
/// ABI / signature mismatch downstream.
#[test]
fn method_call_static_method_injects_no_receiver() {
    use axle_hir_core::ids::{LocalId, ParamId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::{HirFunction, HirParameter, HirTypeDef};

    use crate::hir_builder::ctx::MethodEntry;
    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let cls = TypeId::new(0);

    let class_def = (
        cls,
        HirTypeDef::Class {
            name: "Counters".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: vec![FunctionId::new(0)],
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        },
    );

    // `static fn make(x: i32) -> i32` — no `self` parameter.
    let make_fn = HirFunction {
        id: FunctionId::new(0),
        name: "make".into(),
        kind: HirFunctionKind::StaticMethod { class: cls },
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "x".into(),
            ty: HirType::I32,
            ownership: Default::default(),
            span: sp(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            ..Default::default()
        }],
        return_type: HirType::I32,
        body: HirBlock::empty(sp()),
        ..Default::default()
    };

    let mut ctx = LowerCtx::new();
    ctx.program.types = vec![class_def];
    ctx.program.functions = vec![make_fn];
    let mut table = HashMap::new();
    table.insert(
        "make".to_string(),
        vec![MethodEntry {
            visibility: Visibility::Public,
            declared_in: Default::default(),
            method: MethodId::new(0),
            function: FunctionId::new(0),
        }],
    );
    ctx.naming.sigs.method_tables.insert(cls, table);

    // Receiver `c : Counters` reaching a `static fn` via `c.make(7)`.
    ctx.fn_ctx.scope.declare(
        "c".into(),
        Symbol {
            kind: SymbolKind::Local(LocalId::new(0)),
            ty: HirType::User(cls),
            mutability: Mutability::Mutable,
        },
    );
    let recv = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let e = method_call(
        &mut ctx,
        &recv,
        CalledMethod {
            method: "make",
            method_span: sp(),
            args: &[int(7)],
            span: sp(),
        },
    );
    let HirExprKind::Call(c) = &e.kind else {
        panic!("expected Call node, got {:?}", e.kind);
    };
    // Exactly the user args — no synthesised receiver prepended.
    assert_eq!(
        c.args.len(),
        1,
        "static method must not receive a synthetic self: {:?}",
        ctx.errors
    );
}

/// `ctx` with a local `x : own <payload>` in scope — the operand `share`
/// consumes.

#[test]
fn method_call_resolves_class_and_method_from_tables() {
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::ty::HirType;

    use crate::hir_builder::ctx::MethodEntry;
    use crate::hir_builder::scope::{Symbol, SymbolKind};

    let mut ctx = LowerCtx::new();
    let counter_id = TypeId::new(5);
    let mut table = HashMap::new();
    table.insert(
        "inc".to_string(),
        vec![MethodEntry {
            visibility: Visibility::Public,
            declared_in: Default::default(),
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
            mutability: Mutability::Mutable,
        },
    );
    let recv = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
    let e = method_call(
        &mut ctx,
        &recv,
        CalledMethod {
            method: "inc",
            method_span: sp(),
            args: &[],
            span: sp(),
        },
    );
    let HirExprKind::Call(c) = e.kind else {
        panic!();
    };
    let HirCallTarget::Method { class, method } = c.target else {
        panic!("expected Method target");
    };
    assert_eq!(class, counter_id);
    assert_eq!(method, MethodId::new(1));
}
