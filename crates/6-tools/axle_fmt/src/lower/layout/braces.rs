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

use axle_ast::statement::Block;

use crate::doc::Doc;
use crate::lower::{lower_block, LowerCtx};

/// Lower a block and attach it to `head` per the brace-placement config.
pub(in crate::lower) fn lower_attached(cx: &mut LowerCtx, head: Doc, block: &Block) -> Doc {
    let body = lower_block(cx, block);
    attach(cx, head, body)
}

/// Attach an already-lowered block body to `head` per the brace-placement
/// config: a space (same-line braces) or a hard break (brace on its own
/// line).
pub(in crate::lower) fn attach(cx: &LowerCtx, head: Doc, body: Doc) -> Doc {
    if cx.cfg.brace_on_same_line {
        Doc::concat(vec![head, Doc::text(" "), body])
    } else {
        Doc::concat(vec![head, Doc::HardLine, body])
    }
}

/// Wrap a brace-delimited body around `head` per the brace-placement
/// config; an empty body collapses to ` {}` (no broken braces around
/// nothing).
pub(in crate::lower) fn braced(cx: &LowerCtx, head: Doc, inner: Doc) -> Doc {
    if matches!(&inner, Doc::Concat(v) if v.is_empty()) {
        return Doc::concat(vec![head, Doc::text(" {}")]);
    }
    let open = if cx.cfg.brace_on_same_line {
        Doc::concat(vec![head, Doc::text(" {")])
    } else {
        Doc::concat(vec![head, Doc::HardLine, Doc::text("{")])
    };
    Doc::concat(vec![
        open,
        Doc::concat(vec![Doc::HardLine, inner]).indent(),
        Doc::HardLine,
        Doc::text("}"),
    ])
}

/// The ` else ` join between an `if` block and its tail — a space when the
/// `}` sits on the closing line, a hard break when the placement config
/// moved braces onto their own lines.
pub(in crate::lower) fn else_join(cx: &LowerCtx) -> Doc {
    if cx.cfg.brace_on_same_line {
        Doc::text(" else ")
    } else {
        Doc::concat(vec![Doc::HardLine, Doc::text("else ")])
    }
}
