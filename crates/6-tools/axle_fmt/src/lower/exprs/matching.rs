//! `match type` lowering.
//!
//! The compile-time type switch `match type <T> { Pattern => body, … }` is
//! reconstructed arm-by-arm from the AST (the value `match` lives in the
//! parent module). Rebuilding — rather than slicing the source verbatim —
//! is what lets a nested switch re-indent correctly and keeps the
//! formatting idempotent, since the AST stores no layout.

use axle_ast::{AxleType, MatchTypeArm, MatchTypeBody, TypePattern};

use super::lower_expr;
use crate::doc::{concat, indent, join, text, Doc};
use crate::lower::types::type_str;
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
            MatchTypeBody::Unsupported(msg) => text(format!("unsupported {msg:?}")),
        };
        arm_docs.push(concat(vec![
            type_pattern(&arm.pattern),
            text(" => "),
            body,
            text(","),
        ]));
    }
    concat(vec![
        text(format!("match type {} {{", type_str(scrutinee))),
        indent(concat(vec![Doc::HardLine, join(arm_docs, Doc::HardLine)])),
        Doc::HardLine,
        text("}"),
    ])
}

/// One `match type` arm pattern: an exact type, the `_` catch-all, or a
/// bound-guarded blanket `_ where Self: A + B`.
fn type_pattern(p: &TypePattern) -> Doc {
    match p {
        TypePattern::Type(t) => text(type_str(t)),
        TypePattern::AnyOf(types) => {
            let ts: Vec<String> = types.iter().map(type_str).collect();
            text(ts.join(" | "))
        }
        TypePattern::Wildcard => text("_"),
        TypePattern::WildcardWhere(bounds) => {
            let bs: Vec<String> = bounds.iter().map(type_str).collect();
            text(format!("_ where Self: {}", bs.join(" + ")))
        }
    }
}
