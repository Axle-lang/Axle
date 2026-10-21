//! Trait-method lowering: `impl Self` bodies and grafted trait defaults.
//!
//! Sibling of [`super`]'s class/struct/enum converters. These lower a trait
//! method body (an `impl Self` branch, or a default grafted onto an
//! implementer that omits the method) into a `HirFunction`, injecting the
//! receiver in the shape the concrete kind demands — a pointer `self` for a
//! class default, a by-value `self` for a primitive `impl Self` body or an
//! enum default. The receiver's declared ownership (`self` / `mut self`) is
//! carried from the trait contract so the receiver const-correctness check
//! (`hir_checks::ownership::receiver_mut`) treats the graft as the contract
//! intends.

use axle_ast::declaration::{Parameter, TraitMethod};
use axle_ast::statement::Block as AstBlock;
use axle_ast::{AxleType, OwnershipKind};
use axle_diagnostics::Span;
use axle_hir::{naming, HirFunction, HirTraitMethod, HirType, TypeId};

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
fn trait_method_self_ownership(method: &TraitMethod) -> axle_ast::OwnershipKind {
    method
        .params
        .first()
        .filter(|p| p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred))
        .map(|p| p.ownership)
        .unwrap_or(OwnershipKind::Borrowed)
}

/// Lower a trait `impl Self` branch into a free `HirFunction` keyed by `key`,
/// with the receiver injected as a leading by-value `self` parameter
/// (referenced as `self` in the body) followed by the trait method's own
/// parameters. The signature mirrors the single trait method (`method`); the
/// body is the branch's expression/block. Used by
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
/// `class_type_id` that omitted the method. The synthesised function takes an
/// implicit `self : HeapOwned<User(class)>` (carrying the contract's declared
/// receiver ownership) and is `pin`ned on the class, so the default body's
/// `self.<method>()` / `self.<field>` references resolve against the
/// implementing class. The call site dispatches it as a free `Function` with
/// the receiver prepended (see `try_trait_default_method`).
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
        // `self` to `Param(0)` and `self` resolves; the call site dispatches
        // it as a free `Function` with the receiver passed as that param.
        .with_kind(KindTemplate::Method(class_type_id))
        .build(default_body)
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
    } = *graft;
    // Cloned: the program keeps the contract, this function takes its own copy.
    let builder = HirFunctionBuilder::new(ctx, key.to_string(), span)
        .with_resolved_params(&contract.params)
        .with_return_type(contract.return_type.clone())
        .with_throws(contract.throws.clone())
        .with_kind(KindTemplate::Method(owner));
    let builder = match receiver {
        DefaultReceiver::Pointer => builder
            .with_self(owner, true, trait_method_self_ownership(method))
            .pin_class(owner),
        DefaultReceiver::Value => builder.with_value_self(HirType::User(owner)),
    };
    builder.build(body)
}

/// Lower a trait's default method body grafted onto an implementing enum
/// `enum_type_id`. An enum is a value type, so — unlike
/// [`convert_default_method`]'s pointer receiver — the receiver is injected
/// **by value** (`with_value_self`): `self` in the default body resolves to a
/// `Param` read of the enum value, so `match self` reads the variant tag
/// directly. The value→trait box shim detects the by-value `self` slot and
/// tail-calls it with the loaded boxed enum as the receiver.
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
        // `Method` kind (like `convert_enum_method`) so `self` binds to the
        // by-value receiver; the box shim dispatches it as a free `Function`.
        .with_kind(KindTemplate::Method(enum_type_id))
        .build(default_body)
}
