//! Annotations written above a declaration or a member — one door for every site.
//!
//! A top-level declaration, a method, a field and an `extern … from` block head
//! all print their annotations through [`annotation_lines`], so a site cannot
//! come to print less of an annotation than another: a field that printed only
//! the bare name dropped every argument the compiler reads from it.
//!
//! Entry: the lowering context and the annotations a site has to print. Exit:
//! one `Doc` per annotation, each followed by its line break.

use axle_ast::declaration::{Annotation, AnnotationArg};

use crate::doc::Doc;
use crate::lower::exprs::lower_expr;
use crate::lower::LowerCtx;

/// One annotation: `@Name` or `@Name(arg, …)`.
pub(crate) fn annotation_doc(cx: &mut LowerCtx, ann: &Annotation) -> Doc {
    if ann.args.is_empty() {
        return Doc::text(format!("@{}", ann.name));
    }
    let docs: Vec<Doc> = ann
        .args
        .iter()
        .map(|a| match a {
            AnnotationArg::Named { name, value } => {
                let v = lower_expr(cx, value);
                Doc::concat(vec![Doc::text(format!("{}=", name)), v])
            }
            AnnotationArg::Positional(value) => lower_expr(cx, value),
        })
        .collect();
    Doc::concat(vec![
        Doc::text(format!("@{}", ann.name)),
        Doc::punctuated(docs, "(", ")"),
    ])
}

/// The annotations of one site, each followed by a hard line, ready to lead
/// the site's own document.
pub(crate) fn annotation_lines<'a>(
    cx: &mut LowerCtx,
    annotations: impl Iterator<Item = &'a Annotation>,
) -> Vec<Doc> {
    let mut lines = Vec::new();
    for annotation in annotations {
        lines.push(annotation_doc(cx, annotation));
        lines.push(Doc::HardLine);
    }
    lines
}
