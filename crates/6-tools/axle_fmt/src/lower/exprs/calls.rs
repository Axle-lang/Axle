//! Call shapes — a call's argument list, a method call's receiver chain,
//! and the brace literal that reads like one.
//!
//! One responsibility: the head, the delimiters and the items. What goes
//! *inside* an item is `lower_expr`'s job, and how a list lays out is
//! `lower::punct`'s.
//!
//! Entry/exit: each function takes the lowering context and returns a
//! `Doc`; none of them decides a break by width.

use axle_ast::{Expression, FieldInit};

use super::{lower_expr, sub};
use crate::doc::{concat, group, if_break, indent, join, text, Doc};
use crate::lower::{authored_layout, punctuated_kept, Layout, LowerCtx};

/// A method call `object<sep>method(args)`.
///
/// `MethodCall::generic_args` is not rendered: the grammar has no
/// turbofish in method position, so a parsed call never carries one and
/// printing one would emit a call nothing can read back. The property is
/// pinned by `test_the_grammar_has_no_method_call_turbofish`.
pub(super) fn method_call(
    cx: &mut LowerCtx,
    object: &Expression,
    method: &str,
    args: &[Expression],
    sep: &str,
) -> Doc {
    let obj = sub(cx, object, 29, false);
    let list = lower_args(cx, args);
    concat(vec![obj, text(format!("{}{}", sep, method)), list])
}

/// A parenthesised, breakable argument list.
pub(super) fn lower_args(cx: &mut LowerCtx, args: &[Expression]) -> Doc {
    // Measured before lowering: `cx` is borrowed mutably below, and the
    // source it points at does not change under it.
    let layout = if cx.in_interpolation {
        Layout::ByWidth
    } else {
        args.first().map_or(Layout::ByWidth, |a| {
            authored_layout(cx.src, open_paren_after(cx.src, a), a.span.start())
        })
    };
    let docs: Vec<Doc> = args.iter().map(|a| lower_expr(cx, a)).collect();
    punctuated_kept(docs, "(", ")", layout)
}

/// The offset just past the `(` opening the list whose first item starts
/// at `first` — scanned back rather than carried, since the AST records
/// the arguments and not the delimiter between them and the callee.
fn open_paren_after(src: &str, first: &Expression) -> u32 {
    let b = src.as_bytes();
    let mut i = (first.span.start() as usize).min(b.len());
    while i > 0 {
        i -= 1;
        if b[i] == b'(' {
            return (i + 1) as u32;
        }
        if !(b[i] as char).is_ascii_whitespace() {
            break;
        }
    }
    first.span.start()
}

/// A `Name { field: value, … }` struct literal.
pub(super) fn struct_init(
    cx: &mut LowerCtx,
    name: &str,
    fields: &[FieldInit],
    spread: Option<&Expression>,
) -> Doc {
    if fields.is_empty() && spread.is_none() {
        return text(format!("{} {{}}", name));
    }
    let mut docs: Vec<Doc> = fields
        .iter()
        .map(|f| {
            // Both spellings reach here as the same `FieldInit`; only the
            // parser's flag says which was written.
            if f.shorthand {
                return text(f.name.clone());
            }
            let v = lower_expr(cx, &f.value);
            concat(vec![text(format!("{}: ", f.name)), v])
        })
        .collect();
    // `..base` closes the literal and takes no trailing comma, so it is
    // the last entry and it turns the trailing one off.
    if let Some(base) = spread {
        let v = lower_expr(cx, base);
        docs.push(concat(vec![text(".."), v]));
    }
    let body = join(docs, concat(vec![text(","), Doc::Line]));
    let tail = if cx.cfg.trailing_comma && spread.is_none() {
        if_break(text(","), Doc::Nil)
    } else {
        Doc::Nil
    };
    group(concat(vec![
        text(format!("{} {{", name)),
        indent(concat(vec![Doc::Line, body, tail])),
        Doc::Line,
        text("}"),
    ]))
}
