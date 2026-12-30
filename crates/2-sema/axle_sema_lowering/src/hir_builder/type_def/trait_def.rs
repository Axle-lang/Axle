//! [`TraitDecl`] → [`HirTypeDef::Trait`] lowering.
//!
//! A `trait` is the open, named capability contract — the sole such
//! declaration. It lowers to [`HirTypeDef::Trait`], the one internal
//! representation the conformance check, vtable build, and dispatch path
//! all share.
//!
//! A trait's default method bodies and its impl blocks are layered on by later
//! passes; the contract (the method signatures) lowers here.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::{HasGenericParams, TraitDecl, TraitMethod};
use axle_ast::types::AxleType;
use axle_hir::program::{HirParameter, HirTraitMethod, HirTypeDef, TraitEdgeArgs};

use super::as_named;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::{resolve_slot_type, resolve_type};

/// Lower one trait contract method signature.
fn lower_contract_method(ctx: &mut LowerCtx, method: &TraitMethod) -> HirTraitMethod {
    let TraitMethod {
        name,
        params,
        return_type,
        throws,
        span,
        ..
    } = method;
    let span = *span;
    // Strip a leading `self` / `mut self` receiver from the contract: the contract
    // compares against an impl's *user* params (the impl's receiver is likewise stripped
    // by `convert_method`). A trait instance-method contract is spelled `fn f(self) : T;`.
    let has_receiver = params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred)
    });
    let user_params = if has_receiver { &params[1..] } else { params };
    let receiver = has_receiver.then(|| params[0].ownership);
    let params = user_params
        .iter()
        .map(|p| {
            HirParameter::new(
                ctx.alloc_param_id(),
                p.name.clone(),
                resolve_slot_type(ctx, &p.param_type, p.span),
                p.ownership,
                p.span,
            )
        })
        .collect();
    let return_type = resolve_type(ctx, return_type, span);
    let throws = throws.iter().map(|t| resolve_type(ctx, t, span)).collect();
    HirTraitMethod {
        name: name.to_string(),
        receiver,
        params,
        return_type,
        throws,
        span,
        has_default: method.default_body.is_some(),
    }
}

/// Lower a `trait` to the shared [`HirTypeDef::Trait`] representation.
/// Method signatures become the contract; supertraits become `extends`, and the
/// arguments each one is applied to are recorded as an edge owned by `id`
/// (`trait Iterable<T> : Iterator<T>` records `[TypeParam(0)]`), so a class
/// that lists only the subtrait still binds the supertrait's parameters.
///
/// Default bodies and the impl blocks are captured on the AST and
/// consumed by `trait_impl::TraitImplLowering` — they do not change the contract surface
/// a conforming type must satisfy.
pub(in crate::hir_builder) fn trait_def(
    ctx: &mut LowerCtx,
    id: TypeId,
    decl: &TraitDecl,
    span: Span,
) -> HirTypeDef {
    let methods = decl
        .methods
        .iter()
        .map(|m| lower_contract_method(ctx, m))
        .collect();
    let mut extends = Vec::new();
    for written in &decl.supertraits {
        let Some(supertrait) = resolve_trait_supertype(ctx, written, span) else {
            continue;
        };
        ctx.program.record_trait_edge_args(TraitEdgeArgs {
            class: id,
            trait_id: supertrait.id,
            args: supertrait.args,
        });
        extends.push(supertrait.id);
    }
    HirTypeDef::Trait {
        name: decl.name.clone(),
        type_params: decl.generic_param_names(),
        methods,
        extends,
        span,
    }
}

/// A resolved supertrait clause: the trait it names and the arguments the
/// clause applies it to, in the subtrait's own parameter scope.
#[derive(Debug, PartialEq)]
struct Supertrait {
    id: TypeId,
    args: Vec<HirType>,
}

/// Resolve one trait supertype (`trait … : T`) to its [`TypeId`]. A trait
/// may only extend another trait, so the supertype is admitted into
/// `extends` only when it resolves *positively* to a registered
/// [`HirTypeDef::Trait`].
///
/// Every other shape shares `HirType::User(id)` with a trait — a concrete
/// class, an `enum`, a `struct`, a type alias all resolve to a `User` id (class
/// and trait occupy one id space) — so accepting any `User` would let a
/// non-trait slip into `extends` and be silently dropped by the
/// conformance/dispatch closures (which filter on [`HirTypeDef::Trait`]),
/// losing the contract with no diagnostic. The id's definition is therefore
/// checked outright and a non-trait is rejected with `trait_extends_non_trait`.
///
/// An unknown name resolves to [`HirType::Error`] — [`resolve_type`] already
/// pushed its own E0014, so it is dropped without a second diagnostic. Stdlib
/// modules drop every non-trait / unresolved parent silently (a sibling-module
/// parent legitimately fails to resolve during single-module sema).
fn resolve_trait_supertype(
    ctx: &mut LowerCtx,
    ty: &axle_ast::types::AxleType,
    span: Span,
) -> Option<Supertrait> {
    match resolve_type(ctx, ty, span) {
        HirType::User(id) if matches!(ctx.program.type_def(id), HirTypeDef::Trait { .. }) => {
            Some(Supertrait {
                id,
                args: Vec::new(),
            })
        }

        // The applied form names the same declaration as the bare one and
        // carries the arguments the subtrait passes up.
        HirType::TraitObject { trait_id, args } => Some(Supertrait { id: trait_id, args }),

        // `Error` already carries its own diagnostic (E0014 from
        // `resolve_type`) — don't double-report.
        HirType::Error => None,

        // A `User` id that is not a trait (class / enum / struct / alias),
        // or any scalar / composite shape, is not a legal supertype.
        _ => {
            // Silent only where there is provably no table to resolve against — a
            // sibling-module supertype during single-module sema. Otherwise a supertype that
            // resolves to a non-trait is wrong, and dropping it loses a contract to satisfy.
            if !ctx.may_drop_unresolved_name() {
                let name = as_named(ty).unwrap_or("<non-trait>");
                ctx.err(SemanticError::trait_extends_non_trait(name, span));
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axle_hir_exports::StdlibModule;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn named(name: &str) -> axle_ast::types::AxleType {
        AxleType::Named {
            name: name.to_string(),
            generic_args: Vec::new(),
        }
    }

    /// A supertype that resolves to a class rather than a trait, in a stdlib
    /// module that *can* see its siblings, is a supertype that is wrong.
    /// Dropping it leaves the trait with one fewer contract to satisfy, and
    /// every declarer is then checked against the shorter one.
    #[test]
    fn test_resolve_trait_supertype_stdlib_with_sibling_view_reports_a_non_trait() {
        let mut ctx = LowerCtx::new();
        ctx.opts.is_stdlib_module = true;
        Arc::make_mut(&mut ctx.stdlib_meta)
            .modules
            .push(StdlibModule {
                path: "std/lang".into(),
                hir: Default::default(),
            });
        // A registered class, so the name resolves — to the wrong kind.
        let id = ctx.program.push_type(HirTypeDef::Class {
            name: "NotATrait".into(),
            base: None,
            fields: Vec::new(),
            traits: Vec::new(),
            methods: Vec::new(),
            span: sp(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
        });
        ctx.naming.ids.insert_type("NotATrait".to_string(), id);

        assert_eq!(
            resolve_trait_supertype(&mut ctx, &named("NotATrait"), sp()),
            None
        );
        assert_eq!(
            ctx.errors
                .iter()
                .filter(|e| e.code == ErrorCode::E0001)
                .count(),
            1,
            "a resolvable non-trait supertype is reported once the siblings are visible"
        );
    }
}
