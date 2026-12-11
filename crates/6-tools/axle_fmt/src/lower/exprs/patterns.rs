//! Match-pattern lowering.
//!
//! Split out of the expression dispatcher so the latter stays under the
//! file-size cap: a pattern is its own small grammar (variants, literals,
//! ranges, or-patterns, struct shapes) that only borrows [`lower_expr`] for
//! the expressions embedded in literal and range patterns.

use axle_ast::pattern::Pattern;

use super::lower_expr;
use crate::doc::Doc;
use crate::lower::LowerCtx;

/// Lower a match pattern to a document.
pub(super) fn lower_pattern(cx: &mut LowerCtx, pat: &Pattern) -> Doc {
    match pat {
        Pattern::Variant { name, bindings } => {
            if bindings.is_empty() {
                Doc::text(name.clone())
            } else {
                Doc::text(format!("{}({})", name, bindings.join(", ")))
            }
        }
        Pattern::Literal(e) => lower_expr(cx, e),
        Pattern::Binding(name) => Doc::text(name.clone()),
        Pattern::Wildcard => Doc::text("_"),
        Pattern::Or(pats) => {
            let docs: Vec<Doc> = pats.iter().map(|p| lower_pattern(cx, p)).collect();
            Doc::join(docs, Doc::text(" | "))
        }
        Pattern::Range {
            start,
            end,
            inclusive,
        } => {
            let s = lower_expr(cx, start);
            let e = lower_expr(cx, end);
            let op = if *inclusive { "..=" } else { ".." };
            Doc::concat(vec![s, Doc::text(op), e])
        }
        Pattern::Struct { name, fields } => {
            let docs: Vec<Doc> = fields
                .iter()
                .map(|(fname, fpat)| {
                    let fp = lower_pattern(cx, fpat);
                    Doc::concat(vec![Doc::text(format!("{}: ", fname)), fp])
                })
                .collect();
            let body = Doc::join(docs, Doc::text(", "));
            Doc::concat(vec![
                Doc::text(format!("{} {{ ", name)),
                body,
                Doc::text(" }"),
            ])
        }
    }
}
