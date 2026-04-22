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
//! 4. Lower the body block (this populates `ctx.current_locals` via
//!    `var_decl::check`).
//! 5. Drain `current_locals` onto the emitted `HirFunction`.
//!
//! The `FunctionId` is assigned by `HirProgram::push_function`; we
//! place a placeholder id in the struct until that happens.

use super::ctx::SemaCtx;
use super::function_builder::{resolve_throws, HirFunctionBuilder};
use super::scope::{Symbol, SymbolKind};
use super::types::resolve_type;
use axle_ast::declaration::{ConstructorDecl, FunctionDecl as AstFunctionDecl, Parameter};
use axle_ast::statement::Block as AstBlock;
use axle_common::Span;
use axle_hir::{naming, HirFunction, HirParameter, HirType, TypeId};

/// Bundles the class-specific inputs to `convert_method` so the
/// function stays under the 4-argument limit (C-15 / audit §17).
pub struct MethodCtx<'a> {
    pub class_name: &'a str,
    pub class_type_id: TypeId,
}

/// Lower one AST `Parameter` into a `HirParameter` and register
/// it in the current scope frame. Shared by `convert`,
/// `convert_method`, and `convert_constructor`.
pub(super) fn lower_param(ctx: &mut SemaCtx, p: &Parameter) -> HirParameter {
    let ty = resolve_type(ctx, &p.param_type, p.span);
    let id = ctx.alloc_param_id();
    // Duplicate parameter names in the same signature are rejected —
    // ported from the retired `pass1_declare` scope check (audit v5
    // Phase L). Emits one diagnostic per collision; later references
    // to the name resolve to the latest declaration so the rest of
    // the body still type-checks. Uses E0003 (duplicate declaration)
    // so param collisions share a code with other "same name twice"
    // errors.
    if ctx.scope.has_in_top_frame(&p.name) {
        ctx.err(crate::error::SemanticError::new(
            crate::error::ErrorCode::E0003,
            format!("Duplicate parameter name '{}'", p.name),
            p.span,
        ));
    }
    // A parameter is writable only when declared `mut<T>` — the
    // other ownership kinds (Borrowed / Owned / Shared) are
    // read-only from the callee's point of view.
    let mutability = match p.ownership {
        axle_ast::OwnershipKind::Mutable => axle_ast::Mutability::Mutable,
        _ => axle_ast::Mutability::Const,
    };
    ctx.scope.declare(
        p.name.clone(),
        Symbol {
            kind: SymbolKind::Param(id),
            ty: ty.clone(),
            mutability,
        },
    );
    HirParameter {
        id,
        name: p.name.clone(),
        ty,
        ownership: p.ownership.clone(),
        span: p.span,
    }
}

/// Build a `HirFunction` from an AST function declaration. The
/// caller is expected to install it on `ctx.program` via
/// `push_function` to get a real id.
pub fn convert(ctx: &mut SemaCtx, decl: &AstFunctionDecl, span: Span) -> HirFunction {
    let return_type = resolve_type(ctx, &decl.return_type, span);
    let throws = resolve_throws(ctx, &decl.throws, span);
    HirFunctionBuilder::new(ctx, decl.name.clone(), span)
        .with_params(&decl.params)
        .with_return_type(return_type)
        .with_throws(throws)
        .async_flag(decl.is_async)
        .native_flag(decl.is_native)
        .build(&decl.body)
}

/// Build a `HirFunction` for one `ClassMember::Method`. The
/// resulting function is named `{ClassName}.{methodName}` (audit
/// §5.1 — qualified HIR name so cross-module class methods don't
/// collide at LLVM-link time) and carries an implicit
/// `self : HeapOwned<ClassType>` as its first parameter, bound to
/// `ParamId(0)` so `HirExprKind::This` resolves to it via
/// `cg.params[&0]` on the codegen side.
///
/// For `native fn` methods the body is parsed but never emitted
/// (audit §14): the codegen treats it as an extern declaration
/// whose LLVM name matches the mangled FFI symbol set by the
/// post-sema `rewrite_native_names` pass in the stdlib build
/// script.
pub fn convert_method(
    ctx: &mut SemaCtx,
    mc: &MethodCtx<'_>,
    decl: &AstFunctionDecl,
    span: Span,
) -> HirFunction {
    let return_type = resolve_type(ctx, &decl.return_type, span);
    let throws = resolve_throws(ctx, &decl.throws, span);
    HirFunctionBuilder::new(
        ctx,
        naming::llvm_name(mc.class_name, &decl.name),
        span,
    )
    .with_self(mc.class_type_id, true)
    .with_params(&decl.params)
    .with_return_type(return_type)
    .with_throws(throws)
    .async_flag(decl.is_async)
    .native_flag(decl.is_native)
    .pin_class(mc.class_type_id)
    .build(&decl.body)
}

/// Lower a `ConstructorDecl` into a synthetic `HirFunction` named
/// `{Class}::__ctor`. Shape matches `convert_method`: a leading
/// `self : HeapOwned<ClassType>` bound to `Param(0)` so
/// `HirExprKind::This` resolves via `cg.params[&0]` in the
/// codegen, followed by the user-declared arguments. The body is
/// lowered with `ctx.current_class` pinned so `this.field` and
/// bare-name self-field references work inside the body.
///
/// Super-call arguments (if any) aren't yet represented in the
/// HIR signature — the legacy passes still enforce the super
/// contract; a future commit will surface them as an implicit
/// head statement.
pub fn convert_constructor(
    ctx: &mut SemaCtx,
    class_name: &str,
    decl: &ConstructorDecl,
    span: Span,
) -> HirFunction {
    // `preregister_ids` guarantees `class_name` is registered — every
    // `ClassDecl` that produces a constructor also calls `reg_type`
    // for the enclosing class. Audit v5 Phase P: previously the
    // `None` branch fell back to `TypeId::new(0)`, silently pointing
    // the ctor's `self` at whatever user type occupied slot 0. Now
    // we emit the diagnostic + synthesise a body-less stub with a
    // `HirType::Unit` self, so the `FunctionId` ordering from the
    // pre-pass is preserved but nothing downstream can mistake the
    // ctor for one that belongs to a real class.
    let Some(class_type_id) = ctx.lookup_type_or_err(class_name, span) else {
        return HirFunctionBuilder::new(ctx, naming::ctor_of(class_name), span)
            .with_return_type(HirType::Unit)
            .build(&decl.body);
    };
    HirFunctionBuilder::new(ctx, naming::ctor_of(class_name), span)
        .with_self(class_type_id, false)
        .with_params(&decl.params)
        .with_return_type(HirType::Unit)
        .pin_class(class_type_id)
        .build(&decl.body)
}

/// Lower a destructor `Block` into a synthetic `HirFunction` named
/// `{Class}::__dtor`. Destructors take no parameters.
pub fn convert_destructor(
    ctx: &mut SemaCtx,
    class_name: &str,
    body: &AstBlock,
    span: Span,
) -> HirFunction {
    HirFunctionBuilder::new(ctx, naming::dtor_of(class_name), span)
        .with_return_type(HirType::Unit)
        .build(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::{Mutability, Parameter, VariableDecl};
    use axle_ast::OwnershipKind;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::statement::{Block, Statement, StatementKind};
    use axle_ast::types::AxleType;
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
            generic_params: vec![],
        }
    }

    #[test]
    fn empty_function_i32_noop() {
        let mut ctx = SemaCtx::new();
        let f = decl("main", vec![], AxleType::I32, Block::empty(sp()));
        let hf = convert(&mut ctx, &f, sp());
        assert_eq!(hf.name, "main");
        assert_eq!(hf.return_type, HirType::I32);
        assert!(hf.params.is_empty());
        assert!(hf.body.stmts.is_empty());
        assert!(hf.locals.is_empty());
    }

    #[test]
    fn parameters_registered_in_scope_with_fresh_param_ids() {
        let mut ctx = SemaCtx::new();
        let params = vec![
            Parameter {
                name: "x".into(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::default(),
                span: sp(),
            },
            Parameter {
                name: "flag".into(),
                param_type: AxleType::Boolean,
                ownership: OwnershipKind::default(),
                span: sp(),
            },
        ];
        let f = decl("f", params, AxleType::Void, Block::empty(sp()));
        let hf = convert(&mut ctx, &f, sp());
        assert_eq!(hf.params.len(), 2);
        assert_eq!(hf.params[0].name, "x");
        assert_eq!(hf.params[0].ty, HirType::I32);
        assert_eq!(hf.params[1].ty, HirType::Bool);
        assert_eq!(hf.return_type, HirType::Unit);
    }

    #[test]
    fn body_locals_are_drained_onto_function() {
        let mut ctx = SemaCtx::new();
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
        let hf = convert(&mut ctx, &f, sp());
        assert_eq!(hf.locals.len(), 1);
        assert_eq!(hf.locals[0].name, "y");
        assert_eq!(hf.locals[0].ty, HirType::I32);
        // `current_locals` is drained.
        assert!(ctx.current_locals.is_empty());
    }

    #[test]
    fn fresh_scope_between_functions() {
        let mut ctx = SemaCtx::new();
        let f1 = decl(
            "a",
            vec![Parameter {
                name: "p".into(),
                param_type: AxleType::I32,
                ownership: OwnershipKind::default(),
                span: sp(),
            }],
            AxleType::Void,
            Block::empty(sp()),
        );
        convert(&mut ctx, &f1, sp());
        assert!(ctx.scope.lookup("p").is_some());
        let f2 = decl("b", vec![], AxleType::Void, Block::empty(sp()));
        convert(&mut ctx, &f2, sp());
        // After the second function, `p` from the first no longer
        // leaks.
        assert!(ctx.scope.lookup("p").is_none());
    }
}
