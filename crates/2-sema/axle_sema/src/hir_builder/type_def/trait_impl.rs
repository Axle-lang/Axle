//! `impl Type : Trait { method => body }` blocks → free functions.
//!
//! Pipeline role: pass 3, per trait, after pass 1 reserved one function slot
//! per callable arm and per omitted default (`preregister_ids::on_trait`).
//! A block is validated as a whole — header, target, arms, duplicates — and is
//! either lowered completely or refused completely: a refused block writes an
//! error body into every slot it reserved, so the write-once function table
//! never keeps pass 1's placeholder.
//!
//! "Who was first" questions (a target equipped twice, a method answered
//! twice) go through `axle_sema_kernel::claim::ClaimTable`, the same
//! mechanism `hir_checks::impl_method_ambiguity` uses across traits.
//!
//! Exit invariant: every lowered arm has a row in `program.impl_methods`; the
//! returned targets are exactly those whose block answers the whole contract.

use axle_ast::declaration::{ReservedSlot, TraitDecl, TraitImpl, TraitImplBody, TraitMethod};
use axle_ast::Block;
use axle_diagnostics::Span;
use axle_hir::{naming, HirFunction, HirType, HirTypeDef, ImplMethod, TypeId};
use axle_sema_kernel::claim::ClaimTable;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::function::{self, ImplReceiver};
use crate::hir_builder::types::resolve_type;
use crate::pretty;

/// Lowers one trait's impl blocks. The declaration being lowered and the
/// context every body needs are the carrier's state.
pub(in crate::hir_builder) struct TraitImplLowering<'a> {
    pub(in crate::hir_builder) ctx: &'a mut LowerCtx,
    pub(in crate::hir_builder) decl: &'a TraitDecl,
    pub(in crate::hir_builder) trait_id: TypeId,
}

impl TraitImplLowering<'_> {
    /// Lower every block and return the targets whose block answers the
    /// whole contract — the types a `<T: Trait>` bound sees as implementers.
    ///
    /// Every valid block records its rows first, then lowers its bodies: an
    /// arm may call an arm of the same block (or itself) whatever the contract
    /// order, and a call in one block reaches another block's arm.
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
        let mut equipped: ClaimTable<HirType, usize> = ClaimTable::new();
        let mut valid: Vec<(usize, HirType)> = Vec::new();
        for (block_idx, block) in decl.impls.iter().enumerate() {
            let Some(target) = self.target(block) else {
                self.write_error_block(block, block_idx);
                continue;
            };
            if !equipped.claim(target.clone(), block_idx).is_granted() {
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
            self.record_rows(block, &target, block_idx);
            valid.push((block_idx, target));
        }
        let mut targets = Vec::new();
        for (block_idx, target) in valid {
            let block = &decl.impls[block_idx];
            self.lower_block(block, &target, block_idx);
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
        if let Some(id) = target.peel_class_id() {
            return self.nominal_target(id, target, block.span);
        }
        if target.is_value_primitive() || matches!(target, HirType::String) {
            return Some(target);
        }
        self.refuse_target(&target, block.span);
        None
    }

    /// A struct or enum named bare is a target; an exception, a class, a trait
    /// or a wrapped shape is not.
    fn nominal_target(&mut self, id: TypeId, target: HirType, span: Span) -> Option<HirType> {
        let bare = matches!(target, HirType::User(_));
        match self.ctx.program.type_def(id) {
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

    /// Every contract method is answered by an arm or a default, every arm
    /// names a contract method, and no method is answered twice.
    fn answers_contract(&mut self, block: &TraitImpl, target: &HirType) -> bool {
        let target_name = self.render_type(target);
        let decl = self.decl;
        let mut ok = true;
        let mut answered: ClaimTable<&str, usize> = ClaimTable::new();
        for (arm_idx, arm) in block.methods.iter().enumerate() {
            if decl.methods.iter().all(|m| m.name != arm.name) {
                self.ctx.err(SemanticError::impl_method_unknown(
                    &arm.name,
                    &target_name,
                    &decl.name,
                    arm.span,
                ));
                ok = false;
            }
            if !answered.claim(arm.name.as_str(), arm_idx).is_granted() {
                self.ctx.err(SemanticError::impl_method_duplicate(
                    &arm.name,
                    &target_name,
                    &decl.name,
                    arm.span,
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

    /// Record every callable arm's row before any body is lowered. An
    /// `unsupported` arm has no slot and no row; an omitted default records
    /// one for the target.
    fn record_rows(&mut self, block: &TraitImpl, target: &HirType, block_idx: usize) {
        let decl = self.decl;
        for method in &decl.methods {
            let callable = match block.arm(&method.name) {
                Some(arm) => !matches!(arm.body, TraitImplBody::Unsupported(_)),
                None => method.default_body.is_some(),
            };
            if !callable {
                continue;
            }
            let key = naming::impl_method_fn(&decl.name, &method.name, block_idx);
            let Some(fid) = self.ctx.naming.ids.lookup_function(&key) else {
                continue;
            };
            self.ctx.program.record_impl_method(ImplMethod {
                trait_id: self.trait_id,
                receiver: target.clone(),
                method: method.name.clone(),
                function: fid,
            });
        }
    }

    /// Lower one arm per contract method, explicit arms first so a default
    /// body may call one, then the omitted defaults. The rows already exist.
    fn lower_block(&mut self, block: &TraitImpl, target: &HirType, block_idx: usize) {
        let decl = self.decl;
        for method in &decl.methods {
            let Some(arm) = block.arm(&method.name) else {
                continue;
            };
            if let Some(body) = arm.body.as_block(arm.span) {
                let key = naming::impl_method_fn(&decl.name, &method.name, block_idx);
                self.lower_body(target, method, &key, &body, arm.span);
            }
        }
        for method in block.unanswered(&decl.methods) {
            let Some(default) = &method.default_body else {
                continue;
            };
            let key = naming::impl_method_fn(&decl.name, &method.name, block_idx);
            self.lower_body(target, method, &key, default, block.span);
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
