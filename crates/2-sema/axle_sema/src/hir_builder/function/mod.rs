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
mod declared;
mod field_defaults;
pub(crate) use field_defaults::{needs_synthetic_constructor, synthetic_constructor};
mod fp_mode;
pub(super) mod lower_param;
mod receiver;
mod throws;
mod trait_methods;
mod upsert_role;

pub(crate) use trait_methods::{
    convert_default_method, convert_default_method_value, convert_impl_self_method,
};

use builder::{HirFunctionBuilder, KindTemplate};
use throws::resolve_throws;

use axle_ast::declaration::{
    Annotation, AnnotationArg, ConstructorDecl, FunctionDecl as AstFunctionDecl,
};
use axle_ast::expression::ExpressionKind;
use axle_ast::statement::Block as AstBlock;
use axle_diagnostics::Span;
use axle_hir::{naming, HirFunction, HirType, TypeId};

use super::ctx::LowerCtx;
use super::types::resolve_type;
use crate::error::SemanticError;

/// Outcome of scanning a declaration's attributes for a
/// `@link_name(...)` annotation.
pub(crate) enum LinkName {
    /// No `@link_name` annotation present — use the standard mangling.
    Absent,
    /// A well-formed `@link_name("symbol")` with a non-empty literal.
    Resolved(String),
    /// A `@link_name` annotation that is present but malformed (no
    /// argument, a named-argument form, a non-string argument, or an
    /// empty string). The caller emits a diagnostic rather than
    /// silently falling back to mangling.
    Malformed,
}

/// Look up a `@link_name("symbol")` annotation on a declaration's
/// attribute list. Distinguishes *absent* from *present-but-malformed*
/// so the caller can reject the latter instead of silently mangling.
///
/// Used by `convert` to thread the override into `HirFunctionBuilder`
/// so an `extern "C" fn` carrying `@link_name("malloc")` emits a direct
/// `declare ptr @malloc(i64)` instead of the standard
/// `__axle_stdlib_*` mangling.
pub(crate) fn extract_link_name(annotations: &[Annotation]) -> LinkName {
    for a in annotations {
        if a.name != "link_name" {
            continue;
        }
        let Some(AnnotationArg::Positional(expr)) = a.args.first() else {
            return LinkName::Malformed;
        };
        return match &expr.kind {
            ExpressionKind::StringLiteral(s) if !s.is_empty() => LinkName::Resolved(s.clone()),
            _ => LinkName::Malformed,
        };
    }
    LinkName::Absent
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
    // A generic free function (`fn id<T>(…)`) binds its type parameters in a
    // scope so `T` in the signature/body resolves to `HirType::TypeParam`
    // instead of E0014 — the same mechanism a generic class uses for its body.
    let type_params: Vec<String> = decl.generic_params.iter().map(|p| p.name.clone()).collect();
    ctx.with_type_param_scope(&type_params, |ctx| {
        let return_type = resolve_type(ctx, &decl.return_type, span);
        let throws = resolve_throws(ctx, &decl.throws, span);
        // A present-but-malformed `@link_name` is rejected rather than
        // silently mangled — the user asked for a specific symbol, so an
        // undefined-symbol link error (or a wrong binding) must not pass
        // unreported.
        let link_name = match extract_link_name(annotations) {
            LinkName::Resolved(s) => Some(s),
            LinkName::Absent => None,
            LinkName::Malformed => {
                ctx.err(SemanticError::malformed_link_name(span));
                None
            }
        };
        let declared = declared::resolve(ctx, annotations, span);
        HirFunctionBuilder::new(ctx, decl.name.clone(), span)
            .with_params(&decl.params)
            .with_return_type(return_type)
            .with_throws(throws)
            .async_flag(decl.is_async)
            .native_flag(matches!(
                decl.extern_link,
                Some(axle_ast::ExternLink::Import(_))
            ))
            .c_export_flag(
                decl.extern_link
                    .is_some_and(axle_ast::ExternLink::is_export),
            )
            .inline_flag(decl.is_inline)
            .with_link_name(link_name)
            .declared(declared)
            .with_type_params(type_params.clone())
            .build(&decl.body)
    })
}

/// Build a `HirFunction` for one `ClassMember::Method`. The resulting
/// function is named `{ClassName}.{methodName}` so cross-module class
/// methods don't collide at LLVM-link time.
///
/// A method is an **instance method** iff it declares a leading `self` /
/// `mut self` / `own self` receiver (encoded by the parser as a
/// `self`-named, `AxleType::Inferred` param carrying the declared
/// `OwnershipKind`). The receiver is stripped from the user params and
/// re-injected as an implicit `self : HeapOwned<ClassType>` bound to
/// `ParamId(0)` — carrying the declared ownership so the receiver
/// const-correctness check (`self` read-only, `mut self` writable) can
/// read it. A method with **no** `self` receiver (or an explicit
/// `static fn`) is an **associated function**: no receiver, dispatched
/// through the class (`Class::assoc(...)`).
///
/// For `extern "C" fn` methods the body is parsed but never emitted:
/// codegen treats it as an extern declaration whose LLVM name matches
/// the mangled FFI symbol set by the post-sema `rewrite_native_names`
/// pass in the stdlib build script.
pub(crate) fn convert_method(
    ctx: &mut LowerCtx,
    mc: &MethodCtx<'_>,
    decl: &AstFunctionDecl,
    span: Span,
) -> HirFunction {
    let is_instance = decl.is_instance_method();
    // Strip the receiver from the user-visible params: an instance
    // method's real arguments start after `self`.
    let user_params: &[axle_ast::declaration::Parameter] = if is_instance {
        &decl.params[1..]
    } else {
        &decl.params
    };
    let self_ownership = if is_instance {
        decl.params[0].ownership
    } else {
        axle_ast::OwnershipKind::Borrowed
    };
    let return_type = resolve_type(ctx, &decl.return_type, span);
    let throws = resolve_throws(ctx, &decl.throws, span);
    let declared = declared::resolve(ctx, &decl.annotations, span);
    let builder = HirFunctionBuilder::new(ctx, naming::llvm_name(mc.class_name, &decl.name), span)
        .with_params(user_params)
        .with_return_type(return_type)
        .with_throws(throws)
        .async_flag(decl.is_async)
        .native_flag(matches!(
            decl.extern_link,
            Some(axle_ast::ExternLink::Import(_))
        ))
        .c_export_flag(
            decl.extern_link
                .is_some_and(axle_ast::ExternLink::is_export),
        )
        .inline_flag(decl.is_inline)
        .declared(declared)
        .pin_class(mc.class_type_id);
    let builder = if is_instance {
        builder
            .with_self(mc.class_type_id, true, self_ownership)
            .with_kind(KindTemplate::Method(mc.class_type_id))
    } else {
        builder.with_kind(KindTemplate::StaticMethod(mc.class_type_id))
    };
    builder.build(&decl.body)
}

/// Lower one inherent struct method into a `HirFunction`.
///
/// A struct is a value type dispatched statically. An **instance** method
/// (whose first source parameter is the `self` / `mut self` / `own self`
/// receiver, encoded by the parser as a leading `self`-named,
/// `AxleType::Inferred`-typed parameter) receives an implicit pointer
/// `self : HeapOwned<User(struct)>` bound to `Param(0)` — like a class
/// method, so `self` and `self.field` resolve — but the pointer addresses
/// the caller's stack storage (the call site prepends `&receiver`), which
/// is what makes a `mut self` write visible to the caller. An **associated**
/// function (no `self` receiver) is a `StaticMethod`: no implicit receiver,
/// dispatched via `StructName::assoc(...)`.
///
/// The receiver crosses the ABI as a `Borrowed` pointer regardless of the
/// declared `self` / `mut self` / `own self` form: the pointer addresses
/// the caller's storage, so a `mut self` write is already visible through
/// it (the call site passes `&receiver`), and `Borrowed` keeps the callee
/// from dropping a receiver it does not own — matching the class-method
/// receiver exactly.
pub(crate) fn convert_struct_method(
    ctx: &mut LowerCtx,
    mc: &MethodCtx<'_>,
    decl: &AstFunctionDecl,
    span: Span,
) -> HirFunction {
    // An explicit `static fn` is an associated function even when the source
    // spells a `self` receiver: the `!decl.is_static` gate matches the class
    // lowering exactly, so a `static fn foo(self)` never lowers differently
    // across class / struct / enum (no divergent bogus receiver injection).
    let is_instance = decl.is_instance_method();
    // The receiver is stripped from the user-visible parameter list: an
    // instance method's real arguments start after `self`.
    let user_params: &[axle_ast::declaration::Parameter] = if is_instance {
        &decl.params[1..]
    } else {
        &decl.params
    };
    let return_type = resolve_type(ctx, &decl.return_type, span);
    let throws = resolve_throws(ctx, &decl.throws, span);
    let declared = declared::resolve(ctx, &decl.annotations, span);
    let builder = HirFunctionBuilder::new(ctx, naming::llvm_name(mc.class_name, &decl.name), span)
        .with_params(user_params)
        .with_return_type(return_type)
        .with_throws(throws)
        .async_flag(decl.is_async)
        .native_flag(matches!(
            decl.extern_link,
            Some(axle_ast::ExternLink::Import(_))
        ))
        .c_export_flag(
            decl.extern_link
                .is_some_and(axle_ast::ExternLink::is_export),
        )
        .inline_flag(decl.is_inline)
        .declared(declared)
        .pin_class(mc.class_type_id);
    let self_ownership = if is_instance {
        decl.params[0].ownership
    } else {
        axle_ast::OwnershipKind::Borrowed
    };
    let builder = if is_instance {
        builder
            .with_self(mc.class_type_id, true, self_ownership)
            .with_kind(KindTemplate::Method(mc.class_type_id))
    } else {
        builder.with_kind(KindTemplate::StaticMethod(mc.class_type_id))
    };
    builder.build(&decl.body)
}

/// Lower one inherent enum method into a `HirFunction`.
///
/// An enum is a value type (an inline tagged union) dispatched statically.
/// An **instance** method (whose first source parameter is the `self` /
/// `mut self` / `own self` receiver) receives the enum **by value**: the
/// receiver is injected as a leading by-value `self : User(enum)` parameter
/// (`with_value_self`), so `self` in the body resolves to a `Param` read of
/// the enum value itself — an enum-typed scrutinee that `match this` matches
/// on the variant tag directly, with no pointer to dereference. Because the
/// receiver is by value, a `mut self` write mutates the callee's local copy
/// only; a transforming method returns a new value instead. An **associated**
/// function (no `self`) is a `StaticMethod` dispatched via `EnumName::assoc(...)`.
pub(crate) fn convert_enum_method(
    ctx: &mut LowerCtx,
    mc: &MethodCtx<'_>,
    decl: &AstFunctionDecl,
    span: Span,
) -> HirFunction {
    // An explicit `static fn` is an associated function even when the source
    // spells a `self` receiver: the `!decl.is_static` gate matches the class
    // lowering exactly, so a `static fn foo(self)` never lowers differently
    // across class / struct / enum (no divergent bogus receiver injection).
    let is_instance = decl.is_instance_method();
    // The receiver is stripped from the user-visible parameter list: an
    // instance method's real arguments start after `self`.
    let user_params: &[axle_ast::declaration::Parameter] = if is_instance {
        &decl.params[1..]
    } else {
        &decl.params
    };
    let return_type = resolve_type(ctx, &decl.return_type, span);
    let throws = resolve_throws(ctx, &decl.throws, span);
    let builder = HirFunctionBuilder::new(ctx, naming::llvm_name(mc.class_name, &decl.name), span)
        .with_params(user_params)
        .with_return_type(return_type)
        .with_throws(throws)
        .async_flag(decl.is_async)
        .native_flag(matches!(
            decl.extern_link,
            Some(axle_ast::ExternLink::Import(_))
        ))
        .c_export_flag(
            decl.extern_link
                .is_some_and(axle_ast::ExternLink::is_export),
        )
        .inline_flag(decl.is_inline);
    let builder = if is_instance {
        // A by-value enum receiver: `self` is the enum value, not a pointer.
        // The `Method` kind keeps dispatch on `HirCallTarget::Method`, and
        // the `value_self` binding makes `self` lower to a `Param` read.
        builder
            .with_value_self(HirType::User(mc.class_type_id))
            .with_kind(KindTemplate::Method(mc.class_type_id))
    } else {
        builder.with_kind(KindTemplate::StaticMethod(mc.class_type_id))
    };
    builder.build(&decl.body)
}

/// Lower a `ConstructorDecl` into a synthetic `HirFunction` named
/// `{Class}::__ctor`. Shape matches `convert_method`: a leading
/// `self : HeapOwned<ClassType>` bound to `Param(0)` so `HirExprKind::SelfExpr`
/// resolves via `cg.params[&0]` in the codegen, followed by the user-declared
/// arguments. The body is lowered with `ctx.fn_ctx.current_class` pinned so
/// `self.field` and bare-name self-field references work inside the body.
///
/// Super-call arguments are lowered as `HirStmtKind::SuperCall` statements
/// inside the body (see `stmt::misc::super_call`); they do not appear in the
/// function signature.
pub(crate) fn convert_constructor(
    ctx: &mut LowerCtx,
    class_name: &str,
    decl: &ConstructorDecl,
    span: Span,
) -> HirFunction {
    // `preregister_ids` guarantees `class_name` is registered — every
    // `ClassDecl` that produces a constructor also calls `reg_type`
    // for the enclosing class. On a miss we emit the diagnostic and
    // synthesise a receiver-less `HirType::Unit` function with no
    // pinned class, so the `FunctionId` ordering from the pre-pass is
    // preserved but nothing downstream can mistake the ctor for one
    // that belongs to a real class.
    let Some(class_type_id) = ctx.lookup_type_or_err(class_name, span) else {
        return HirFunctionBuilder::new(ctx, naming::ctor_of(class_name), span)
            .with_return_type(HirType::Unit)
            .build(&decl.body);
    };
    let throws = resolve_throws(ctx, &decl.throws, span);
    // A field's `= expr` is source the author would otherwise have written in
    // every constructor; it is prepended here so it lowers in this scope, with
    // `self` pinned, and the body below is free to overwrite what it set.
    let with_defaults = field_defaults::with_field_defaults(ctx, class_type_id, &decl.body);
    let body = with_defaults.as_ref().unwrap_or(&decl.body);
    HirFunctionBuilder::new(ctx, naming::ctor_of(class_name), span)
        // A constructor initialises the fresh object — an implicitly mutable
        // receiver (it writes every field), never subject to the `self`
        // read-only rule.
        .with_self(class_type_id, true, axle_ast::OwnershipKind::Mutable)
        .with_params(&decl.params)
        .with_return_type(HirType::Unit)
        .with_throws(throws)
        .pin_class(class_type_id)
        .with_kind(KindTemplate::Constructor(class_type_id))
        .build(body)
}

/// Lower a destructor `Block` into a synthetic `HirFunction` named
/// `{Class}::__dtor`. Destructors take no user parameters but receive
/// an implicit `self : HeapOwned<User(class)>` so the body can read /
/// write `self.field` like a method. The class is also `pin`ned on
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
        // The destructor finalises the object — an implicitly mutable
        // receiver, never subject to the `self` read-only rule.
        .with_self(class_type_id, true, axle_ast::OwnershipKind::Mutable)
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
            extern_from: None,
            visibility: Default::default(),
            name: name.into(),
            params,
            return_type,
            body,
            throws: vec![],
            is_synchronized: false,
            is_async: false,
            extern_link: None,
            is_inline: false,
            is_static: false,
            generic_params: vec![],
            annotations: vec![],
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

    use axle_ast::declaration::{Annotation, AnnotationArg, ConstructorDecl};
    use axle_hir::{HirFunctionKind, TypeId};

    /// Register a class name so `lookup_type_or_err` resolves it.
    fn register_class(ctx: &mut LowerCtx, name: &str, id: u32) -> TypeId {
        let tid = TypeId::new(id);
        let _ = ctx.naming.ids.try_insert_type(name.into(), tid);
        tid
    }

    fn link_name_ann(arg: Option<AnnotationArg>) -> Annotation {
        Annotation {
            name: "link_name".into(),
            args: arg.into_iter().collect(),
            span: sp(),
        }
    }

    fn str_lit(s: &str) -> Expression {
        Expression::new(
            ExpressionKind::StringLiteral(s.into()),
            sp(),
            NodeId::new(0),
        )
    }

    #[test]
    fn test_extract_link_name_absent_returns_absent() {
        assert!(matches!(extract_link_name(&[]), LinkName::Absent));
    }

    #[test]
    fn test_extract_link_name_valid_returns_symbol() {
        let ann = [link_name_ann(Some(AnnotationArg::Positional(str_lit(
            "malloc",
        ))))];
        match extract_link_name(&ann) {
            LinkName::Resolved(s) => assert_eq!(s, "malloc"),
            _ => panic!("expected Resolved"),
        }
    }

    #[test]
    fn test_extract_link_name_no_arg_is_malformed() {
        let ann = [link_name_ann(None)];
        assert!(matches!(extract_link_name(&ann), LinkName::Malformed));
    }

    #[test]
    fn test_extract_link_name_named_arg_is_malformed() {
        let ann = [link_name_ann(Some(AnnotationArg::Named {
            name: "sym".into(),
            value: str_lit("malloc"),
        }))];
        assert!(matches!(extract_link_name(&ann), LinkName::Malformed));
    }

    #[test]
    fn test_extract_link_name_non_string_is_malformed() {
        let ann = [link_name_ann(Some(AnnotationArg::Positional(
            Expression::new(ExpressionKind::IntLiteral(7), sp(), NodeId::new(0)),
        )))];
        assert!(matches!(extract_link_name(&ann), LinkName::Malformed));
    }

    #[test]
    fn test_extract_link_name_empty_string_is_malformed() {
        let ann = [link_name_ann(Some(AnnotationArg::Positional(str_lit(""))))];
        assert!(matches!(extract_link_name(&ann), LinkName::Malformed));
    }

    #[test]
    fn test_convert_malformed_link_name_emits_e0001() {
        let mut ctx = LowerCtx::new();
        let f = decl("ffi", vec![], AxleType::Void, Block::empty(sp()));
        let ann = [link_name_ann(None)];
        let _ = convert(&mut ctx, &f, &ann, sp());
        let errs = ctx.take_errors();
        assert!(
            errs.iter()
                .any(|e| e.code == crate::error::ErrorCode::E0001),
            "expected E0001 for the malformed @link_name, got {errs:?}"
        );
    }

    /// The `self` / `mut self` receiver sentinel the parser emits: a leading
    /// `self`-named param of the `Inferred` type carrying the declared ownership.
    fn self_receiver(ownership: OwnershipKind) -> Parameter {
        Parameter {
            name: naming::SELF_PARAM_NAME.into(),
            param_type: AxleType::Inferred,
            ownership,
            span: sp(),
            noalias: false,
        }
    }

    #[test]
    fn test_convert_method_instance_injects_self_param() {
        let mut ctx = LowerCtx::new();
        let cid = register_class(&mut ctx, "C", 1);
        let mc = MethodCtx {
            class_name: "C",
            class_type_id: cid,
        };
        // A method declaring a `self` receiver is an instance method.
        let m = decl(
            "greet",
            vec![self_receiver(OwnershipKind::Borrowed)],
            AxleType::Void,
            Block::empty(sp()),
        );
        let hf = convert_method(&mut ctx, &mc, &m, sp());
        assert!(matches!(hf.kind, HirFunctionKind::Method { .. }));
        // The receiver is stripped and re-injected as param 0, pointer form,
        // carrying the declared `self` (Borrowed) ownership.
        assert_eq!(hf.params[0].name, naming::SELF_PARAM_NAME);
        assert_eq!(hf.params[0].ownership, OwnershipKind::Borrowed);
        assert_eq!(
            hf.params[0].ty,
            HirType::HeapOwned(Box::new(HirType::User(cid)))
        );
    }

    #[test]
    fn test_convert_method_static_has_no_self_param() {
        let mut ctx = LowerCtx::new();
        let cid = register_class(&mut ctx, "M", 1);
        let mc = MethodCtx {
            class_name: "M",
            class_type_id: cid,
        };
        let mut m = decl("sqrt", vec![], AxleType::F64, Block::empty(sp()));
        m.is_static = true;
        let hf = convert_method(&mut ctx, &mc, &m, sp());
        assert!(matches!(hf.kind, HirFunctionKind::StaticMethod { .. }));
        // No synthetic `self` — params stay exactly the user args (none).
        assert!(hf.params.iter().all(|p| p.name != naming::SELF_PARAM_NAME));
    }

    #[test]
    fn test_convert_destructor_self_is_heap_owned() {
        let mut ctx = LowerCtx::new();
        let cid = register_class(&mut ctx, "R", 1);
        let hf = convert_destructor(&mut ctx, "R", &Block::empty(sp()), sp());
        assert!(matches!(hf.kind, HirFunctionKind::Destructor { .. }));
        assert_eq!(
            hf.params[0].ty,
            HirType::HeapOwned(Box::new(HirType::User(cid)))
        );
    }

    #[test]
    fn test_convert_constructor_unresolved_class_emits_error_and_free_stub() {
        let mut ctx = LowerCtx::new();
        // No class registered — `lookup_type_or_err` pushes E0014 and the
        // ctor falls back to a `Free` stub with no params.
        let ctor = ConstructorDecl {
            params: vec![],
            throws: vec![],
            body: Block::empty(sp()),
        };
        let hf = convert_constructor(&mut ctx, "Missing", &ctor, sp());
        assert!(matches!(hf.kind, HirFunctionKind::Free));
        let errs = ctx.take_errors();
        assert!(
            errs.iter()
                .any(|e| e.code == crate::error::ErrorCode::E0014),
            "expected E0014 for the unresolved ctor class, got {errs:?}"
        );
    }
}
