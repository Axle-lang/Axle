//! Call shapes — a call's argument list, a method call's receiver chain,
//! and the brace literal that reads like one.
//!
//! One responsibility: the head, the delimiters and the items. What goes
//! *inside* an item is `lower_expr`'s job, and how a list lays out is
//! `lower::layout::punct`'s.
//!
//! Entry/exit: each function takes the lowering context and returns a
//! `Doc`; none of them decides a break by width.

use axle_ast::expression::{Expression, ExpressionKind, FieldInit, MEMBER_BINDING_POWER};

use super::{lower_expr, sub};
use crate::doc::Doc;
use crate::lower::{authored_layout, Layout, LowerCtx};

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
    sep: &'static str,
) -> Doc {
    chain_link(cx, object, sep, LinkBreak::Yes, |cx| {
        Doc::concat(vec![Doc::text(method.to_string()), lower_args(cx, args)])
    })
}

/// A field access `object.sep field`, as the last link of its chain.
pub(super) fn field_access(
    cx: &mut LowerCtx,
    object: &Expression,
    sep: &'static str,
    field: &str,
) -> Doc {
    chain_link(cx, object, sep, LinkBreak::No, |_| {
        Doc::text(field.to_string())
    })
}

/// An index access `object[index]`, as the last link of its chain.
pub(super) fn index_access(cx: &mut LowerCtx, object: &Expression, index: &Expression) -> Doc {
    chain_link(cx, object, "", LinkBreak::No, |cx| {
        Doc::concat(vec![Doc::text("["), lower_expr(cx, index), Doc::text("]")])
    })
}

/// Whether a link may start a line of its own when the chain breaks. Only a
/// call can: a field or an index carries no break of its own, and splitting
/// `self.moving[b]` into three lines reads as damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkBreak {
    /// The link opens a line when the chain is broken.
    Yes,
    /// The link stays glued to the one before it.
    No,
}

/// One link of a member chain: the separator that joins it to the link
/// before it (empty for an index access, which carries no dot), what it
/// appends, and whether a broken chain may put it on its own line.
struct ChainLink {
    sep: &'static str,
    body: Doc,
    breaks: LinkBreak,
}

/// Append `sep`+`body` as the last link of the chain rooted at `object`,
/// and lay the whole chain out.
///
/// A chain of a single link is glued — the receiver is the only thing to
/// break against, and the call's argument list is the better place to pay.
/// Longer chains emit one `Doc::Group` spanning head and every link, whose
/// break points sit before the call links only: flat, the chain stays glued
/// exactly as it was written; broken, each call starts a line with its
/// leading separator while field and index links stay attached to what they
/// read.
///
/// The receiver is lowered before `body` is built: the comment cursor drains
/// in source order, and a link's arguments sit after everything to their left.
fn chain_link(
    cx: &mut LowerCtx,
    object: &Expression,
    sep: &'static str,
    breaks: LinkBreak,
    body: impl FnOnce(&mut LowerCtx) -> Doc,
) -> Doc {
    if cx.in_interpolation {
        // The `${…}` hole is flattened before the renderer sees it, so a
        // `SoftLine` would come back as nothing inside a token the lexer
        // reads as one literal — keep the glued form there.
        let head = chain_glued(cx, object);
        let body = body(cx);
        return ChainLink { sep, body, breaks }.glued_to(head);
    }
    let (head, mut links) = member_chain(cx, object);
    let body = body(cx);
    links.push(ChainLink { sep, body, breaks });
    head.chained(links)
}

/// Lower `e` with any chain it heads left glued, as a chain is written inside an
/// interpolation hole.
fn chain_glued(cx: &mut LowerCtx, e: &Expression) -> Doc {
    let (head, links) = member_chain(cx, e);
    links
        .into_iter()
        .fold(head, |glued, link| link.glued_to(glued))
}

impl ChainLink {
    /// `head` with this link appended and nothing between them but the
    /// separator.
    fn glued_to(self, head: Doc) -> Doc {
        if self.sep.is_empty() {
            Doc::concat(vec![head, self.body])
        } else {
            Doc::concat(vec![head, Doc::text(self.sep), self.body])
        }
    }
}

/// Walk a receiver spine from the outside in, collecting its links. A
/// chain node is a method/safe-method call, a field/safe-field access, or
/// an index access; anything else terminates the chain (a tuple access
/// stays terminal: `a.0.1` re-lexes as a float, so its receiver-parenthesis
/// rule must not be flattened into links).
fn member_chain(cx: &mut LowerCtx, e: &Expression) -> (Doc, Vec<ChainLink>) {
    match &e.kind {
        ExpressionKind::MethodCall {
            object,
            method,
            args,
            ..
        } => push_link(cx, object, ".", LinkBreak::Yes, |cx| {
            Doc::concat(vec![Doc::text(method.to_string()), lower_args(cx, args)])
        }),
        ExpressionKind::SafeMethodCall {
            object,
            method,
            args,
            ..
        } => push_link(cx, object, "?.", LinkBreak::Yes, |cx| {
            Doc::concat(vec![Doc::text(method.to_string()), lower_args(cx, args)])
        }),
        ExpressionKind::FieldAccess { object, field } => {
            push_link(cx, object, ".", LinkBreak::No, |_| {
                Doc::text(field.to_string())
            })
        }
        ExpressionKind::SafeFieldAccess { object, field } => {
            push_link(cx, object, "?.", LinkBreak::No, |_| {
                Doc::text(field.to_string())
            })
        }
        ExpressionKind::IndexAccess { object, index } => {
            push_link(cx, object, "", LinkBreak::No, |cx| {
                Doc::concat(vec![Doc::text("["), lower_expr(cx, index), Doc::text("]")])
            })
        }
        _ => (sub(cx, e, MEMBER_BINDING_POWER, false), Vec::new()),
    }
}

/// The chain of `object` with one more link appended; the receiver is lowered
/// before `body` so comments drain left to right.
fn push_link(
    cx: &mut LowerCtx,
    object: &Expression,
    sep: &'static str,
    breaks: LinkBreak,
    body: impl FnOnce(&mut LowerCtx) -> Doc,
) -> (Doc, Vec<ChainLink>) {
    let (head, mut links) = member_chain(cx, object);
    let body = body(cx);
    links.push(ChainLink { sep, body, breaks });
    (head, links)
}

impl Doc {
    /// This document as the head of a chain, laid out over `links`: glued when
    /// it fits, its calls one per line when it does not — the renderer's
    /// single decision, with the `fits` lookahead counting the whole chain and
    /// what follows on the line.
    ///
    /// A chain with fewer than two calls stays glued: the call's argument list
    /// is the better place to pay, so `self.binds.push(Name { … })` opens the
    /// literal's fields and keeps `.push(` attached, instead of dropping the
    /// one call onto its own line and then breaking nothing.
    fn chained(self, links: Vec<ChainLink>) -> Doc {
        let calls = links.iter().filter(|l| l.breaks == LinkBreak::Yes).count();
        if calls < 2 {
            return links
                .into_iter()
                .fold(self, |glued, link| link.glued_to(glued));
        }
        let mut parts: Vec<Doc> = Vec::new();
        for link in links {
            if link.breaks == LinkBreak::Yes {
                parts.push(Doc::SoftLine);
            }
            if !link.sep.is_empty() {
                parts.push(Doc::text(link.sep));
            }
            parts.push(link.body);
        }
        Doc::concat(vec![self, Doc::concat(parts).indent()]).group()
    }
}

/// A parenthesised, breakable argument list.
///
/// A lone brace literal is hugged: `f(Vec3 { … })` keeps its parentheses
/// against the literal and lets the literal's own group break its fields.
/// Breaking the call's list instead puts the whole literal on a line of its
/// own, which reads as the argument being a block rather than a value.
///
/// The author-layout signal is read before any argument is lowered: `cx` is
/// borrowed mutably below, and the source it points at does not change under
/// it.
pub(super) fn lower_args(cx: &mut LowerCtx, args: &[Expression]) -> Doc {
    let layout = if cx.in_interpolation {
        Layout::ByWidth
    } else {
        args.first().map_or(Layout::ByWidth, |a| {
            authored_layout(cx.src, open_paren_after(cx.src, a), a.span.start())
        })
    };
    // Two hugs, one reason: moving the parentheses onto their own lines
    // buys nothing unless something inside them can break. A trailing brace
    // literal hugs even with arguments before it (`handleEvent(g, Event {…})`
    // keeps `Event {` on the head line and opens the fields), and a lone
    // argument hugs too, whatever its authored layout — a lone argument has
    // nothing to line up with, a long string cannot break, and preserving the
    // break of a list the formatter itself broke would keep it for good.
    let hug = match args.split_last() {
        Some((last, prefix)) => {
            matches!(last.kind, ExpressionKind::StructInit { .. }) || prefix.is_empty()
        }
        None => false,
    };
    if hug {
        let mut parts = vec![Doc::text("(")];
        for (i, a) in args.iter().enumerate() {
            if i > 0 {
                parts.push(Doc::text(", "));
            }
            parts.push(lower_expr(cx, a));
        }
        parts.push(Doc::text(")"));
        return Doc::concat(parts);
    }
    let docs: Vec<Doc> = args.iter().map(|a| lower_expr(cx, a)).collect();
    Doc::punctuated_kept(docs, "(", ")", layout)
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

/// Whether the author stacked the literal: `{` followed by a newline before
/// its first entry. A literal written one field per line keeps that shape
/// even when the whole thing would fit — the author chose the table.
fn literal_layout(
    cx: &LowerCtx,
    expr_start: u32,
    fields: &[FieldInit],
    spread: Option<&Expression>,
) -> Layout {
    if cx.in_interpolation {
        return Layout::ByWidth;
    }
    let Some(first) = fields
        .first()
        .map(|f| f.value.span.start())
        .or_else(|| spread.map(|s| s.span.start()))
    else {
        return Layout::ByWidth;
    };
    let brace_after = cx
        .src
        .get(expr_start as usize..)
        .and_then(|tail| tail.find('{'))
        .map_or(expr_start, |i| expr_start + i as u32 + 1);
    authored_layout(cx.src, brace_after, first)
}

/// A `Name { field: value, … }` struct literal.
pub(super) fn struct_init(
    cx: &mut LowerCtx,
    expr_start: u32,
    name: &str,
    fields: &[FieldInit],
    spread: Option<&Expression>,
) -> Doc {
    if fields.is_empty() && spread.is_none() {
        return Doc::text(format!("{} {{}}", name));
    }
    let mut docs: Vec<Doc> = fields
        .iter()
        .map(|f| {
            // Both spellings reach here as the same `FieldInit`; only the
            // parser's flag says which was written.
            if f.shorthand {
                return Doc::text(f.name.clone());
            }
            let v = lower_expr(cx, &f.value);
            Doc::concat(vec![Doc::text(format!("{}: ", f.name)), v])
        })
        .collect();
    // `..base` closes the literal and takes no trailing comma, so it is
    // the last entry and it turns the trailing one off.
    if let Some(base) = spread {
        let v = lower_expr(cx, base);
        docs.push(Doc::concat(vec![Doc::text(".."), v]));
    }
    let open = format!("{name} {{");
    let trailing = cx.cfg.trailing_comma && spread.is_none();
    Doc::braced_list(
        docs,
        &open,
        "}",
        trailing,
        literal_layout(cx, expr_start, fields, spread),
    )
}
