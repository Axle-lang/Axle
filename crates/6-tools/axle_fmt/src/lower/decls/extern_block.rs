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
//! declarations that came from the same block becomes one block again. The
//! identity is the block's own span, which the parser records on every member —
//! two blocks over one library, written apart or side by side, stay two blocks,
//! because the author's grouping is what the sugar is for.
//!
//! A block that wrote no member expanded to no declaration, so the parser lists
//! it on the program and it is put back into the sequence by position.
//!
//! The block's annotations are copied onto every member by the parser, ahead of
//! the member's own; they are printed once, on the block head, and skipped on
//! each member. The `extern "<abi>"` marker is the block's too, and a member is
//! lowered with [`MarkerPolicy::Omitted`] rather than stripped afterwards.

use axle_ast::declaration::{Annotation, Declaration, DeclarationKind, ExternAbi};
use axle_ast::declaration::{EmptyExternBlock, UseDecl};
use axle_ast::program::Program;
use axle_ast::Span;

use super::annotations::annotation_lines;
use super::dispatch::lower_decl_in;
use super::enclosure::{Enclosure, MarkerPolicy};
use crate::doc::Doc;
use crate::lower::decls::types::extern_marker;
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
        /// The declarations it expanded to.
        members: Vec<&'a Declaration>,
    },
    /// A block that wrote no member.
    EmptyExternBlock(&'a EmptyExternBlock),
}

impl TopItem<'_> {
    /// Where this item starts and ends. A block spans from its opening token to
    /// its `}`, so the blank lines around it are the ones the author wrote
    /// around the block rather than around its first member, and a comment
    /// written between the `{` and the first `fn` belongs *inside* the block.
    pub(crate) fn span(&self) -> Span {
        match self {
            TopItem::One(decl) => decl.extent,
            TopItem::ExternBlock { origin, .. } => origin.block,
            TopItem::EmptyExternBlock(block) => block.span,
        }
    }

    /// The `use` declaration this item is, when it is one. A block and its
    /// members are never a `use`.
    pub(crate) fn use_decl(&self) -> Option<&UseDecl> {
        match self {
            TopItem::One(decl) => match &decl.kind {
                DeclarationKind::Use(u) => Some(u),
                DeclarationKind::Function(_)
                | DeclarationKind::Variable(_)
                | DeclarationKind::Struct(_)
                | DeclarationKind::Class(_)
                | DeclarationKind::Exception(_)
                | DeclarationKind::Trait(_)
                | DeclarationKind::Impl(_)
                | DeclarationKind::Enum(_)
                | DeclarationKind::TypeAlias(_) => None,
            },
            TopItem::ExternBlock { .. } | TopItem::EmptyExternBlock(_) => None,
        }
    }
}

/// What a block-written import says about the block it came from.
pub(crate) struct BlockOrigin<'a> {
    /// The ABI every member carries.
    abi: ExternAbi,
    /// The library the block names.
    lib: &'a str,
    /// The whole block, from its first token through its `}`.
    block: Span,
    /// The annotations as a member carries them: the block's, then its own.
    annotations: BlockAnnotations<'a>,
}

/// A member's annotation list, split where the block's end and the member's
/// own begin.
///
/// Both halves are iterators over the one list, so a count that outruns it
/// answers with fewer annotations and never with a slice that does not exist.
#[derive(Clone, Copy)]
struct BlockAnnotations<'a> {
    /// Every annotation the member carries.
    all: &'a [Annotation],
    /// How many of the leading ones the block wrote.
    by_block: usize,
}

impl<'a> BlockAnnotations<'a> {
    /// The annotations written on the block head.
    fn of_block(&self) -> impl Iterator<Item = &'a Annotation> {
        self.all.iter().take(self.by_block)
    }
}

impl<'a> BlockOrigin<'a> {
    /// The block an import declaration came from, when a block wrote it.
    fn of(decl: &'a Declaration) -> Option<BlockOrigin<'a>> {
        let DeclarationKind::Function(f) = &decl.kind else {
            return None;
        };
        let origin = f.extern_from.as_ref()?;
        Some(BlockOrigin {
            abi: f.extern_link?.abi(),
            lib: &origin.lib,
            block: origin.block,
            annotations: BlockAnnotations {
                all: &decl.annotations,
                by_block: origin.block_annotation_count,
            },
        })
    }
}

/// Group a program's declarations, folding each run of imports that came from
/// one block back into the block it was written as.
#[must_use]
pub(crate) fn group(program: &Program) -> Vec<TopItem<'_>> {
    let mut out: Vec<TopItem<'_>> = Vec::with_capacity(program.declarations.len());
    for decl in &program.declarations {
        match BlockOrigin::of(decl) {
            None => out.push(TopItem::One(decl)),
            Some(origin) => {
                // Extend the run only when the previous item is the same
                // block: a declaration between them ends the run, because
                // the author wrote it there.
                if let Some(TopItem::ExternBlock {
                    origin: open,
                    members,
                }) = out.last_mut()
                {
                    if open.block == origin.block {
                        members.push(decl);
                        continue;
                    }
                }
                out.push(TopItem::ExternBlock {
                    origin,
                    members: vec![decl],
                });
            }
        }
    }
    for empty in &program.empty_extern_blocks {
        let at = out.partition_point(|item| item.span().start() < empty.span.start());
        out.insert(at, TopItem::EmptyExternBlock(empty));
    }
    out
}

/// One top-level item: a declaration, or the block a run of imports was
/// written as.
pub(crate) fn top_item_doc(cx: &mut LowerCtx, item: &TopItem<'_>) -> Doc {
    match item {
        TopItem::One(decl) => super::lower_decl(cx, decl),
        TopItem::ExternBlock { origin, members } => block_doc(cx, origin, members),
        TopItem::EmptyExternBlock(block) => empty_block_doc(cx, block),
    }
}

/// A block and the members it expanded to.
fn block_doc(cx: &mut LowerCtx, origin: &BlockOrigin<'_>, members: &[&Declaration]) -> Doc {
    let head = head_doc(cx, origin.abi, origin.lib, origin.annotations.of_block());
    // Inside a block the marker and the block's annotations belong to the block,
    // which is the repetition the sugar removes.
    let enclosure = Enclosure {
        annotations_printed: origin.annotations.by_block,
        marker: MarkerPolicy::Omitted,
    };
    let inner = cx.indented(|cx| {
        lower_seq(
            cx,
            members,
            |d| d.span,
            |cx, decl| lower_decl_in(cx, decl, enclosure),
            origin.block.end(),
            SeqLevel::Item,
        )
    });
    head.closed_over(inner)
}

/// A block with no member: its head and whatever comments sit inside it.
fn empty_block_doc(cx: &mut LowerCtx, block: &EmptyExternBlock) -> Doc {
    let head = head_doc(cx, block.abi, &block.lib, block.annotations.iter());
    let inner = cx.indented(|cx| {
        lower_seq(
            cx,
            &[] as &[()],
            |_| block.span,
            |_, _| Doc::Nil,
            block.span.end(),
            SeqLevel::Item,
        )
    });
    head.closed_over(inner)
}

/// The block's annotations, then `extern "<abi>" from "<lib>" {`.
fn head_doc<'a>(
    cx: &mut LowerCtx,
    abi: ExternAbi,
    lib: &str,
    annotations: impl Iterator<Item = &'a Annotation>,
) -> Doc {
    let mut parts = annotation_lines(cx, annotations);
    parts.push(Doc::text(format!(
        "{}from \"{lib}\" {{",
        extern_marker(abi)
    )));
    Doc::concat(parts)
}

impl Doc {
    /// This block head closed over its body: `{}` when nothing is inside it,
    /// else the body indented between hard-broken braces.
    fn closed_over(self, inner: Doc) -> Doc {
        match &inner {
            Doc::Concat(parts) if parts.is_empty() => Doc::concat(vec![self, Doc::text("}")]),
            _ => Doc::concat(vec![
                self,
                Doc::concat(vec![Doc::HardLine, inner]).indent(),
                Doc::HardLine,
                Doc::text("}"),
            ]),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_lexer::tokenize;
    use axle_parser::parse;

    use super::*;

    fn program(src: &str) -> Program {
        parse(tokenize(src).expect("lex")).expect("parse")
    }

    #[test]
    fn test_group_keeps_two_adjacent_blocks_over_one_library_apart() {
        let program = program(
            "extern \"C\" from \"k\" { fn a() : i32; }\nextern \"C\" from \"k\" { fn b() : i32; }\n",
        );
        let items = group(&program);
        assert_eq!(items.len(), 2, "the author wrote two blocks");
    }

    #[test]
    fn test_group_places_an_empty_block_between_its_neighbours() {
        let program = program(
            "fn a() : i32 { return 0; }\nextern \"C\" from \"k\" {}\nfn b() : i32 { return 1; }\n",
        );
        let items = group(&program);
        assert!(matches!(items[0], TopItem::One(_)));
        assert!(matches!(items[1], TopItem::EmptyExternBlock(_)));
        assert!(matches!(items[2], TopItem::One(_)));
    }
}
