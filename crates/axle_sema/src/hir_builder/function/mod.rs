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
use crate::error::SemanticError;
use axle_ast::declaration::{
    Annotation, AnnotationArg, ConstructorDecl, FunctionDecl as AstFunctionDecl, TraitMethod,
};
use axle_ast::expression::ExpressionKind;
use axle_ast::statement::Block as AstBlock;
use axle_diagnostics::Span;
use axle_hir::{naming, HirFunction, HirType, TypeId};
use builder::{resolve_throws, HirFunctionBuilder, KindTemplate};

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
/// so a `native fn` carrying `@link_name("malloc")` emits a direct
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
        HirFunctionBuilder::new(ctx, decl.name.clone(), span)
            .with_params(&decl.params)
            .with_return_type(return_type)
            .with_throws(throws)
            .async_flag(decl.is_async)
            .native_flag(decl.is_native)
            .inline_flag(decl.is_inline)
            .with_link_name(link_name)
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
/// For `native fn` methods the body is parsed but never emitted:
/// codegen treats it as an extern declaration whose LLVM name matches
/// the mangled FFI symbol set by the post-sema `rewrite_native_names`
/// pass in the stdlib build script.
pub(crate) fn convert_method(
    ctx: &mut LowerCtx,
    mc: &MethodCtx<'_>,
    decl: &AstFunctionDecl,
    span: Span,
) -> HirFunction {
    let is_instance = has_self_receiver(decl) && !decl.is_static;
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
    let builder = HirFunctionBuilder::new(ctx, naming::llvm_name(mc.class_name, &decl.name), span)
        .with_params(user_params)
        .with_return_type(return_type)
        .with_throws(throws)
        .async_flag(decl.is_async)
        .native_flag(decl.is_native)
        .inline_flag(decl.is_inline)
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
/// method, so `this` and `this.field` resolve — but the pointer addresses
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
    let is_instance = has_self_receiver(decl);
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
        .native_flag(decl.is_native)
        .inline_flag(decl.is_inline)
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
/// (`with_value_self`), so `this` in the body resolves to a `Param` read of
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
    let is_instance = has_self_receiver(decl);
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
        .native_flag(decl.is_native)
        .inline_flag(decl.is_inline);
    let builder = if is_instance {
        // A by-value enum receiver: `this` is the enum value, not a pointer.
        // The `Method` kind keeps dispatch on `HirCallTarget::Method`, and
        // the `value_self` binding makes `this` lower to a `Param` read.
        builder
            .with_value_self(HirType::User(mc.class_type_id))
            .with_kind(KindTemplate::Method(mc.class_type_id))
    } else {
        builder.with_kind(KindTemplate::StaticMethod(mc.class_type_id))
    };
    builder.build(&decl.body)
}

/// `true` when the method's first parameter is the `self` / `mut self` /
/// `own self` receiver, so it is an instance method. The parser encodes a
/// receiver as a leading parameter named [`naming::SELF_PARAM_NAME`] whose
/// type is the `AxleType::Inferred` sentinel (a real parameter always
/// carries an explicit annotated type), so the two are unambiguous. Shared by
/// the struct-body and enum-body method lowerings.
fn has_self_receiver(decl: &AstFunctionDecl) -> bool {
    decl.params.first().is_some_and(|first| {
        first.name == naming::SELF_PARAM_NAME
            && matches!(first.param_type, axle_ast::AxleType::Inferred)
    })
}

/// The user-visible params of a trait method — its declared params with a
/// leading `self` / `mut self` receiver stripped (the caller injects the
/// receiver separately). A trait instance-method contract is spelled
/// `fn f(self, …)`; the parser encodes the receiver as the `self`-named,
/// `AxleType::Inferred` sentinel.
fn trait_method_user_params(method: &TraitMethod) -> &[axle_ast::declaration::Parameter] {
    let has_receiver = method.params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, axle_ast::AxleType::Inferred)
    });
    if has_receiver {
        &method.params[1..]
    } else {
        &method.params
    }
}

/// The declared receiver ownership of a trait method (`self` → `Borrowed`,
/// `mut self` → `Mutable`, `own self` → `Owned`); `Borrowed` when the contract
/// declares no receiver. A grafted default inherits it so the receiver
/// const-correctness check treats the graft exactly as the contract intends.
fn trait_method_self_ownership(method: &TraitMethod) -> axle_ast::OwnershipKind {
    method
        .params
        .first()
        .filter(|p| {
            p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, axle_ast::AxleType::Inferred)
        })
        .map(|p| p.ownership)
        .unwrap_or(axle_ast::OwnershipKind::Borrowed)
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
/// Lower a trait `impl Self` branch into a free `HirFunction` keyed by
/// `key`, with the receiver injected as a leading by-value `self` parameter
/// (referenced as `this` in the body) followed by the trait method's own
/// parameters. The signature mirrors the single trait method (`method`);
/// the body is the branch's expression/block. Used by
/// [`crate::hir_builder::type_def::lower_impl_self_bodies`] so a concrete
/// receiver — notably a primitive — can dispatch the trait method as an
/// ordinary static call.
pub(crate) fn convert_impl_self_method(
    ctx: &mut LowerCtx,
    key: &str,
    receiver: HirType,
    method: &TraitMethod,
    body: &AstBlock,
    span: Span,
) -> HirFunction {
    let return_type = resolve_type(ctx, &method.return_type, span);
    let throws = resolve_throws(ctx, &method.throws, span);
    HirFunctionBuilder::new(ctx, key.to_string(), span)
        .with_value_self(receiver)
        .with_params(trait_method_user_params(method))
        .with_return_type(return_type)
        .with_throws(throws)
        .build(body)
}

/// Lower a trait's default method body grafted onto an implementing class
/// `class_type_id` that omitted the method. The synthesised function takes
/// an implicit `self : HeapOwned<User(class)>` and is `pin`ned on the class,
/// so the default body's `this.<method>()` / `this.<field>` references
/// resolve against the implementing class (the same mechanism a real class
/// method uses). The call site dispatches it as a free `Function` with the
/// receiver prepended (see `try_trait_default_method`).
pub(crate) fn convert_default_method(
    ctx: &mut LowerCtx,
    key: &str,
    class_type_id: TypeId,
    method: &TraitMethod,
    default_body: &AstBlock,
    span: Span,
) -> HirFunction {
    let return_type = resolve_type(ctx, &method.return_type, span);
    let throws = resolve_throws(ctx, &method.throws, span);
    HirFunctionBuilder::new(ctx, key.to_string(), span)
        .with_self(class_type_id, true, trait_method_self_ownership(method))
        .with_params(trait_method_user_params(method))
        .with_return_type(return_type)
        .with_throws(throws)
        .pin_class(class_type_id)
        // `Method` kind (like `convert_method`) so codegen binds the leading
        // `self` to `Param(0)` and `this` resolves; the call site dispatches
        // it as a free `Function` with the receiver passed as that param.
        .with_kind(KindTemplate::Method(class_type_id))
        .build(default_body)
}

/// Lower a trait's default method body grafted onto an implementing enum
/// `enum_type_id` that omitted the method. An enum is a value type, so — unlike
/// [`convert_default_method`]'s pointer receiver — the receiver is injected **by
/// value** (`with_value_self`, exactly as [`convert_enum_method`] does for an
/// inherent enum method): `this` in the default body resolves to a `Param` read
/// of the enum value, so `match this` reads the variant tag directly. The
/// value→trait box shim detects the by-value `self` slot and tail-calls it with
/// the loaded boxed enum as the receiver.
pub(crate) fn convert_default_method_value(
    ctx: &mut LowerCtx,
    key: &str,
    enum_type_id: TypeId,
    method: &TraitMethod,
    default_body: &AstBlock,
    span: Span,
) -> HirFunction {
    let return_type = resolve_type(ctx, &method.return_type, span);
    let throws = resolve_throws(ctx, &method.throws, span);
    HirFunctionBuilder::new(ctx, key.to_string(), span)
        .with_value_self(HirType::User(enum_type_id))
        .with_params(trait_method_user_params(method))
        .with_return_type(return_type)
        .with_throws(throws)
        // `Method` kind (like `convert_enum_method`) so `this` binds to the
        // by-value receiver; the box shim dispatches it as a free `Function`.
        .with_kind(KindTemplate::Method(enum_type_id))
        .build(default_body)
}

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
        // A constructor initialises the fresh object — an implicitly mutable
        // receiver (it writes every field), never subject to the `self`
        // read-only rule.
        .with_self(class_type_id, true, axle_ast::OwnershipKind::Mutable)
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
