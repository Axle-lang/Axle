//! Per-expression colouring — maps each `HirExprKind` to its legend token.
//!
//! These are the *use* sites (a local read, a call, a field access). Their
//! kind is read straight off the resolved HIR: a `Local` is a variable, a
//! `Call` whose target is a `Method` is a method, a `Global` read is a
//! read-only binding. The recursive walker drives each sub-expression here
//! independently, so an argument is never painted in its callee's colour.

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};

use super::collector::TokenCollector;
use super::legend::{Mod, Tok};

/// Colour the token(s) for one expression node. Descent into children is
/// done by the collector's `walk_hir_expr`, not here.
pub(super) fn color_expr(c: &mut TokenCollector, expr: &HirExpr) {
    match &expr.kind {
        HirExprKind::Local(id) => {
            let mods = c.bindings.local_modifiers(*id);
            c.push_mod(expr.span, Tok::Variable, mods)
        }
        HirExprKind::Param(id) => {
            let mods = c.bindings.param_modifiers(*id);
            c.push_mod(expr.span, Tok::Parameter, mods)
        }
        // A global read materialises a compile-time constant — flag it
        // read-only so the theme can distinguish it from a mutable local.
        HirExprKind::Global(_) => c.push_mod(expr.span, Tok::Variable, Mod::Readonly.bit()),
        HirExprKind::Field(_) | HirExprKind::SafeField(_) => c.push_field(expr.span, Tok::Property),
        HirExprKind::Call(call) => match call.target {
            HirCallTarget::Function(_)
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. } => c.push_callee(call.callee_span, Tok::Function),
            HirCallTarget::Method { .. } | HirCallTarget::TraitMethod { .. } => {
                c.push_callee(call.callee_span, Tok::Method)
            }
            HirCallTarget::Constructor(class) => c.push(call.callee_span, c.type_token_for(class)),
            HirCallTarget::Indirect(_) | HirCallTarget::Import(_) => {}
        },
        HirExprKind::StringLiteral(_) | HirExprKind::CharLiteral(_) => {
            c.push(expr.span, Tok::String)
        }
        HirExprKind::IntLiteral(_) | HirExprKind::FloatLiteral(_) => c.push(expr.span, Tok::Number),
        HirExprKind::BoolLiteral(_) => c.push(expr.span, Tok::Boolean),
        HirExprKind::NullLiteral => c.push(expr.span, Tok::NullLiteral),
        HirExprKind::SelfExpr => c.push(expr.span, Tok::SelfKeyword),
        HirExprKind::StructInit(s) => c.push(s.name_span, c.type_token_for(s.ty)),
        HirExprKind::ScopedPath { namespace, .. } => c.push_scoped_path(expr.span, *namespace),
        // The receiver and any sub-expressions colour themselves through
        // the recursive walk; the remaining kinds carry no identifier span
        // of their own that the TextMate grammar doesn't already cover
        // (operators, keywords, casts).
        _ => {}
    }
}
