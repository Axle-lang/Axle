//! Injecting a function's receiver, and binding it into the body's scope.
//!
//! A method's `self` is not written in its parameter list — it is *injected*,
//! and this module is the only place that does it. Two shapes exist and they
//! are exclusive: an **object** receiver (a class method) is a pointer to the
//! instance, and a **value** receiver (an impl-block body over a primitive)
//! is the value itself, read as an ordinary `Param`.
//!
//! Entry invariant: `ctx` sits on a fresh [`FunctionCtx`](crate::hir_builder::ctx)
//! — the receiver takes the first `ParamId`, and the `ParamId(0)` convention is
//! load-bearing on the codegen side.
//! Exit invariant: the receiver is declared in scope under `self`, and the
//! returned [`InjectedReceiver`] carries every fact about it the assembled
//! `HirFunction` needs. Nothing about the receiver is recoverable from the
//! parameter list afterwards, which is why the facts are carried and not
//! re-derived: a method template built with no receiver but with user
//! parameters would otherwise bind `self` to the first user argument, and a
//! corrupt `self` is a corrupt GEP.

use axle_ast::declaration::Mutability;
use axle_ast::declaration::Parameter;
use axle_diagnostics::Span;
use axle_hir::program::HirParameter;
use axle_hir_core::ids::{ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SelfAbiKind;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::lower_param::{bind_param, lower_param};
use crate::hir_builder::scope::{Symbol, SymbolKind};

/// A declared object receiver: which class it points at, and how it was
/// written.
pub(super) struct SelfBinding {
    pub(super) class_type_id: TypeId,
    pub(super) pin_self_param: bool,
    /// Declared receiver ownership (`self` → `Borrowed`, `mut self` →
    /// `Mutable`, `own self` → `Owned`). Stamped on the injected receiver
    /// param so the receiver const-correctness check reads it.
    pub(super) ownership: axle_common::OwnershipKind,
}

/// The user parameters that follow the receiver, and where their types come from.
pub(super) enum UserParams<'a> {
    /// Written in the function's own source: the types are resolved by name here.
    Declared(&'a [Parameter]),
    /// Already resolved where the function was declared. A trait default body
    /// lowered in another crate takes them as they are, because the names its
    /// signature writes mean nothing in the implementer's crate.
    Resolved(&'a [HirParameter]),
}

/// What injecting the receiver produced: the full parameter list, and the
/// three facts about the receiver that nothing downstream can re-derive.
pub(super) struct InjectedReceiver {
    /// The receiver (if any) followed by the user parameters.
    pub(super) params: Vec<HirParameter>,
    /// The object receiver's id, when the caller asked for it to be pinned as
    /// `current_self_param`.
    pub(super) self_param_id: Option<ParamId>,
    /// The value receiver's `(id, type)`, pinned as `current_value_self` so
    /// `self` resolves to a by-value `Param` read.
    pub(super) value_self_pin: Option<(ParamId, HirType)>,
    /// The id of whichever receiver was injected, object or value.
    pub(super) injected_self_id: Option<ParamId>,
    /// The receiver's ABI shape, declared here because this is the only point
    /// that knows a receiver was injected at all: two of the callers leave the
    /// kind `Free` (a trait default body grafted onto an implementing class, a
    /// primitive impl-block method), so `HirFunctionKind::self_param` alone
    /// would not say one exists — `HirFunction::receiver_param` reads both.
    pub(super) self_abi: SelfAbiKind,
}

/// Inject the receiver `self_class` / `value_self` asks for, declare it in
/// scope under `self`, and append the user parameters after it.
pub(super) fn inject(
    ctx: &mut LowerCtx,
    self_class: Option<SelfBinding>,
    value_self: Option<HirType>,
    user_params: UserParams<'_>,
    span: Span,
) -> InjectedReceiver {
    // A value-self receiver (an impl-block method over a primitive) injects
    // a leading by-value `self` param and pins `current_value_self` so `self`
    // resolves to a `Param` read. Exclusive with `self_class`.
    let value_self_param = match (&self_class, value_self) {
        (None, Some(ty)) => {
            let id = ctx.alloc_param_id();
            declare_self(ctx, id, ty.clone());
            let p = HirParameter {
                id,
                name: naming::SELF_PARAM_NAME.to_string(),
                ty: ty.clone(),
                ..Default::default()
            };
            Some((p, id, ty))
        }
        _ => None,
    };

    let (self_param, self_param_id) = match self_class {
        Some(binding) => {
            let id = ctx.alloc_param_id();
            // Override the pre-allocated `id` (the call counter is owned by
            // `ctx.fn_ctx`, not `ParamId::new(0)`); the pointer shape the body
            // emits comes from `self_ptr`.
            let p = HirParameter {
                id,
                // Carry the declared receiver ownership (`self` / `mut self` /
                // `own self`) so the receiver const-correctness check reads it
                // off the param.
                ownership: binding.ownership,
                ..HirParameter::self_ptr(binding.class_type_id, span)
            };
            declare_self(ctx, id, p.ty.clone());
            let pinned = binding.pin_self_param.then_some(id);
            (Some(p), pinned)
        }
        None => (None, None),
    };

    let value_self_pin = value_self_param
        .as_ref()
        .map(|(_, id, ty)| (*id, ty.clone()));
    // Captured before the params vec is built — see the module docs on why
    // reading it back off `params.first()` is not the same question.
    let injected_self_id = self_param
        .as_ref()
        .map(|p| p.id)
        .or_else(|| value_self_param.as_ref().map(|(p, _, _)| p.id));
    let self_abi = if self_param.is_some() {
        SelfAbiKind::Pointer
    } else if value_self_param.is_some() {
        SelfAbiKind::Value
    } else {
        SelfAbiKind::None
    };

    let mut params: Vec<HirParameter> = self_param
        .into_iter()
        .chain(value_self_param.map(|(p, _, _)| p))
        .collect();
    match user_params {
        UserParams::Declared(declared) => {
            params.extend(declared.iter().map(|p| lower_param(ctx, p)));
        }
        UserParams::Resolved(resolved) => {
            for p in resolved {
                let id = ctx.alloc_param_id();
                bind_param(ctx, &p.name, id, &p.ty, p.ownership, p.span);
                // The contract keeps its own copy; this function owns a fresh id.
                params.push(HirParameter { id, ..p.clone() });
            }
        }
    }

    InjectedReceiver {
        params,
        self_param_id,
        value_self_pin,
        injected_self_id,
        self_abi,
    }
}

/// Bind the receiver into the body's scope under `self`.
///
/// `Mutable` regardless of the declared receiver ownership: the scope entry
/// answers "may the name be re-bound in the body", and the receiver
/// const-correctness rule is a separate question answered off the parameter's
/// own `ownership`.
fn declare_self(ctx: &mut LowerCtx, id: ParamId, ty: HirType) {
    ctx.fn_ctx.scope.declare(
        naming::SELF_PARAM_NAME.to_string(),
        Symbol {
            kind: SymbolKind::Param(id),
            ty,
            mutability: Mutability::Mutable,
        },
    );
}
