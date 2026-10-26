//! `TraitDecl` → `HirTypeDef::Trait` lowering.
//!
//! A `trait` is the open, named capability contract — the sole such
//! declaration. It lowers to `HirTypeDef::Trait`, the one internal
//! representation the conformance check, vtable build, and dispatch path
//! all share. A trait's default method bodies and its impl blocks are
//! layered on by later passes; the contract (the method signatures) lowers
//! here.

use axle_ast::declaration::{HasGenericParams, TraitDecl, TraitImpl, TraitImplBody, TraitMethod};
use axle_ast::{AxleType, Block};
use axle_diagnostics::Span;
use axle_hir::{
    naming, HirFunction, HirParameter, HirTraitMethod, HirType, HirTypeDef, ImplMethod, TypeId,
};

use super::as_named;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::{self, ImplReceiver};
use crate::hir_builder::types::resolve_type;
use crate::pretty;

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
        has_default: method.default_body.is_some(),
    }
}

/// Lowers one trait's impl blocks. The declaration being lowered and the
/// context every body needs are the carrier's state.
pub(in crate::hir_builder) struct TraitImplLowering<'a> {
    ctx: &'a mut LowerCtx,
    decl: &'a TraitDecl,
    trait_id: TypeId,
}

impl<'a> TraitImplLowering<'a> {
    pub(in crate::hir_builder) fn new(
        ctx: &'a mut LowerCtx,
        decl: &'a TraitDecl,
        trait_id: TypeId,
    ) -> Self {
        Self {
            ctx,
            decl,
            trait_id,
        }
    }

    /// Lower every block and return the targets whose block answers the
    /// whole contract — the types a `<T: Trait>` bound sees as implementers.
    pub(in crate::hir_builder) fn run(&mut self) -> Vec<HirType> {
        let decl = self.decl;
        if !decl.generic_params.is_empty() {
            for (block_idx, block) in decl.impls.iter().enumerate() {
                self.ctx.err(SemanticError::impl_generic_trait_unsupported(
                    &decl.name, block.span,
                ));
                self.write_error_block(block, block_idx);
            }
            return Vec::new();
        }
        let mut targets = Vec::new();
        for (block_idx, block) in decl.impls.iter().enumerate() {
            let Some(target) = self.target(block) else {
                self.write_error_block(block, block_idx);
                continue;
            };
            let duplicates_clause = self.implements_through_clause(&target);
            if targets.contains(&target) || duplicates_clause {
                let name = self.render_type(&target);
                self.ctx
                    .err(SemanticError::impl_duplicate(&name, &decl.name, block.span));
                self.write_error_block(block, block_idx);
                continue;
            }
            if !self.answers_contract(block, &target) {
                self.write_error_block(block, block_idx);
                continue;
            }
            self.lower_block(block, &target, block_idx);
            targets.push(target);
        }
        targets
    }

    /// Resolve a block's target, refusing every shape sema cannot lower.
    fn target(&mut self, block: &TraitImpl) -> Option<HirType> {
        if block.trait_name != self.decl.name {
            self.ctx.err(SemanticError::impl_trait_not_enclosing(
                &block.trait_name,
                &self.decl.name,
                block.span,
            ));
            return None;
        }
        let target = resolve_type(self.ctx, &block.target, block.span);
        if matches!(target, HirType::Error) {
            return None;
        }
        if let HirType::User(id) = target {
            let exception = match self.ctx.program.type_def(id) {
                HirTypeDef::Exception { name, .. } => Some(name.clone()),
                _ => None,
            };
            if let Some(name) = exception {
                self.ctx.err(SemanticError::throwable_implements_trait(
                    &name,
                    &self.decl.name,
                    block.span,
                ));
                return None;
            }
            let concrete = match self.ctx.program.type_def(id) {
                HirTypeDef::Struct { type_params, .. } => type_params.is_empty(),
                HirTypeDef::Enum { .. } => true,
                _ => false,
            };
            if !concrete {
                let name = self.render_type(&target);
                self.ctx
                    .err(SemanticError::impl_target_not_concrete(&name, block.span));
                return None;
            }
            return Some(target);
        }
        if target.is_value_primitive() || matches!(target, HirType::String) {
            return Some(target);
        }
        let name = self.render_type(&target);
        self.ctx
            .err(SemanticError::impl_target_not_concrete(&name, block.span));
        None
    }

    /// `true` when the target already satisfies the trait through its own `:`.
    fn implements_through_clause(&self, target: &HirType) -> bool {
        let HirType::User(id) = target else {
            return false;
        };
        self.ctx
            .program
            .value_type_trait_closure(*id)
            .contains(&self.trait_id)
    }

    /// Every contract method is answered by an arm or a default, every arm
    /// names a contract method, and no method is answered twice.
    fn answers_contract(&mut self, block: &TraitImpl, target: &HirType) -> bool {
        let target_name = self.render_type(target);
        let decl = self.decl;
        let mut ok = true;
        let mut seen: Vec<&str> = Vec::new();
        for arm in &block.methods {
            if decl.methods.iter().all(|m| m.name != arm.name) {
                self.ctx.err(SemanticError::impl_method_unknown(
                    &arm.name,
                    &target_name,
                    &decl.name,
                    arm.span,
                ));
                ok = false;
            }
            if seen.contains(&arm.name.as_str()) {
                self.ctx.err(SemanticError::impl_method_duplicate(
                    &arm.name,
                    &target_name,
                    &decl.name,
                    arm.span,
                ));
                ok = false;
            } else {
                seen.push(arm.name.as_str());
            }
        }
        for method in block.unanswered(&decl.methods) {
            if method.default_body.is_none() {
                self.ctx.err(SemanticError::impl_method_missing(
                    &method.name,
                    &target_name,
                    &decl.name,
                    method.span,
                ));
                ok = false;
            }
        }
        ok
    }

    /// Lower one arm per contract method, explicit arms first so a default
    /// body may call one, then the omitted defaults.
    fn lower_block(&mut self, block: &TraitImpl, target: &HirType, block_idx: usize) {
        let decl = self.decl;
        for method in &decl.methods {
            if let Some(arm) = block.arm(&method.name) {
                self.lower_arm(target, method, &arm.body, arm.span, block_idx);
            }
        }
        for method in block.unanswered(&decl.methods) {
            let Some(default) = &method.default_body else {
                continue;
            };
            let key = naming::impl_method_fn(&decl.name, &method.name, block_idx);
            self.lower_body(target, method, &key, default, method.span);
        }
    }

    fn lower_arm(
        &mut self,
        target: &HirType,
        method: &TraitMethod,
        body: &TraitImplBody,
        span: Span,
        block_idx: usize,
    ) {
        let key = naming::impl_method_fn(&self.decl.name, &method.name, block_idx);
        match body.as_block(span) {
            Some(body) => self.lower_body(target, method, &key, &body, span),
            None => self.write_error(key, span),
        }
    }

    fn lower_body(
        &mut self,
        target: &HirType,
        method: &TraitMethod,
        key: &str,
        body: &Block,
        span: Span,
    ) {
        let Some(fid) = self.ctx.naming.ids.lookup_function(key) else {
            return;
        };
        let hir_fn =
            function::convert_impl_method(self.ctx, key, self.receiver(target), method, body, span);
        self.ctx.program.set_function(fid, hir_fn);
        self.ctx.program.record_impl_method(ImplMethod {
            trait_id: self.trait_id,
            receiver: target.clone(),
            method: method.name.clone(),
            function: fid,
        });
    }

    /// Write the reserved slots of a block that could not be lowered, so the
    /// write-once table never keeps pass 1's placeholder.
    fn write_error_block(&mut self, block: &TraitImpl, block_idx: usize) {
        let decl = self.decl;
        for (name, span) in block.reserved_methods(&decl.methods) {
            let key = naming::impl_method_fn(&decl.name, name, block_idx);
            self.write_error(key, span);
        }
    }

    fn write_error(&mut self, key: String, span: Span) {
        let Some(fid) = self.ctx.naming.ids.lookup_function(&key) else {
            return;
        };
        let mut hir_fn = HirFunction::placeholder(key, span);
        hir_fn.body.result = Some(Box::new(self.ctx.make_error(span, HirType::Error)));
        self.ctx.program.set_function(fid, hir_fn);
    }

    /// A struct takes `self` by pointer; every other target by value.
    fn receiver(&self, target: &HirType) -> ImplReceiver {
        match target {
            HirType::User(id)
                if matches!(self.ctx.program.type_def(*id), HirTypeDef::Struct { .. }) =>
            {
                ImplReceiver::Pointer(*id)
            }
            _ => ImplReceiver::Value(target.clone()),
        }
    }

    fn render_type(&self, ty: &HirType) -> String {
        pretty::pretty_type(&self.ctx.program.types, ty)
    }
}

/// Lower a `trait` to the shared `HirTypeDef::Trait` representation.
/// Method signatures become the contract; supertraits become `extends`.
/// Default bodies and the impl blocks are captured on the AST and
/// consumed by `TraitImplLowering` — they do not change the contract surface
/// a conforming type must satisfy.
pub(in crate::hir_builder) fn trait_def(
    ctx: &mut LowerCtx,
    decl: &TraitDecl,
    span: Span,
) -> HirTypeDef {
    let methods = decl
        .methods
        .iter()
        .map(|m| lower_contract_method(ctx, m))
        .collect();
    let extends = decl
        .supertraits
        .iter()
        .filter_map(|t| resolve_trait_supertype(ctx, t, span))
        .collect();
    HirTypeDef::Trait {
        name: decl.name.clone(),
        type_params: decl.generic_param_names(),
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
        // A supertrait edge records no arguments: the applied form names the
        // same declaration as the bare one.
        HirType::TraitObject { trait_id, .. } => Some(trait_id),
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
