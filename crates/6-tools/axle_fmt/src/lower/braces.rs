//! Brace attachment — how a block's `{` joins the head that introduces it.
//!
//! One responsibility: the join between a construct's head and the block it
//! opens, and the `else` join between an `if` block and its tail. Every
//! compound form (`if`, loops, `try`, `synchronized`, `constructor`, `drop`,
//! the aggregate bodies) routes through here so `brace_on_same_line` is read
//! in exactly one place.
//!
//! Entry: a lowered head and either a `Block` or an already-lowered body.
//! Exit: a single `Doc`; no break decision is taken here — the renderer
//! breaks what the [`Doc`] algebra lets it break.

use axle_ast::Block;

use crate::doc::{concat, indent, text, Doc};
use crate::lower::{lower_block, LowerCtx};

/// Lower a block and attach it to `head` per the brace-placement config.
pub(super) fn lower_attached(cx: &mut LowerCtx, head: Doc, block: &Block) -> Doc {
    let body = lower_block(cx, block);
    attach(cx, head, body)
}

/// Attach an already-lowered block body to `head` per the brace-placement
/// config: a space (same-line braces) or a hard break (brace on its own
/// line).
pub(super) fn attach(cx: &LowerCtx, head: Doc, body: Doc) -> Doc {
    if cx.cfg.brace_on_same_line {
        concat(vec![head, text(" "), body])
    } else {
        concat(vec![head, Doc::HardLine, body])
    }
}

/// Wrap a brace-delimited body around `head` per the brace-placement
/// config; an empty body collapses to ` {}` (no broken braces around
/// nothing).
pub(super) fn braced(cx: &LowerCtx, head: Doc, inner: Doc) -> Doc {
    if matches!(&inner, Doc::Concat(v) if v.is_empty()) {
        return concat(vec![head, text(" {}")]);
    }
    let open = if cx.cfg.brace_on_same_line {
        concat(vec![head, text(" {")])
    } else {
        concat(vec![head, Doc::HardLine, text("{")])
    };
    concat(vec![
        open,
        indent(concat(vec![Doc::HardLine, inner])),
        Doc::HardLine,
        text("}"),
    ])
}

/// The ` else ` join between an `if` block and its tail — a space when the
/// `}` sits on the closing line, a hard break when the placement config
/// moved braces onto their own lines.
pub(super) fn else_join(cx: &LowerCtx) -> Doc {
    if cx.cfg.brace_on_same_line {
        text(" else ")
    } else {
        concat(vec![Doc::HardLine, text("else ")])
    }
}
