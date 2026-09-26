//! `TraitDecl` → `HirTypeDef::Trait` lowering.
//!
//! A `trait` is the open, named capability contract — the sole such
//! declaration. It lowers to `HirTypeDef::Trait`, the one internal
//! representation the conformance check, vtable build, and dispatch path
//! all share. A trait's default method bodies and its `impl Self`
//! home-implementation table are layered on by later passes; the contract
//! (the method signatures) lowers here.

use axle_ast::declaration::{
    ImplSelfBody, ImplSelfBranch, Parameter, TraitDecl, TraitMethod, TypePattern,
};
use axle_ast::statement::{Block as AstBlock, Statement, StatementKind};
use axle_ast::{AxleType, Expression, ExpressionKind, NodeId};
use axle_diagnostics::Span;
use axle_hir::{
    naming, HirFunction, HirParameter, HirTraitMethod, HirType, HirTypeDef, ImplSelfMethod, TypeId,
};

use super::as_named;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function;
use crate::hir_builder::types::resolve_type;

/// Lower one trait contract method signature.
fn lower_contract_method(
    ctx: &mut LowerCtx,
    name: &str,
    params: &[Parameter],
    return_type: &AxleType,
    throws: &[AxleType],
    has_default: bool,
    span: Span,
) -> HirTraitMethod {
    // Strip a leading `self` / `mut self` receiver from the contract: the
    // contract compares against an impl's *user* params (the impl's receiver
    // is likewise stripped by `convert_method`). A trait instance-method
    // contract is spelled `fn f(self) : T;`; the receiver is the parser's
    // `self`-named, `Inferred`-typed sentinel.
    let has_receiver = params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred)
    });
    let user_params = if has_receiver { &params[1..] } else { params };
    let params = user_params
        .iter()
        .map(|p| {
            HirParameter::new(
                ctx.alloc_param_id(),
                p.name.clone(),
                resolve_type(ctx, &p.param_type, p.span),
                p.ownership,
                p.span,
            )
        })
        .collect();
    let return_type = resolve_type(ctx, return_type, span);
    let throws = throws.iter().map(|t| resolve_type(ctx, t, span)).collect();
    HirTraitMethod {
        name: name.to_string(),
        params,
        return_type,
        throws,
        span,
        has_default,
    }
}

/// Resolve the exact types a trait's `impl Self` table covers, for the
/// primitive-conformance check. Only fully-resolved exact-type patterns
/// (`i32`, `string`, `User`) are kept; `_` / `_ where …` / constructor
/// patterns with fresh variables are skipped (handled by structural
/// conformance / future work, not by this exact-membership table).
pub(in crate::hir_builder) fn resolve_impl_self_types(
    ctx: &mut LowerCtx,
    branches: &[ImplSelfBranch],
    span: Span,
) -> Vec<HirType> {
    branches
        .iter()
        .flat_map(|b| match &b.pattern {
            TypePattern::Type(ty) => {
                let resolved = resolve_type(ctx, ty, span);
                if matches!(resolved, HirType::Error) {
                    vec![]
                } else {
                    vec![resolved]
                }
            }
            TypePattern::AnyOf(types) => types
                .iter()
                .map(|ty| resolve_type(ctx, ty, span))
                .filter(|r| !matches!(r, HirType::Error))
                .collect(),
            TypePattern::Wildcard | TypePattern::WildcardWhere(_) => vec![],
        })
        .collect()
}

/// Synthesise the body of a `Type -> g` delegation branch:
/// `{ return g(this, p0, …, pn); }`, forwarding the value-self and the trait
/// method's parameters to the named free function `g`. The call is ordinary
/// AST, so it type-checks (and reports arity / return mismatches) like any
/// other call once lowered through the value-self path.
fn delegate_body(method: &TraitMethod, g: &str, span: Span) -> AstBlock {
    // Skip a leading `self` receiver: it is forwarded as `self` (the value
    // receiver) below, not as a named user argument.
    let user_params = if method.params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred)
    }) {
        &method.params[1..]
    } else {
        &method.params[..]
    };
    let mut args = Vec::with_capacity(user_params.len() + 1);
    args.push(Expression::new(
        ExpressionKind::SelfExpr,
        span,
        NodeId::new(0),
    ));
    for p in user_params {
        args.push(Expression::new(
            ExpressionKind::Identifier(p.name.clone()),
            span,
            NodeId::new(0),
        ));
    }
    let call = Expression::new(
        ExpressionKind::FunctionCall {
            callee: Box::new(Expression::new(
                ExpressionKind::Identifier(g.to_string()),
                span,
                NodeId::new(0),
            )),
            args,
            generic_args: vec![],
        },
        span,
        NodeId::new(0),
    );
    AstBlock::new(
        vec![Statement::new(
            StatementKind::Return(Some(call)),
            span,
            NodeId::new(0),
        )],
        span,
    )
}

/// Lower a single-method trait's `impl Self` bodies into free functions
/// (slots reserved by pass 1), recording each in `program.impl_self_methods`
/// so a concrete receiver can dispatch the method statically. Restricted to
/// single-method traits: the flat `impl Self` table gives one body per type,
/// so a multi-method trait has no unambiguous per-method mapping (its
/// conformance still works; only the dispatchable bodies are deferred). An
/// `Expr` / `Block` / `Delegate` branch becomes a dispatchable method; an
/// `unsupported` branch is skipped (it satisfies a bound but is not callable).
/// A branch whose receiver type does not resolve is not dispatchable either,
/// and its reserved slot is written with an explicit error body rather than
/// left holding pass 1's placeholder (CONV-027: every reserved slot is
/// written exactly once).
pub(in crate::hir_builder) fn lower_impl_self_bodies(
    ctx: &mut LowerCtx,
    decl: &TraitDecl,
    trait_id: TypeId,
) {
    if decl.methods.len() != 1 {
        return;
    }
    let method = &decl.methods[0];
    for (idx, branch) in decl.impl_self.iter().enumerate() {
        let TypePattern::Type(recv_ast) = &branch.pattern else {
            continue;
        };
        let body = match &branch.body {
            ImplSelfBody::Block(b) => b.clone(),
            ImplSelfBody::Expr(e) => AstBlock::new(
                vec![Statement::new(
                    StatementKind::Return(Some(e.clone())),
                    branch.span,
                    NodeId::new(0),
                )],
                branch.span,
            ),
            // `Type -> g` delegation desugars to `{ return g(this, <method
            // params>); }`: forward the value-self and the trait method's
            // parameters to the named free function. Lowered through the same
            // value-self path as an inline body, so a wrong arity / return on
            // `g` surfaces as the normal call diagnostic at `branch.span`.
            ImplSelfBody::Delegate(g) => delegate_body(method, g, branch.span),
            // An `unsupported` branch satisfies a bound but produces no
            // dispatchable method.
            ImplSelfBody::Unsupported(_) => continue,
        };
        let receiver = resolve_type(ctx, recv_ast, branch.span);
        let key = naming::impl_self_fn(&decl.name, idx);
        // Pass 1 reserves a slot for every lowerable branch; a key with
        // none is a branch it did not see, and there is no slot to write.
        let Some(fid) = ctx.naming.ids.lookup_function(&key) else {
            continue;
        };
        // The receiver's own diagnostic is already raised. The reserved
        // slot is still written, once, with an explicit error body: a slot
        // the writer skips keeps the placeholder pass 1 put there, and a
        // write-once table cannot tell a placeholder from a body. The
        // branch produces no dispatchable method either way.
        if matches!(receiver, HirType::Error) {
            let mut hir_fn = HirFunction::placeholder(key, branch.span);
            // The body's result carries the `Error`, and the signature does
            // not: `placeholder` returns `Unit`, which every walk over
            // `iter_user_functions` has always been handed, and a return type
            // no analysis has ever seen is a second fault introduced on an
            // error path. The marked body is what says the branch declined.
            hir_fn.body.result = Some(Box::new(ctx.make_error(branch.span, HirType::Error)));
            ctx.program.set_function(fid, hir_fn);
            continue;
        }
        let hir_fn = function::convert_impl_self_method(
            ctx,
            &key,
            receiver.clone(),
            method,
            &body,
            branch.span,
        );
        ctx.program.set_function(fid, hir_fn);
        ctx.program.impl_self_methods.push(ImplSelfMethod {
            trait_id,
            receiver,
            function: fid,
        });
    }
}

/// Lower a `trait` to the shared `HirTypeDef::Trait` representation.
/// Method signatures become the contract; supertraits become `extends`.
/// Default bodies and the `impl Self` table are captured on the AST and
/// consumed by later passes — they do not change the contract surface a
/// conforming type must satisfy.
pub(in crate::hir_builder) fn trait_def(
    ctx: &mut LowerCtx,
    decl: &TraitDecl,
    span: Span,
) -> HirTypeDef {
    let methods = decl
        .methods
        .iter()
        .map(|m| {
            lower_contract_method(
                ctx,
                &m.name,
                &m.params,
                &m.return_type,
                &m.throws,
                m.default_body.is_some(),
                m.span,
            )
        })
        .collect();
    let extends = decl
        .supertraits
        .iter()
        .filter_map(|t| resolve_trait_supertype(ctx, t, span))
        .collect();
    HirTypeDef::Trait {
        name: decl.name.clone(),
        methods,
        extends,
        span,
    }
}

/// Resolve one trait supertype (`trait … : T`) to its `TypeId`. A trait
/// may only extend another trait, so the supertype is admitted into
/// `extends` only when it resolves *positively* to a registered
/// `HirTypeDef::Trait`. Every other shape shares `HirType::User(id)` with
/// a trait — a concrete class, an `enum`, a `struct`, a type alias all
/// resolve to a `User` id (class and trait occupy one id space) — so
/// accepting any `User` would let a non-trait slip into `extends` and be
/// silently dropped by the conformance/dispatch closures (which filter on
/// `HirTypeDef::Trait`), losing the contract with no diagnostic. The id's
/// definition is therefore checked outright and a non-trait is rejected
/// with `trait_extends_non_trait`. An unknown name resolves to
/// `HirType::Error` — `resolve_type` already pushed its own E0014, so it
/// is dropped without a second diagnostic. Stdlib modules drop every
/// non-trait / unresolved parent silently (a sibling-module parent
/// legitimately fails to resolve during single-module sema).
fn resolve_trait_supertype(
    ctx: &mut LowerCtx,
    ty: &axle_ast::AxleType,
    span: Span,
) -> Option<TypeId> {
    match resolve_type(ctx, ty, span) {
        HirType::User(id) if matches!(ctx.program.type_def(id), HirTypeDef::Trait { .. }) => {
            Some(id)
        }
        // `Error` already carries its own diagnostic (E0014 from
        // `resolve_type`) — don't double-report.
        HirType::Error => None,
        // A `User` id that is not a trait (class / enum / struct / alias),
        // or any scalar / composite shape, is not a legal supertype.
        _ => {
            // Silent only where there is provably no table to resolve
            // against — a sibling-module supertype during single-module sema.
            // With the pre-discovery view in hand, a supertype that resolves
            // to something other than a trait is a supertype that is wrong,
            // and dropping it leaves the trait with one fewer contract to
            // satisfy.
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

    use axle_hir::stdlib_metadata::StdlibModule;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn named(name: &str) -> axle_ast::AxleType {
        AxleType::Named {
            name: name.to_string(),
            generic_args: Vec::new(),
            is_dyn: false,
        }
    }

    /// A supertype that resolves to a class rather than a trait, in a stdlib
    /// module that *can* see its siblings, is a supertype that is wrong.
    /// Dropping it leaves the trait with one fewer contract to satisfy, and
    /// every implementer is then checked against the shorter one.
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
