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
//! declarations that came from the same block becomes one block again — the
//! same library, ABI and block annotations. *Consecutive* on purpose — two
//! blocks over one library, written apart, stay two blocks, because the
//! author's grouping is what the sugar is for; and two adjacent blocks whose
//! annotations differ (`@target`) stay two, since merging them would apply one
//! block's selection to the other's members.
//!
//! The block's annotations are copied onto every member by the parser, ahead of
//! the member's own; they are printed once, on the block head, and skipped on
//! each member.

use axle_ast::{Annotation, Declaration, DeclarationKind, Span};

use super::annotation_doc;
use crate::doc::{concat, indent, text, Doc};
use crate::lower::{lower_seq, LowerCtx, SeqLevel};

/// One entry of the top-level sequence: a declaration, or a run of them
/// that came from one block.
pub(crate) enum TopItem<'a> {
    /// An ordinary declaration, printed as it always was.
    One(&'a Declaration),
    /// `extern "<abi>" from "<lib>" { … }` — the members in source order.
    ExternBlock {
        /// The ABI, library and annotations the block was written with.
        origin: BlockOrigin<'a>,
        /// Where the block starts: its first annotation, else the `extern`
        /// keyword. Not the first member's start: a comment written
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
            TopItem::One(decl) => decl.extent,
            TopItem::ExternBlock { start, members, .. } => match members.last() {
                Some(last) => Span::new(*start, last.extent.end()),
                None => Span::dummy(),
            },
        }
    }
}

/// What a block-written import says about the block it came from.
pub(crate) struct BlockOrigin<'a> {
    /// The ABI every member carries.
    abi: &'static str,
    /// The library the block names.
    lib: &'a str,
    /// The block's own annotations, which lead the member's and are printed on
    /// the block head.
    annotations: &'a [Annotation],
}

impl BlockOrigin<'_> {
    /// Whether `other` came from the same block, or from one written the same
    /// way — the annotations compared by where they were written, since two
    /// blocks never share a source position.
    fn is_same_block_as(&self, other: &BlockOrigin<'_>) -> bool {
        self.abi == other.abi
            && self.lib == other.lib
            && self.annotations.len() == other.annotations.len()
            && self
                .annotations
                .iter()
                .zip(other.annotations)
                .all(|(a, b)| a.span == b.span)
    }
}

/// The block an import declaration came from, when a block wrote it.
fn block_of(decl: &Declaration) -> Option<BlockOrigin<'_>> {
    let DeclarationKind::Function(f) = &decl.kind else {
        return None;
    };
    let origin = f.extern_from.as_ref()?;
    let abi = f.extern_link?.abi().spelling();
    // A count past the declaration's own list cannot come from the parser; the
    // empty answer prints every annotation on the member, dropping none.
    let annotations = decl
        .annotations
        .get(..origin.block_annotation_count)
        .unwrap_or_default();
    Some(BlockOrigin {
        abi,
        lib: &origin.lib,
        annotations,
    })
}

/// Where the block that wrote `member_start` opens: its first annotation, or
/// the `extern` keyword when it has none.
///
/// Scanned back through the source rather than recorded: the block is
/// desugared before the AST exists, so no node carries its keyword. The
/// walk is exact because between a block's `{` and its first `fn` there
/// is only whitespace and comments — find the `{`, then the `extern`
/// that opened it. An annotation is a node and carries its own span, and
/// it precedes the keyword.
fn block_start(src: &str, member_start: u32, annotations: &[Annotation]) -> u32 {
    let upto = &src[..(member_start as usize).min(src.len())];
    let keyword = match upto.rfind('{') {
        Some(brace) => upto[..brace]
            .rfind("extern")
            .map_or(member_start, |at| at as u32),
        None => member_start,
    };
    annotations
        .first()
        .map_or(keyword, |first| first.span.start().min(keyword))
}

/// Group a program's declarations, folding each run of imports that came from
/// one block back into the block it was written as.
pub(crate) fn group<'a>(declarations: &'a [Declaration], src: &str) -> Vec<TopItem<'a>> {
    let mut out: Vec<TopItem<'_>> = Vec::with_capacity(declarations.len());
    for decl in declarations {
        match block_of(decl) {
            None => out.push(TopItem::One(decl)),
            Some(origin) => {
                // Extend the run only when the previous item is the same
                // block: a declaration between them ends the run, because
                // the author wrote it there.
                if let Some(TopItem::ExternBlock {
                    origin: open,
                    members,
                    ..
                }) = out.last_mut()
                {
                    if open.is_same_block_as(&origin) {
                        members.push(decl);
                        continue;
                    }
                }
                out.push(TopItem::ExternBlock {
                    start: block_start(src, decl.span.start(), origin.annotations),
                    origin,
                    members: vec![decl],
                });
            }
        }
    }
    out
}

/// One top-level item: a declaration, or the block a run of imports was
/// written as.
pub(crate) fn top_item_doc(cx: &mut LowerCtx, item: &TopItem<'_>) -> Doc {
    match item {
        TopItem::One(decl) => super::lower_decl(cx, decl),
        TopItem::ExternBlock {
            origin, members, ..
        } => {
            let BlockOrigin {
                abi,
                lib,
                annotations,
            } = origin;
            let mut head_parts: Vec<Doc> = Vec::new();
            for annotation in *annotations {
                head_parts.push(annotation_doc(cx, annotation));
                head_parts.push(Doc::HardLine);
            }
            head_parts.push(text(format!("extern \"{abi}\" from \"{lib}\" {{")));
            let head = concat(head_parts);
            // The members are lowered through the ordinary declaration
            // path and then have their own `extern "<abi>"` marker
            // dropped: inside a block the marker belongs to the block,
            // which is the repetition the sugar removes.
            let inner = cx.indented(|cx| {
                lower_seq(
                    cx,
                    members,
                    |d| d.span,
                    |cx, decl| {
                        strip_extern_marker(
                            abi,
                            super::lower_decl_skipping_annotations(cx, decl, annotations.len()),
                        )
                    },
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
