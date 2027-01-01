//! Hover on an expression: what it is, what it calls, what it costs.

use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirFunction;

use crate::signature_help::builtin_signature;

use super::card::Card;
use super::hover_docs::DocCtx;
use super::memory::Binding;
use super::operations::Operation;
use super::render;

impl DocCtx<'_> {
    /// The card of `expr`, read inside `enclosing`. `expected` describes the
    /// parameter it fills, when it is an argument. `None` for a literal nothing
    /// more can be said of.
    pub(super) fn expression_card(
        &self,
        expr: &HirExpr,
        enclosing: Option<&HirFunction>,
        offset: u32,
        expected: Option<String>,
    ) -> Option<Card> {
        if expr.as_literal().is_some() {
            return expected.map(Card::of_markdown);
        }
        // What the compiler could not resolve has an error of its own, which says
        // why; a card of its placeholder type would say nothing.
        if expr.ty.contains_error() || matches!(expr.kind, HirExprKind::Error) {
            return None;
        }
        let card = self
            .operation_card(expr, offset)
            .unwrap_or_else(|| self.value_card(expr));
        let memory = Binding::read_by(&expr.kind)
            .zip(enclosing)
            .and_then(|(binding, function)| binding.memory_section(function));
        Some(
            card.with_section(self.waiting_section_of(expr))
                .with_section(memory)
                .with_section(expected),
        )
    }

    /// A call or a method the compiler answers itself, which no declaration
    /// describes.
    fn operation_card(&self, expr: &HirExpr, offset: u32) -> Option<Card> {
        let written = self.word_at(offset).unwrap_or_default();
        let operation = Operation::of(self.hir(), expr, written)?;
        Some(Card::of_code(&operation.signature).with_section(Some(operation.description)))
    }

    fn value_card(&self, expr: &HirExpr) -> Card {
        let card = match self.callee_signature(expr) {
            Some(signature) => Card::of_code(&signature),
            None => Card::of_code(&render::render_type(self.hir(), &expr.ty))
                .with_role(&self.describe_kind(&expr.kind)),
        };
        card.with_section(self.doc_of_expression(expr))
    }

    /// The doc of what `expr` names. A value shows the one of its type when it has
    /// none; a call does not, for the type it returns is not what was called.
    fn doc_of_expression(&self, expr: &HirExpr) -> Option<String> {
        let own = self.user_doc(expr).or_else(|| self.stdlib_doc(expr));
        match &expr.kind {
            HirExprKind::Call(_) => own,
            _ => own.or_else(|| self.doc_of_type(&expr.ty)),
        }
    }

    fn waiting_section_of(&self, expr: &HirExpr) -> Option<String> {
        match &expr.kind {
            HirExprKind::Spawn(spawn) => self.launch_section(spawn),
            HirExprKind::Call(call) => {
                let callee = self.hir().resolve_call_fid(&call.target)?;
                self.wait_section(self.hir().try_function(callee)?)
            }
            _ => None,
        }
    }

    /// The signature of the function a call invokes; `None` for an expression
    /// that calls none by name.
    fn callee_signature(&self, expr: &HirExpr) -> Option<String> {
        let HirExprKind::Call(call) = &expr.kind else {
            return None;
        };
        match &call.target {
            HirCallTarget::Function(id) => {
                Some(self.free_call_signature(call, self.hir().try_function(*id)?))
            }
            HirCallTarget::Method { class, method } => {
                let method = self.hir().resolve_method(*class, *method)?;
                Some(self.signature_of(method))
            }
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => {
                let method = self.hir().trait_method_at(*trait_id, *method_index)?;
                Some(render::contract_signature(self.hir(), method))
            }
            HirCallTarget::Builtin(id) => builtin_signature(*id),
            HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }

    /// The signature of a free function in the form its call has: under the name
    /// the author wrote, not the symbol a library function links to.
    fn free_call_signature(&self, call: &HirCallExpr, function: &HirFunction) -> String {
        let hir = self.hir();
        let Some(name) = self.text_at(call.callee_span) else {
            return self.signature_of(function);
        };
        if function.kind != HirFunctionKind::Free || function.receiver_param().is_some() {
            return self.signature_of(function);
        }

        let labels = render::param_labels(hir, function);
        // `text.byteAt(i)` hands `text` to a library function as its first argument.
        match function.params.first() {
            Some(receiver) if self.follows_a_dot(call.callee_span) => {
                let receiver = render::render_type(hir, &receiver.ty);
                render::signature_named(hir, function, &format!("{receiver}.{name}"), &labels[1..])
            }
            Some(_) | None => render::signature_named(hir, function, name, &labels),
        }
    }
}
