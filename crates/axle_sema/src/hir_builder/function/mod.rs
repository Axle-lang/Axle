//! AST `FunctionDecl` → `HirFunction`.
//!
//! Per-function conversion procedure:
//!
//! 1. Reset the scope env and the `current_locals` buffer — each
//!    function starts with a fresh namespace and empty locals list.
//! 2. Lower each parameter: resolve its type, mint a `ParamId`,
//!    register the binding in the top scope frame, collect the
//!    resulting `HirParameter`.
//! 3. Resolve the return type and `throws` list.
//! 4. Lower the body block (this populates `ctx.fn_ctx.current_locals` via
//!    `var_decl::check`).
//! 5. Drain `current_locals` onto the emitted `HirFunction`.
//!
//! Module layout:
//!
//! - [`builder`] — `HirFunctionBuilder` shared chain that the four
//!   `convert_*` entry points construct then run.
//! - [`lower_param`] — single-`Parameter` lowering helper.
//!
//! The `FunctionId` is assigned by `HirProgram::push_function`; the
//! builder places a placeholder id in the struct until that happens.

pub(super) mod builder;
pub(super) mod lower_param;

use super::ctx::LowerCtx;
use super::types::resolve_type;
use axle_ast::declaration::{
    Annotation, AnnotationArg, ConstructorDecl, FunctionDecl as AstFunctionDecl,
};
use axle_ast::expression::ExpressionKind;
use axle_ast::statement::Block as AstBlock;
use axle_diagnostics::Span;
use axle_hir::{naming, HirFunction, HirType, TypeId};
use builder::{resolve_throws, HirFunctionBuilder, KindTemplate};

/// Look up a `@link_name("symbol")` annotation on a declaration's
/// attribute list and return the literal symbol. Returns `None` when
/// the annotation is absent, malformed (no args, non-string arg, or
/// named-arg form), or when the symbol string is empty.
///
/// Used by `convert` to thread the override into `HirFunctionBuilder`
/// so a `native fn` carrying `@link_name("malloc")` emits a direct
/// `declare ptr @malloc(i64)` instead of the standard
/// `__axle_stdlib_*` mangling.
pub(crate) fn extract_link_name(annotations: &[Annotation]) -> Option<String> {
    for a in annotations {
        if a.name != "link_name" {
            continue;
        }
        let Some(AnnotationArg::Positional(expr)) = a.args.first() else {
            return None;
        };
        if let ExpressionKind::StringLiteral(s) = &expr.kind {
            if !s.is_empty() {
                return Some(s.clone());
            }
        }
        return None;
    }
    None
}

/// Bundles the class-specific inputs to `convert_method` so the
/// function stays under the 4-argument limit.
pub(crate) struct MethodCtx<'a> {
    pub class_name: &'a str,
    pub class_type_id: TypeId,
}

/// Build a `HirFunction` from an AST function declaration. The
/// caller is expected to install it on `ctx.program` via
/// `push_function` to get a real id.
pub(crate) fn convert(
    ctx: &mut LowerCtx,
    decl: &AstFunctionDecl,
    annotations: &[Annotation],
    span: Span,
) -> HirFunction {
    let return_type = resolve_type(ctx, &decl.return_type, span);
    let throws = resolve_throws(ctx, &decl.throws, span);
    let link_name = extract_link_name(annotations);
    HirFunctionBuilder::new(ctx, decl.name.clone(), span)
        .with_params(&decl.params)
        .with_return_type(return_type)
        .with_throws(throws)
        .async_flag(decl.is_async)
        .native_flag(decl.is_native)
        .inline_flag(decl.is_inline)
        .with_link_name(link_name)
        .build(&decl.body)
}

/// Build a `HirFunction` for one `ClassMember::Method`. The
/// resulting function is named `{ClassName}.{methodName}` so
/// cross-module class methods don't collide at LLVM-link time,
/// and carries an implicit `self : HeapOwned<ClassType>` as its
/// first parameter, bound to `ParamId(0)` so `HirExprKind::This`
/// resolves to it via `cg.params[&0]` on the codegen side.
///
/// For `native fn` methods the body is parsed but never emitted:
/// codegen treats it as an extern declaration whose LLVM name
/// matches the mangled FFI symbol set by the post-sema
/// `rewrite_native_names` pass in the stdlib build script.
pub(crate) fn convert_method(
    ctx: &mut LowerCtx,
    mc: &MethodCtx<'_>,
    decl: &AstFunctionDecl,
    span: Span,
) -> HirFunction {
    let return_type = resolve_type(ctx, &decl.return_type, span);
    let throws = resolve_throws(ctx, &decl.throws, span);
    let mut builder =
        HirFunctionBuilder::new(ctx, naming::llvm_name(mc.class_name, &decl.name), span)
            .with_params(&decl.params)
            .with_return_type(return_type)
            .with_throws(throws)
            .async_flag(decl.is_async)
            .native_flag(decl.is_native)
            .inline_flag(decl.is_inline)
            .abstract_flag(decl.is_abstract)
            .pin_class(mc.class_type_id);
    // `static fn` declared inside a class body: no implicit `self`,
    // no `with_self` injection. Call-site dispatch in
    // `expr::dispatch::calls::method::static_method_call` skips the
    // receiver synthesis so the IR call passes exactly the user
    // args. Instance methods keep their leading `self` param.
    builder = if decl.is_static {
        builder.with_kind(KindTemplate::StaticMethod(mc.class_type_id))
    } else {
        builder
            .with_self(mc.class_type_id, true)
            .with_kind(KindTemplate::Method(mc.class_type_id))
    };
    builder.build(&decl.body)
}

/// Lower a `ConstructorDecl` into a synthetic `HirFunction` named
/// `{Class}::__ctor`. Shape matches `convert_method`: a leading
/// `self : HeapOwned<ClassType>` bound to `Param(0)` so
/// `HirExprKind::This` resolves via `cg.params[&0]` in the
/// codegen, followed by the user-declared arguments. The body is
/// lowered with `ctx.fn_ctx.current_class` pinned so `this.field` and
/// bare-name self-field references work inside the body.
///
/// Super-call arguments are lowered as `HirStmtKind::SuperCall`
/// statements inside the body (see `stmt::misc::super_call`); they
/// do not appear in the function signature.
pub(crate) fn convert_constructor(
    ctx: &mut LowerCtx,
    class_name: &str,
    decl: &ConstructorDecl,
    span: Span,
) -> HirFunction {
    // `preregister_ids` guarantees `class_name` is registered — every
    // `ClassDecl` that produces a constructor also calls `reg_type`
    // for the enclosing class. On a miss we emit the diagnostic and
    // synthesise a body-less stub with a `HirType::Unit` self, so the
    // `FunctionId` ordering from the pre-pass is preserved but nothing
    // downstream can mistake the ctor for one that belongs to a real
    // class.
    let Some(class_type_id) = ctx.lookup_type_or_err(class_name, span) else {
        return HirFunctionBuilder::new(ctx, naming::ctor_of(class_name), span)
            .with_return_type(HirType::Unit)
            .build(&decl.body);
    };
    let throws = resolve_throws(ctx, &decl.throws, span);
    HirFunctionBuilder::new(ctx, naming::ctor_of(class_name), span)
        .with_self(class_type_id, true)
        .with_params(&decl.params)
        .with_return_type(HirType::Unit)
        .with_throws(throws)
        .pin_class(class_type_id)
        .with_kind(KindTemplate::Constructor(class_type_id))
        .build(&decl.body)
}

/// Lower a destructor `Block` into a synthetic `HirFunction` named
/// `{Class}::__dtor`. Destructors take no user parameters but receive
/// an implicit `self : HeapOwned<User(class)>` so the body can read /
/// write `this.field` like a method. The class is also `pin`ned on
/// the lowering ctx so bare-name field references resolve, and the
/// `KindTemplate::Destructor(class)` branch routes through to
/// `HirFunctionKind::Destructor { class, self_param }` — codegen
/// reads `f.kind.class()` / `f.kind.self_param()` to recognise the
/// destructor without re-parsing the function name.
pub(crate) fn convert_destructor(
    ctx: &mut LowerCtx,
    class_name: &str,
    body: &AstBlock,
    span: Span,
) -> HirFunction {
    let class_type_id = match ctx.lookup_type_or_err(class_name, span) {
        Some(id) => id,
        // Sema couldn't resolve the class — emit a Free destructor so
        // the rest of the build chain stays consistent. The error
        // diagnostic was already pushed by `lookup_type_or_err`.
        None => {
            return HirFunctionBuilder::new(ctx, naming::dtor_of(class_name), span)
                .with_return_type(HirType::Unit)
                .build(body);
        }
    };
    HirFunctionBuilder::new(ctx, naming::dtor_of(class_name), span)
        .with_self(class_type_id, true)
        .with_return_type(HirType::Unit)
        .pin_class(class_type_id)
        .with_kind(KindTemplate::Destructor(class_type_id))
        .build(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{Mutability, Parameter, VariableDecl};
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::{Block, Statement, StatementKind};
    use axle_ast::types::AxleType;
    use axle_ast::OwnershipKind;
    use axle_common::NodeId;
    use axle_hir::HirType;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn decl(
        name: &str,
        params: Vec<Parameter>,
        return_type: AxleType,
        body: Block,
    ) -> AstFunctionDecl {
        AstFunctionDecl {
            name: name.into(),
            params,
            return_type,
            body,
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            is_native: false,
            is_inline: false,
            is_static: false,
            is_abstract: false,
            generic_params: vec![],
        }
    }

    #[test]
    fn empty_function_i32_noop() {
        let mut ctx = LowerCtx::new();
        let f = decl("main", vec![], AxleType::I32, Block::empty(sp()));
        let hf = convert(&mut ctx, &f, &[], sp());
        assert_eq!(hf.name, "main");
        assert_eq!(hf.return_type, HirType::I32);
        assert!(hf.params.is_empty());
        assert!(hf.body.stmts.is_empty());
        assert!(hf.locals.is_empty());
    }

    #[test]
    fn parameters_registered_in_scope_with_fresh_param_ids() {
        let mut ctx = LowerCtx::new();
        let params = vec![
            Parameter {
                name: "x".into(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::default(),
                span: sp(),
                noalias: false,
            },
            Parameter {
                name: "flag".into(),
                param_type: AxleType::Boolean,
                ownership: OwnershipKind::default(),
                span: sp(),
                noalias: false,
            },
        ];
        let f = decl("f", params, AxleType::Void, Block::empty(sp()));
        let hf = convert(&mut ctx, &f, &[], sp());
        assert_eq!(hf.params.len(), 2);
        assert_eq!(hf.params[0].name, "x");
        assert_eq!(hf.params[0].ty, HirType::I32);
        assert_eq!(hf.params[1].ty, HirType::Bool);
        assert_eq!(hf.return_type, HirType::Unit);
    }

    #[test]
    fn body_locals_are_drained_onto_function() {
        let mut ctx = LowerCtx::new();
        let var = VariableDecl {
            name: "y".into(),
            var_type: Some(AxleType::I32),
            initializer: Some(Expression::new(
                ExpressionKind::IntLiteral(1),
                sp(),
                NodeId::new(0),
            )),
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: sp(),
        };
        let body = Block::new(
            vec![Statement::new(
                StatementKind::VariableDecl(var),
                sp(),
                NodeId::new(0),
            )],
            sp(),
        );
        let f = decl("with_local", vec![], AxleType::Void, body);
        let hf = convert(&mut ctx, &f, &[], sp());
        assert_eq!(hf.locals.len(), 1);
        assert_eq!(hf.locals[0].name, "y");
        assert_eq!(hf.locals[0].ty, HirType::I32);
        // `current_locals` is drained.
        assert!(ctx.fn_ctx.current_locals.is_empty());
    }

    #[test]
    fn fresh_scope_between_functions() {
        let mut ctx = LowerCtx::new();
        let f1 = decl(
            "a",
            vec![Parameter {
                name: "p".into(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::default(),
                span: sp(),
                noalias: false,
            }],
            AxleType::Void,
            Block::empty(sp()),
        );
        convert(&mut ctx, &f1, &[], sp());
        assert!(ctx.fn_ctx.scope.lookup("p").is_some());
        let f2 = decl("b", vec![], AxleType::Void, Block::empty(sp()));
        convert(&mut ctx, &f2, &[], sp());
        // After the second function, `p` from the first no longer
        // leaks.
        assert!(ctx.fn_ctx.scope.lookup("p").is_none());
    }
}
