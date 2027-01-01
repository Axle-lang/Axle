//! `textDocument/hover`: what the code under the cursor is.
//!
//! The first part that has an answer gives it: a `use` line, an operator, an
//! expression, a declared name, then a keyword. Each builds a [`Card`] with
//! [`DocCtx`], which holds what they all read.
//!
//! Hover maps a place of the text to a node, so it reads an analysis with the text
//! it describes, never an older program against the edited text.

mod arguments;
mod card;
mod declaration;
mod declared_doc;
pub mod doc_comments;
pub mod doc_tags;
pub(crate) mod hover_docs;
mod hover_import;
mod hover_keyword;
mod kinds;
mod memory;
mod operations;
pub mod render;
mod value;
pub(crate) mod waiting;

use tower_lsp::lsp_types::{Hover, Position};

use crate::navigation::goto;
use crate::session::conversions::position_to_offset;
use crate::session::document::Document;

use card::Card;
use hover_docs::DocCtx;
use hover_keyword::{Construct, Role};

/// The hover for `position` in `doc`.
pub fn hover_at(doc: &Document, position: Position) -> Option<Hover> {
    // No node survives a `use` line, and the answer needs no analysis: a file with
    // an error elsewhere still explains its imports.
    if let Some(import) = hover_import::resolve(doc, position) {
        return Some(Card::of_markdown(import).into_hover());
    }
    let Some((report, analysis)) = doc.current_analysis() else {
        let (before, position) = doc.before_the_edit(position)?;
        return hover_at(before, position);
    };

    let offset = position_to_offset(&doc.rope, position)?;
    let (src_text, comments) = doc.doc_comments();
    let ctx = DocCtx {
        report,
        analysis,
        src_text,
        comments,
    };

    // An operator is explained before the expression around it, whose type its
    // operands already show. A keyword such as `self` leaves the expression first.
    let keyword = hover_keyword::resolve(doc, offset);
    if let Some(Construct {
        role: Role::Operator,
        card,
    }) = keyword
    {
        return Some(card.into_hover());
    }

    let node = analysis
        .span_index
        .smallest_enclosing(report.source_id, offset);
    let expression = node
        .and_then(|node| goto::find_expr_with_fn(&analysis.hir, node))
        .filter(|(expr, _)| !ctx.is_on_the_enum_of(expr, offset));
    if let Some((expr, enclosing)) = expression {
        let expected = ctx.expected_param_block(&doc.rope, offset);
        let card = ctx.expression_card(&expr, enclosing, offset, expected)?;
        return Some(card.into_hover());
    }

    let card = ctx
        .declaration_card(offset)
        .or_else(|| keyword.map(|k| k.card))?;
    Some(card.into_hover())
}

#[cfg(test)]
mod tests {
    use tower_lsp::lsp_types::HoverContents;

    use super::*;
    use crate::session::analysis::analyze_once;

    /// Byte offset → LSP `Position`. Every sample below is plain ASCII, so
    /// a byte offset is also a valid UTF-16 code-unit column within its
    /// line — no need to route through `column_utf16_to_bytes`.
    fn position_at(source: &str, offset: usize) -> Position {
        let before = &source[..offset];
        let line = before.matches('\n').count() as u32;
        let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
        Position::new(line, (offset - line_start) as u32)
    }

    fn hover_markdown(hover: &Hover) -> &str {
        match &hover.contents {
            HoverContents::Markup(m) => &m.value,
            _ => panic!("expected a markdown hover payload"),
        }
    }

    fn doc_with_analysis(source: &str, path: &str) -> Document {
        let mut doc = Document::new(source, 1);
        doc.report = Some(analyze_once(source, path));
        doc
    }

    /// A word of a `use` line answers with what it names: the leaf with its
    /// stdlib doc, a module segment with the module and its exports.
    #[test]
    fn test_hover_at_use_path_describes_leaf_and_module() {
        let source = "use std::collections::HashMap;
fn main() : void {}
";
        let doc = doc_with_analysis(source, "use_hover.axle");
        let leaf = hover_at(
            &doc,
            position_at(source, source.find("HashMap").unwrap() + 2),
        )
        .expect("hover must resolve over the imported name");
        assert!(
            hover_markdown(&leaf).contains("class `HashMap`"),
            "got: {}",
            hover_markdown(&leaf)
        );
        let module = hover_at(
            &doc,
            position_at(source, source.find("collections").unwrap() + 2),
        )
        .expect("hover must resolve over a module segment");
        assert!(
            hover_markdown(&module).contains("stdlib module `std::collections`"),
            "got: {}",
            hover_markdown(&module)
        );
    }

    /// A call that lowers to a codegen builtin shows the declaration's
    /// signature in the fence, not the bare return type with a role line.
    #[test]
    fn test_hover_at_builtin_call_shows_the_declared_signature() {
        let source = "fn main() : void {
    println(\"hi\");
}
";
        let doc = doc_with_analysis(source, "builtin_hover.axle");
        let offset = source.find("println").expect("sample calls println") + 1;
        let hover =
            hover_at(&doc, position_at(source, offset)).expect("hover must resolve over `println`");
        let text = hover_markdown(&hover);
        assert!(
            text.contains("fn println(") && !text.contains("builtin"),
            "expected the declared signature, got: {text}"
        );
    }

    /// `Future::all(futures)`, stored rather than awaited (the storability
    /// surface — see `future_all_stored_future.axle`), is a bare
    /// `HirExprKind::JoinCreate` with no wrapping `Await`: hovering it must
    /// describe it as a join, transcoding `hover::kinds::describe_kind`'s
    /// `JoinCreate` arm rather than falling through to the array/call hover.
    #[test]
    fn test_hover_at_future_all_stored_describes_join_of_futures() {
        let source = "\
fn worker(x : i32) : i32 {
    sleep(1);
    return x + 1;
}

fn main() : i32 {
    let futures : Future<i32>[] = [ spawn worker(10), spawn worker(20) ];
    let f : Future<i32[]> = Future::all(futures);
    return 0;
}
";
        let doc = doc_with_analysis(source, "future_all_stored.axle");
        let offset = source
            .find("Future::all(futures)")
            .expect("sample must call Future::all")
            + 1;
        let hover = hover_at(&doc, position_at(source, offset))
            .expect("hover must resolve over `Future::all(...)`");
        let text = hover_markdown(&hover);
        assert!(
            text.contains("one future for several"),
            "expected the JoinCreate role line, got: {text}"
        );
    }

    /// `await Future::all(list)` — the facade spelling wrapped in an explicit
    /// `await` (see `future_all_facade.axle`). The inner call's own span is
    /// strictly narrower than the wrapping `Await`'s, so hovering inside
    /// `Future::all(list)` reaches the nested `JoinCreate` node.
    #[test]
    fn test_hover_at_future_all_facade_awaited_describes_join_of_futures() {
        let source = "\
fn worker(x : i32) : i32 {
    sleep(1);
    return x * 2;
}

fn run() : i32 {
    let list : Future<i32>[] = [ spawn worker(3), spawn worker(4) ];
    let results : i32[] = await Future::all(list);
    return results[0] + results[1];
}
";
        let doc = doc_with_analysis(source, "future_all_facade_awaited.axle");
        let offset = source
            .find("Future::all(list)")
            .expect("sample must call Future::all")
            + 1;
        let hover = hover_at(&doc, position_at(source, offset))
            .expect("hover must resolve over `Future::all(...)`");
        let text = hover_markdown(&hover);
        assert!(
            text.contains("one future for several"),
            "expected the JoinCreate role line, got: {text}"
        );
    }
}
