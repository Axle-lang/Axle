//! Each declaration shows its own doc on hover, where it is declared and where it is
//! used, and never the doc of what holds it.

use tower_lsp::lsp_types::{HoverContents, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::hover;

/// Every doc names what it belongs to, and nothing else says those words.
const SOURCE: &str = "\
/// Doc of the contract.
trait Filling {
    /// Doc of fill in the contract.
    fn fill(mut self, by : i32) : i32;
}

/// Doc of Tank.
class Tank : Filling {
    /// Doc of level.
    pub level : i32;
    pub silent : i32;

    /// Doc of the constructor.
    Tank(level : i32) { self.level = level; self.silent = 0; }

    /// Doc of fill.
    pub fn fill(mut self, by : i32) : i32 { self.level = self.level + by; return self.level; }

    /// Doc of empty.
    pub static fn empty() : i32 { return 0; }

    pub fn undocumented(self) : i32 { return self.silent; }
}

/// Doc of State.
enum State {
    /// Doc of Open.
    Open,
    Shut,
}

/// Doc of LIMIT.
const LIMIT : i32 = 9;

/// Doc of measure.
fn measure(tank : Tank) : i32 { return tank.level; }

fn main() : i32 {
    var mine = new Tank(1);
    let state = State::Open;
    let total = mine.fill(2) + Tank::empty() + mine.undocumented() + LIMIT;
    return total + mine.level + measure(mine);
}
";

/// The card at the word `word` inside the `nth` occurrence of `context`.
fn hover_in(context: &str, word: &str) -> String {
    let start = SOURCE.find(context).expect("the context is in the source");
    let at = start + context.find(word).expect("the word is in the context");
    let before = &SOURCE[..at];
    let line = before.matches('\n').count() as u32;
    let column = before.rsplit('\n').next().expect("a line").len() as u32;

    let mut doc = Document::new(SOURCE, 1);
    doc.report = Some(analyze_once(SOURCE, "/tmp/scratch.axle"));
    let hovered = hover::hover_at(&doc, Position::new(line, column));
    match hovered.expect("a hover").contents {
        HoverContents::Markup(markup) => markup.value,
        other => panic!("expected markup, got {other:?}"),
    }
}

/// `card` shows the doc `own`, and no other doc of the source.
fn assert_only_doc(card: &str, own: &str) {
    assert!(card.contains(own), "{own:?} is missing from: {card}");
    let others = SOURCE
        .lines()
        .filter_map(|line| line.trim().strip_prefix("/// "))
        .filter(|doc| *doc != own);
    for other in others {
        assert!(
            !card.contains(other),
            "{other:?} does not belong in: {card}"
        );
    }
}

#[test]
fn test_source_of_these_tests_is_accepted() {
    let report = analyze_once(SOURCE, "/tmp/scratch.axle");
    assert!(report.is_clean(), "{:#?}", report.semantic_errors);
}

#[test]
fn test_hover_a_member_declaration_shows_its_own_doc() {
    for (context, word, doc) in [
        (
            "fn fill(mut self, by : i32) : i32;",
            "fill",
            "Doc of fill in the contract.",
        ),
        ("pub level : i32;", "level", "Doc of level."),
        ("Tank(level : i32)", "Tank", "Doc of the constructor."),
        ("pub fn fill", "fill", "Doc of fill."),
        ("pub static fn empty", "empty", "Doc of empty."),
        ("Open,", "Open", "Doc of Open."),
    ] {
        assert_only_doc(&hover_in(context, word), doc);
    }
}

#[test]
fn test_hover_a_use_shows_the_doc_of_what_it_names() {
    for (context, word, doc) in [
        ("mine.fill(2)", "fill", "Doc of fill."),
        ("Tank::empty()", "empty", "Doc of empty."),
        ("new Tank(1)", "Tank", "Doc of the constructor."),
        ("State::Open", "Open", "Doc of Open."),
        ("State::Open", "State", "Doc of State."),
        ("+ LIMIT", "LIMIT", "Doc of LIMIT."),
        ("measure(mine)", "measure", "Doc of measure."),
        ("mine.level +", "level", "Doc of level."),
    ] {
        assert_only_doc(&hover_in(context, word), doc);
    }
}

/// Saying nothing is right: the doc of the class is about the class.
#[test]
fn test_hover_a_method_without_a_doc_shows_none() {
    for context in ["fn undocumented", "mine.undocumented()"] {
        let card = hover_in(context, "undocumented");
        assert!(!card.contains("Doc of"), "{card}");
    }
}

/// A binding has no doc of its own. The one of its type is shown under the name of
/// the type.
#[test]
fn test_hover_a_binding_labels_the_doc_of_its_type() {
    let card = hover_in("measure(mine)", "mine");
    assert!(card.contains("**`Tank`**\n\nDoc of Tank."), "{card}");
}

/// The error at the name says what is wrong; a card of its placeholder would not.
#[test]
fn test_hover_what_the_compiler_could_not_resolve_has_no_card() {
    let source = "fn f(x : Shared<Ghost>) : void { let y = x; }";
    let mut doc = Document::new(source, 1);
    doc.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    for column in 0..source.len() as u32 {
        let Some(card) = hover::hover_at(&doc, Position::new(0, column)) else {
            continue;
        };
        assert!(!format!("{card:?}").contains("type error"), "{card:?}");
    }
}
