//! `extern "<abi>" from "<lib>" { … }` — printing back what the parser
//! desugared.
//!
//! The block is sugar: the parser expands it into ordinary import
//! declarations so sema and codegen need no second path, and records the
//! library on each one (`FunctionDecl::extern_from`). Sugar has to be
//! reversible for a formatter, though — the long form has no way to say
//! which library a symbol comes from, so printing it would hand back a
//! source that compiles and links against nothing.
//!
//! So the top-level sequence is grouped first: a run of consecutive
//! declarations that name the same library becomes one block again.
//! *Consecutive* on purpose — two blocks over one library, written apart,
//! stay two blocks, because the author's grouping is what the sugar is
//! for.

use axle_ast::{Declaration, DeclarationKind, Span};

use super::{decls, SeqLevel};
use crate::doc::{concat, indent, text, Doc};
use crate::lower::LowerCtx;

/// One entry of the top-level sequence: a declaration, or a run of them
/// that shared a library.
pub(crate) enum TopItem<'a> {
    /// An ordinary declaration, printed as it always was.
    One(&'a Declaration),
    /// `extern "<abi>" from "<lib>" { … }` — the members in source order.
    ExternBlock {
        /// The ABI every member carries.
        abi: &'static str,
        /// The library the block names.
        lib: String,
        /// Where the `extern` keyword is, which is where the block
        /// starts. Not the first member's start: a comment written
        /// between the `{` and the first `fn` belongs *inside* the
        /// block, and a span opening at the member would let the
        /// enclosing sequence drain it out.
        start: u32,
        /// The declarations it expanded to.
        members: Vec<&'a Declaration>,
    },
}

impl TopItem<'_> {
    /// Where this item starts and ends — a block spans its whole run, so
    /// the blank lines around it are the ones the author wrote around the
    /// block rather than around its first member.
    pub(crate) fn span(&self) -> Span {
        match self {
            TopItem::One(decl) => decl.span,
            TopItem::ExternBlock { start, members, .. } => match members.last() {
                Some(last) => Span::new(*start, last.span.end()),
                None => Span::dummy(),
            },
        }
    }
}

/// The library and ABI an import declaration came from, when a block
/// wrote it.
fn block_of(decl: &Declaration) -> Option<(&'static str, String)> {
    let DeclarationKind::Function(f) = &decl.kind else {
        return None;
    };
    let lib = f.extern_from.clone()?;
    let abi = f.extern_link?.abi().spelling();
    Some((abi, lib))
}

/// Where the block that wrote `member_start` opens.
///
/// Scanned back through the source rather than recorded: the block is
/// desugared before the AST exists, so no node carries its keyword. The
/// walk is exact because between a block's `{` and its first `fn` there
/// is only whitespace and comments — find the `{`, then the `extern`
/// that opened it.
fn block_start(src: &str, member_start: u32) -> u32 {
    let upto = &src[..(member_start as usize).min(src.len())];
    let Some(brace) = upto.rfind('{') else {
        return member_start;
    };
    match upto[..brace].rfind("extern") {
        Some(at) => at as u32,
        None => member_start,
    }
}

/// Group a program's declarations, folding each run of same-library
/// imports back into the block it was written as.
pub(crate) fn group<'a>(declarations: &'a [Declaration], src: &str) -> Vec<TopItem<'a>> {
    let mut out: Vec<TopItem<'_>> = Vec::with_capacity(declarations.len());
    for decl in declarations {
        match block_of(decl) {
            None => out.push(TopItem::One(decl)),
            Some((abi, lib)) => {
                // Extend the run only when the previous item is a block
                // over the same library: a declaration between them ends
                // the run, because the author wrote it there.
                if let Some(TopItem::ExternBlock {
                    lib: open, members, ..
                }) = out.last_mut()
                {
                    if *open == lib {
                        members.push(decl);
                        continue;
                    }
                }
                out.push(TopItem::ExternBlock {
                    abi,
                    lib,
                    start: block_start(src, decl.span.start()),
                    members: vec![decl],
                });
            }
        }
    }
    out
}

/// One top-level item: a declaration, or the block a run of same-library
/// imports was written as.
pub(crate) fn top_item_doc(cx: &mut LowerCtx, item: &TopItem<'_>) -> Doc {
    match item {
        TopItem::One(decl) => decls::lower_decl(cx, decl),
        TopItem::ExternBlock {
            abi, lib, members, ..
        } => {
            let head = text(format!("extern \"{abi}\" from \"{lib}\" {{"));
            // The members are lowered through the ordinary declaration
            // path and then have their own `extern "<abi>"` marker
            // dropped: inside a block the marker belongs to the block,
            // which is the repetition the sugar removes.
            let inner = cx.indented(|cx| {
                super::lower_seq(
                    cx,
                    members,
                    |d| d.span,
                    |cx, decl| strip_extern_marker(abi, decls::lower_decl(cx, decl)),
                    members.last().map(|d| d.span.end()).unwrap_or(u32::MAX),
                    SeqLevel::Item,
                )
            });
            concat(vec![
                head,
                indent(concat(vec![Doc::HardLine, inner])),
                Doc::HardLine,
                text("}"),
            ])
        }
    }
}

/// Drop the leading `extern "<abi>" ` a member would otherwise repeat.
///
/// Textual, and deliberately so: the member is lowered by the same
/// function every other declaration goes through, so a change to how a
/// function prints reaches a block's members without this file knowing
/// about it.
fn strip_extern_marker(abi: &str, doc: Doc) -> Doc {
    let marker = format!("extern \"{abi}\" ");
    match doc {
        Doc::Concat(parts) => Doc::Concat(
            parts
                .into_iter()
                .map(|part| strip_extern_marker(abi, part))
                .collect(),
        ),
        Doc::Text(t) if t.starts_with(&marker) => text(t[marker.len()..].to_string()),
        other => other,
    }
}
