//! Trait-method lowering: impl-block bodies and grafted trait defaults.
//!
//! These lower a trait method body (a `method => body` arm, or a default
//! grafted onto an implementer that omits the method) into a `HirFunction`,
//! injecting the receiver in the shape the concrete kind demands — a pointer
//! `self` for a class default or a struct, a by-value `self` for a primitive,
//! enum or string.

use axle_ast::declaration::OwnershipKind;
use axle_ast::declaration::{Parameter, TraitMethod};
use axle_ast::statement::Block as AstBlock;
use axle_ast::types::AxleType;
use axle_diagnostics::Span;
use axle_hir::program::{HirFunction, HirTraitMethod};
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::builder::{HirFunctionBuilder, KindTemplate};
use crate::hir_builder::function::throws::resolve_throws;
use crate::hir_builder::types::resolve_type;

/// The user-visible params of a trait method — its declared params with a
/// leading `self` / `mut self` receiver stripped (the caller injects the
/// receiver separately). A trait instance-method contract is spelled
/// `fn f(self, …)`; the parser encodes the receiver as the `self`-named,
/// `AxleType::Inferred` sentinel.
pub(super) fn trait_method_user_params(method: &TraitMethod) -> &[Parameter] {
    let has_receiver = method.params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred)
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
fn trait_method_self_ownership(method: &TraitMethod) -> axle_ast::declaration::OwnershipKind {
    method
        .params
        .first()
        .filter(|p| p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred))
        .map(|p| p.ownership)
        .unwrap_or(OwnershipKind::Borrowed)
}

/// How an impl-block body takes its receiver.
#[derive(Clone)]
pub(crate) enum ImplReceiver {
    /// `self : T` by value — a primitive, enum or string.
    Value(HirType),
    /// `self : HeapOwned<User(owner)>` — a struct.
    Pointer(TypeId),
}

/// Lower one impl-block arm into a free `HirFunction` keyed by `key`. The
/// signature is the contract method's; the body is the arm's.
pub(crate) fn convert_impl_method(
    ctx: &mut LowerCtx,
    key: &str,
    receiver: ImplReceiver,
    method: &TraitMethod,
    body: &AstBlock,
    span: Span,
) -> HirFunction {
    let return_type = resolve_type(ctx, &method.return_type, span);
    let throws = resolve_throws(ctx, &method.throws, span);
    let builder = HirFunctionBuilder::new(ctx, key.to_string(), span)
        .with_params(trait_method_user_params(method))
        .with_return_type(return_type)
        .with_throws(throws);
    let builder = match receiver {
        ImplReceiver::Pointer(owner) => builder
            .with_kind(KindTemplate::Method(owner))
            .with_self(owner, true, trait_method_self_ownership(method))
            .pin_class(owner),
        ImplReceiver::Value(ty) => builder.with_value_self(ty),
    };
    builder.build(body)
}

/// Lower a trait's default method body grafted onto an implementer `owner` that
/// omitted the method. The receiver takes the shape the owner's kind demands: a
/// class or struct by pointer (`self : HeapOwned<User(owner)>`, carrying the
/// contract's declared ownership and pinned on the owner so `self.<field>` and
/// `self.<method>()` resolve against it), an enum by value (`self` reads as a
/// `Param` of the enum value, so `match self` reads the variant tag directly).
/// Both use the `Method` kind so codegen binds the leading `self` to `Param(0)`;
/// the call site dispatches the graft as a free `Function` with the receiver
/// passed as that param, and for an enum the value-to-trait box shim detects the
/// by-value slot and tail-calls it with the loaded boxed value.
pub(crate) fn convert_default_method(
    ctx: &mut LowerCtx,
    graft: LocalDefault<'_>,
    span: Span,
) -> HirFunction {
    let LocalDefault {
        key,
        owner,
        receiver,
        method,
        body: default_body,
        serves,
    } = graft;
    let return_type = resolve_type(ctx, &method.return_type, span);
    let throws = resolve_throws(ctx, &method.throws, span);
    let builder = HirFunctionBuilder::new(ctx, key.to_string(), span)
        .with_params(trait_method_user_params(method))
        .with_return_type(return_type)
        .with_throws(throws)
        .with_kind(KindTemplate::Method(owner))
        .serving_trait(serves);
    let builder = match receiver {
        DefaultReceiver::Pointer => builder
            .with_self(owner, true, trait_method_self_ownership(method))
            .pin_class(owner),
        DefaultReceiver::Value => builder.with_value_self(HirType::User(owner)),
    };
    builder.build(default_body)
}

/// How a grafted default body takes its receiver: a class or struct by pointer,
/// an enum by value.
#[derive(Clone, Copy)]
pub(crate) enum DefaultReceiver {
    /// `self : HeapOwned<User(owner)>`.
    Pointer,
    /// `self : User(owner)`, read as a `Param`.
    Value,
}

/// A default body whose trait this crate declares, with what lowering it onto
/// `owner` needs.
pub(crate) struct LocalDefault<'a> {
    /// The grafted function's name.
    pub key: &'a str,
    /// The implementing class, struct or enum.
    pub owner: TypeId,
    pub receiver: DefaultReceiver,
    /// The method as declared, for its signature and receiver ownership.
    pub method: &'a TraitMethod,
    pub body: &'a AstBlock,
    /// The trait the default belongs to, when its id is known.
    pub serves: Option<TypeId>,
}

/// A default body whose trait another crate declares, with what lowering it onto
/// `owner` needs.
pub(crate) struct DependencyDefault<'a> {
    /// The grafted function's name.
    pub key: &'a str,
    /// The implementing class, struct or enum.
    pub owner: TypeId,
    pub receiver: DefaultReceiver,
    /// The trait's resolved contract for the method.
    pub contract: &'a HirTraitMethod,
    /// The method as declared, for its receiver ownership.
    pub method: &'a TraitMethod,
    pub body: &'a AstBlock,
    /// The trait the default belongs to.
    pub serves: TypeId,
}

/// Lower a default body whose trait another crate declares, onto its implementer.
///
/// The signature is the trait's **resolved contract**, not its source: the types
/// it names (`Context`, `UiEvent`) are written in the declaring crate's
/// namespace, where the implementer's crate may import none of them. Only the
/// body is lowered here, and the caller has already refused any body whose names
/// would also be read in the wrong namespace.
pub(crate) fn convert_dependency_default_method(
    ctx: &mut LowerCtx,
    graft: &DependencyDefault<'_>,
    span: Span,
) -> HirFunction {
    let DependencyDefault {
        key,
        owner,
        receiver,
        contract,
        method,
        body,
        serves,
    } = *graft;
    // Cloned: the program keeps the contract, this function takes its own copy.
    let builder = HirFunctionBuilder::new(ctx, key.to_string(), span)
        .with_resolved_params(&contract.params)
        .with_return_type(contract.return_type.clone())
        .with_throws(contract.throws.clone())
        .with_kind(KindTemplate::Method(owner))
        .serving_trait(Some(serves));
    let builder = match receiver {
        DefaultReceiver::Pointer => builder
            .with_self(owner, true, trait_method_self_ownership(method))
            .pin_class(owner),
        DefaultReceiver::Value => builder.with_value_self(HirType::User(owner)),
    };
    builder.build(body)
}
