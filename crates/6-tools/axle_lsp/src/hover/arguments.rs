//! Argument-aware hover support.
//!
//! When the cursor sits inside a call's argument, hover surfaces what the
//! callee *expects* in that slot — the parameter's `name: Type` plus its
//! `@param` description — built from the same call resolution the
//! signature-help handler uses. A pure literal argument is suppressed in
//! favour of this block; a richer argument keeps its own hover and appends
//! it.
//!
//! Entry invariant: a cursor offset into the open document.
//! Exit invariant: the parameter block as Markdown, or `None` when the
//! cursor isn't inside a resolvable argument.

use axle_hir::expr::HirExprKind;

use crate::hover::hover_docs::DocCtx;
use crate::hover::render;
use crate::signature_help;
use crate::signature_help::call_site::{CallArguments, UserArgIndex};

/// Whether `kind` is a bare literal value — the expressions whose hover
/// carries no information beyond the type already shown elsewhere, so they
/// are suppressed unless they fill a call argument.
pub(super) fn is_pure_literal(kind: &HirExprKind) -> bool {
    use HirExprKind::*;
    matches!(
        kind,
        IntLiteral(_)
            | FloatLiteral(_)
            | BoolLiteral(_)
            | CharLiteral(_)
            | StringLiteral(_)
            | NullLiteral
    )
}

impl DocCtx<'_> {
    /// The "expected parameter" Markdown block for the argument under the
    /// cursor: a code fence with the parameter's `name: Type`, followed by its
    /// `@param` description when the callee is declared in this document.
    /// `None` when the cursor isn't genuinely inside a resolvable argument
    /// (the comma/whitespace fallback index doesn't earn a block — only a
    /// cursor contained in an `args[i]` span does).
    pub(super) fn expected_param_block(&self, rope: &ropey::Rope, offset: u32) -> Option<String> {
        let hir = self.hir;
        let source = self.active;
        let (call, index) = signature_help::enclosing_argument(hir, rope, source, offset)?;
        let arg = CallArguments::of(&call).get(index)?;
        if !arg.span.contains(source, offset) {
            return None;
        }
        let callee = signature_help::resolve_callee(&call, hir)?;
        let label = render::param_labels(hir, callee)
            .into_iter()
            .nth(index.slot)?;
        let mut block = format!("```axle\n{label}\n```");
        if callee.span.source() == source {
            if let Some(desc) = self.param_description(callee, index) {
                block.push_str("\n\n");
                block.push_str(&desc);
            }
        }
        Some(block)
    }

    /// The `@param` description bound to the callee's parameter at `idx`,
    /// looked up by the parameter's raw name. `None` when the slot carries no
    /// documented description.
    fn param_description(
        &self,
        callee: &axle_hir::program::HirFunction,
        index: UserArgIndex,
    ) -> Option<String> {
        let name = render::param_names(self.hir, callee)
            .into_iter()
            .nth(index.slot)?;
        let (_, desc) = self
            .comments
            .params_for(self.src_text, callee.span.start())
            .into_iter()
            .find(|(n, _)| *n == name)?;
        let desc = desc.trim();
        (!desc.is_empty()).then(|| desc.to_string())
    }
}
