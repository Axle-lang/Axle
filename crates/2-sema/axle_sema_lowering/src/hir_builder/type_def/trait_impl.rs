//! `impl Trait for Type { fn … }` blocks → free functions.
//!
//! Pipeline role: pass 3, per trait, after pass 1 reserved one function slot
//! per callable method and per omitted default (`preregister_ids::on_trait`).
//! The blocks of a trait are the module-level ones naming it, gathered by
//! `pre_passes::impl_index`. A block is validated as a whole — target, methods,
//! signatures, duplicates — and is either lowered completely or refused
//! completely: a refused block writes an error body into every slot it
//! reserved, so the write-once function table never keeps pass 1's placeholder.
//!
//! "Who was first" questions (a target equipped twice, a method written twice)
//! go through `axle_sema_kernel::claim::ClaimTable`. Two traits giving one type
//! a method of the same name are both lowered: only a bare call naming neither
//! is ambiguous, and it is refused where it is written
//! (`calls::traits::trait_fallback::try_impl_method`).
//!
//! Exit invariant: every lowered method has a row in `program.impl_methods`;
//! the returned targets are exactly those whose block answers the whole
//! contract.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::{
    Parameter, ReservedSlot, TraitDecl, TraitImpl, TraitImplBody, TraitImplMethod, TraitMethod,
};
use axle_ast::statement::Block;
use axle_ast::types::AxleType;

use axle_hir::program::{HirFunction, HirTypeDef, ImplMethod};

use axle_sema_kernel::claim::ClaimTable;

use axle_hir::pretty;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::{self, ImplReceiver};
use crate::hir_builder::types::resolve_type;

/// Lowers one trait's impl blocks. The declaration, its blocks and the context
/// every body needs are the carrier's state.
pub(in crate::hir_builder) struct TraitImplLowering<'a> {
    pub(in crate::hir_builder) ctx: &'a mut LowerCtx,
    pub(in crate::hir_builder) decl: &'a TraitDecl,
    pub(in crate::hir_builder) trait_id: TypeId,
    /// The module-level blocks naming this trait, in source order.
    pub(in crate::hir_builder) impls: &'a [&'a TraitImpl],
    /// The types the unit declares, which name their traits in their own
    /// header and so are never the target of a block.
    pub(in crate::hir_builder) declared_here: &'a HashSet<&'a str>,
}

impl TraitImplLowering<'_> {
    /// Lower every block and return the targets whose block answers the
    /// whole contract — the types a `<T: Trait>` bound sees as implementers.
    ///
    /// Every valid block records its rows first, then lowers its bodies: a
    /// method may call a method of the same block (or itself) whatever the
    /// contract order, and a call in one block reaches another block's method.
    pub(in crate::hir_builder) fn run(&mut self) -> Vec<HirType> {
        let impls = self.impls;
        if !self.decl.generic_params.is_empty() {
            for (block_idx, block) in impls.iter().enumerate() {
                self.ctx.err(SemanticError::impl_generic_trait_unsupported(
                    &self.decl.name,
                    block.span,
                ));
                self.write_error_block(block, block_idx);
            }
            return Vec::new();
        }
        let mut equipped: ClaimTable<HirType, usize> = ClaimTable::new();
        let mut valid: Vec<(usize, HirType)> = Vec::new();
        for (block_idx, block) in impls.iter().enumerate() {
            let Some(target) = self.target(block) else {
                self.write_error_block(block, block_idx);
                continue;
            };
            if !equipped.claim(target.clone(), block_idx).is_granted() {
                let name = self.render_type(&target);
                self.ctx.err(SemanticError::impl_duplicate(
                    &name,
                    &self.decl.name,
                    block.span,
                ));
                self.write_error_block(block, block_idx);
                continue;
            }
            if !self.answers_contract(block, &target) {
                self.write_error_block(block, block_idx);
                continue;
            }
            self.record_rows(block, &target, block_idx);
            valid.push((block_idx, target));
        }
        let mut targets = Vec::new();
        for (block_idx, target) in valid {
            self.lower_block(impls[block_idx], &target, block_idx);
            targets.push(target);
        }
        targets
    }

    /// Resolve a block's target, refusing every shape sema cannot lower.
    ///
    /// Only the *kind* of a nominal target is read here: a type declared below
    /// the trait is still a reservation whose contents are empty, so what
    /// needs its resolved definition (a generic template, a `: Trait` clause
    /// naming the same trait) is `hir_checks::impl_target_shape`'s.
    fn target(&mut self, block: &TraitImpl) -> Option<HirType> {
        if block.applies_type_arguments() {
            self.ctx.err(SemanticError::impl_generic_trait_unsupported(
                &self.decl.name,
                block.span,
            ));
            return None;
        }
        let target = resolve_type(self.ctx, &block.target, block.span);
        if matches!(target, HirType::Error) {
            return None;
        }
        if let Some(id) = target.peel_class_id() {
            return self.nominal_target(id, target, block.span);
        }
        if target.is_value_primitive() || matches!(target, HirType::String) {
            return Some(target);
        }
        self.refuse_target(&target, block.span);
        None
    }

    /// A struct or enum declared elsewhere and named bare is a target; one the
    /// unit declares names its traits in its own header, and an exception, a
    /// class, a trait or a wrapped shape is never one.
    fn nominal_target(&mut self, id: TypeId, target: HirType, span: Span) -> Option<HirType> {
        let bare = matches!(target, HirType::User(_));
        match self.ctx.program.type_def(id) {
            HirTypeDef::Struct { name, .. } | HirTypeDef::Enum { name, .. }
                if bare && self.declared_here.contains(name.as_str()) =>
            {
                let name = name.clone();
                self.ctx.err(SemanticError::impl_target_declared_here(
                    &name,
                    &self.decl.name,
                    span,
                ));
                None
            }
            HirTypeDef::Struct { .. } | HirTypeDef::Enum { .. } if bare => Some(target),
            HirTypeDef::Exception { name, .. } => {
                let name = name.clone();
                self.ctx.err(SemanticError::throwable_implements_trait(
                    &name,
                    &self.decl.name,
                    span,
                ));
                None
            }
            _ => {
                self.refuse_target(&target, span);
                None
            }
        }
    }

    fn refuse_target(&mut self, target: &HirType, span: Span) {
        let name = self.render_type(target);
        self.ctx
            .err(SemanticError::impl_target_not_concrete(&name, span));
    }

    /// Every contract method is answered by a method or a default, every
    /// method names a contract method with the contract's signature, and no
    /// method is written twice.
    fn answers_contract(&mut self, block: &TraitImpl, target: &HirType) -> bool {
        let target_name = self.render_type(target);
        let decl = self.decl;
        let mut ok = true;
        let mut answered: ClaimTable<&str, usize> = ClaimTable::new();
        for (method_idx, method) in block.methods.iter().enumerate() {
            let Some(contract) = decl.methods.iter().find(|m| m.name == method.name) else {
                self.ctx.err(SemanticError::impl_method_unknown(
                    &method.name,
                    &target_name,
                    &decl.name,
                    method.span,
                ));
                ok = false;
                continue;
            };
            if !answered
                .claim(method.name.as_str(), method_idx)
                .is_granted()
            {
                self.ctx.err(SemanticError::impl_method_duplicate(
                    &method.name,
                    &target_name,
                    &decl.name,
                    method.span,
                ));
                ok = false;
            }
            if !self.signature_matches(method, contract) {
                self.ctx.err(SemanticError::trait_method_signature_mismatch(
                    &target_name,
                    &decl.name,
                    &method.name,
                    method.span,
                ));
                ok = false;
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

    /// Whether `written` states the contract's signature: the same parameter
    /// types in order, ownership each parameter's body honours, the same return
    /// type. Parameter names are the author's own.
    fn signature_matches(&mut self, written: &TraitImplMethod, contract: &TraitMethod) -> bool {
        if written.params.len() != contract.params.len() {
            return false;
        }
        let span = written.span;
        let params_agree = written.params.iter().zip(&contract.params).all(|(w, c)| {
            self.same_type(&w.param_type, &c.param_type, span) && self.parameter_honours(w, c, span)
        });
        params_agree && self.same_type(&written.return_type, &contract.return_type, span)
    }

    /// Whether `written`'s ownership honours the contract's, by the rule the
    /// structural check of a class applies (`parameter_honours_contract`).
    ///
    /// The receiver names no type, so it has no convention to compare and must
    /// match exactly.
    fn parameter_honours(&mut self, written: &Parameter, contract: &Parameter, span: Span) -> bool {
        if written.ownership == contract.ownership {
            return true;
        }
        if matches!(contract.param_type, AxleType::Inferred) {
            return false;
        }
        let ty = resolve_type(self.ctx, &contract.param_type, span);
        self.ctx
            .program
            .parameter_honours_contract(written.ownership, contract.ownership, &ty)
    }

    /// Whether two written types name the same type. The receiver's `self`
    /// carries no written type on either side.
    fn same_type(&mut self, written: &AxleType, contract: &AxleType, span: Span) -> bool {
        match (written, contract) {
            (AxleType::Inferred, AxleType::Inferred) => true,
            (AxleType::Inferred, _) | (_, AxleType::Inferred) => false,
            _ => resolve_type(self.ctx, written, span) == resolve_type(self.ctx, contract, span),
        }
    }

    /// Record every callable method's row before any body is lowered. An
    /// `unsupported` method has no slot and no row; an omitted default records
    /// one for the target.
    fn record_rows(&mut self, block: &TraitImpl, target: &HirType, block_idx: usize) {
        let decl = self.decl;
        for contract in &decl.methods {
            let callable = match block.method(&contract.name) {
                Some(method) => matches!(method.body, TraitImplBody::Block(_)),
                None => contract.default_body.is_some(),
            };
            if !callable {
                continue;
            }
            let key = naming::impl_method_fn(&decl.name, &contract.name, block_idx);
            let Some(fid) = self.ctx.naming.ids.lookup_function(&key) else {
                continue;
            };
            self.ctx.program.record_impl_method(ImplMethod {
                trait_id: self.trait_id,
                receiver: target.clone(),
                method: contract.name.clone(),
                function: fid,
            });
        }
    }

    /// Lower one body per contract method, the written methods first so a
    /// default body may call one, then the omitted defaults. The rows already
    /// exist.
    fn lower_block(&mut self, block: &TraitImpl, target: &HirType, block_idx: usize) {
        let decl = self.decl;
        for contract in &decl.methods {
            let Some(method) = block.method(&contract.name) else {
                continue;
            };
            if let TraitImplBody::Block(body) = &method.body {
                let key = naming::impl_method_fn(&decl.name, &contract.name, block_idx);
                self.lower_body(target, &method.signature(), &key, body, method.span);
            }
        }
        for contract in block.unanswered(&decl.methods) {
            let Some(default) = &contract.default_body else {
                continue;
            };
            let key = naming::impl_method_fn(&decl.name, &contract.name, block_idx);
            self.lower_body(target, contract, &key, default, block.span);
        }
    }

    fn lower_body(
        &mut self,
        target: &HirType,
        signature: &TraitMethod,
        key: &str,
        body: &Block,
        span: Span,
    ) {
        let Some(fid) = self.ctx.naming.ids.lookup_function(key) else {
            return;
        };
        let receiver = self.receiver(target);
        let hir_fn = function::convert_impl_method(self.ctx, key, receiver, signature, body, span);
        self.ctx.program.set_function(fid, hir_fn);
    }

    /// Write the reserved slots of a block that could not be lowered, so the
    /// write-once table never keeps pass 1's placeholder.
    fn write_error_block(&mut self, block: &TraitImpl, block_idx: usize) {
        let decl = self.decl;
        for ReservedSlot { name, span } in block.reserved_methods(&decl.methods) {
            let key = naming::impl_method_fn(&decl.name, name, block_idx);
            let Some(fid) = self.ctx.naming.ids.lookup_function(&key) else {
                continue;
            };
            let mut hir_fn = HirFunction::placeholder(key, span);
            hir_fn.body.result = Some(Box::new(self.ctx.make_error(span, HirType::Error)));
            self.ctx.program.set_function(fid, hir_fn);
        }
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
