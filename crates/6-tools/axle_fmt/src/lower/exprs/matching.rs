//! `match type` lowering.
//!
//! The compile-time type switch `match type <T> { Pattern => body, … }` is
//! reconstructed arm-by-arm from the AST (the value `match` lives in the
//! parent module). Rebuilding — rather than slicing the source verbatim —
//! is what lets a nested switch re-indent correctly and keeps the
//! formatting idempotent, since the AST stores no layout.

use axle_ast::declaration::TypePattern;
use axle_ast::expression::{MatchTypeArm, MatchTypeBody};
use axle_ast::types::AxleType;

use super::lower_expr;
use crate::doc::Doc;
use crate::lower::decls::types::{type_str, TypeList};
use crate::lower::LowerCtx;

/// A `match type <T> { Pattern => body, … }` compile-time type switch,
/// reconstructed arm-by-arm so a nested switch re-indents correctly.
pub(super) fn match_type_expr(
    cx: &mut LowerCtx,
    scrutinee: &AxleType,
    arms: &[MatchTypeArm],
) -> Doc {
    let mut arm_docs: Vec<Doc> = Vec::new();
    for arm in arms {
        let body = match &arm.body {
            MatchTypeBody::Expr(e) => lower_expr(cx, e),
            MatchTypeBody::Unsupported(msg) => Doc::text(format!("unsupported {msg:?}")),
        };
        arm_docs.push(Doc::concat(vec![
            type_pattern(&arm.pattern),
            Doc::text(" => "),
            body,
            Doc::text(","),
        ]));
    }
    Doc::concat(vec![
        Doc::text(format!("match type {} {{", type_str(scrutinee))),
        Doc::concat(vec![Doc::HardLine, Doc::join(arm_docs, Doc::HardLine)]).indent(),
        Doc::HardLine,
        Doc::text("}"),
    ])
}

/// One `match type` arm pattern: an exact type, the `_` catch-all, or a
/// bound-guarded blanket `_ where Self: A + B`.
fn type_pattern(p: &TypePattern) -> Doc {
    match p {
        TypePattern::Type(t) => Doc::text(type_str(t)),
        TypePattern::AnyOf(types) => Doc::text(types.spellings().join(" | ")),
        TypePattern::Wildcard => Doc::text("_"),
        TypePattern::WildcardWhere(bounds) => {
            Doc::text(format!("_ where Self: {}", bounds.spellings().join(" + ")))
        }
    }
}
