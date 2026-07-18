//! Match-pattern lowering.
//!
//! Split out of the expression dispatcher so the latter stays under the
//! file-size cap: a pattern is its own small grammar (variants, literals,
//! ranges, or-patterns, struct shapes) that only borrows [`lower_expr`] for
//! the expressions embedded in literal and range patterns.

use crate::doc::{concat, join, text, Doc};
use crate::lower::LowerCtx;
use axle_ast::Pattern;

use super::lower_expr;

/// Lower a match pattern to a document.
pub(super) fn lower_pattern(cx: &mut LowerCtx, pat: &Pattern) -> Doc {
    match pat {
        Pattern::Variant { name, bindings } => {
            if bindings.is_empty() {
                text(name.clone())
            } else {
                text(format!("{}({})", name, bindings.join(", ")))
            }
        }
        Pattern::Literal(e) => lower_expr(cx, e),
        Pattern::Binding(name) => text(name.clone()),
        Pattern::Wildcard => text("_"),
        Pattern::Or(pats) => {
            let docs: Vec<Doc> = pats.iter().map(|p| lower_pattern(cx, p)).collect();
            join(docs, text(" | "))
        }
        Pattern::Range {
            start,
            end,
            inclusive,
        } => {
            let s = lower_expr(cx, start);
            let e = lower_expr(cx, end);
            let op = if *inclusive { "..=" } else { ".." };
            concat(vec![s, text(op), e])
        }
        Pattern::Struct { name, fields } => {
            let docs: Vec<Doc> = fields
                .iter()
                .map(|(fname, fpat)| {
                    let fp = lower_pattern(cx, fpat);
                    concat(vec![text(format!("{}: ", fname)), fp])
                })
                .collect();
            let body = join(docs, text(", "));
            concat(vec![text(format!("{} {{ ", name)), body, text(" }")])
        }
    }
}
