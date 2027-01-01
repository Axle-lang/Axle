//! One role, one colour: a name is painted the same wherever it is written, and no
//! token covers more than one word.

use std::iter;

use tower_lsp::lsp_types::{SemanticTokenModifier, SemanticTokens};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::semantic_tokens::{self, legend};

/// The pieces of a one-file program, each with the name of its kind.
struct Painting {
    source: &'static str,
    pieces: Vec<Piece>,
}

struct Piece {
    offset: usize,
    length: usize,
    kind: String,
    modifiers: u32,
}

impl Painting {
    /// The colours of an analysed `source`.
    fn of(source: &'static str) -> Self {
        let mut doc = Document::new(source, 1);
        doc.report = Some(analyze_once(source, "/tmp/scratch.axle"));
        Self::read(source, &semantic_tokens::tokens(&doc))
    }

    /// The colours of `source` while no analysis has run.
    fn before_analysis(source: &'static str) -> Self {
        let doc = Document::new(source, 1);
        Self::read(source, &semantic_tokens::tokens(&doc))
    }

    fn read(source: &'static str, tokens: &SemanticTokens) -> Self {
        assert!(source.is_ascii(), "columns are read as bytes");
        let kinds = legend().token_types;
        let starts: Vec<usize> = iter::once(0)
            .chain(source.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let (mut line, mut column) = (0, 0);
        let mut pieces = Vec::new();
        for token in &tokens.data {
            if token.delta_line > 0 {
                column = 0;
            }
            line += token.delta_line as usize;
            column += token.delta_start as usize;
            pieces.push(Piece {
                offset: starts[line] + column,
                length: token.length as usize,
                kind: kinds[token.token_type as usize].as_str().to_string(),
                modifiers: token.token_modifiers_bitset,
            });
        }
        Self { source, pieces }
    }

    fn piece_at(&self, offset: usize) -> Option<&Piece> {
        self.pieces.iter().find(|piece| piece.offset == offset)
    }

    /// The kinds of `word` at each place it stands alone, in order.
    fn kinds_of(&self, word: &str) -> Vec<&str> {
        let is_part = |byte: Option<&u8>| {
            byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        };
        let bytes = self.source.as_bytes();
        self.source
            .match_indices(word)
            .map(|(at, _)| at)
            .filter(|at| !is_part(at.checked_sub(1).and_then(|before| bytes.get(before))))
            .filter(|at| !is_part(bytes.get(at + word.len())))
            .map(|at| match self.piece_at(at) {
                Some(piece) if piece.length == word.len() => piece.kind.as_str(),
                Some(_) => "a longer token",
                None => "nothing",
            })
            .collect()
    }

    fn assert_one_kind(&self, word: &str, count: usize, kind: &str) {
        assert_eq!(self.kinds_of(word), vec![kind; count], "`{word}`");
    }
}

const MIX: &str = "fn mix(h : u32x4) : u32x4 {
  var v = h;
  v = v ^ (v >>> 16);
  v = v * 3;
  return v;
}
";

/// The shift count is a scalar spread over the lanes, an operation the author did
/// not write: it must not paint the shift it stands for.
#[test]
fn test_a_vector_shift_leaves_its_operands_their_colour() {
    let painting = Painting::of(MIX);
    painting.assert_one_kind("v", 7, "variable");
    painting.assert_one_kind("h", 2, "parameter");
    painting.assert_one_kind("16", 1, "number");
}

const COUNTER: &str = "class Log { pub n : i32 = 0; }
struct Pair { left : i32; right : i32; }
class Counter {
  log : Shared<Log>;
  pub total : i32;
  Counter(log : Shared<Log>) { self.log = log; self.total = 0; }
  /// Adds.
  pub fn add(self, mut pair : Pair) : void {
    pair.left = pair.right;
    self.total = self.total + pair.left;
  }
}
fn main() : i32 {
  let counter : Counter = new Counter(share new Log());
  counter.add(Pair { left: 1, right: 2 });
  return counter.total;
}
";

#[test]
fn test_a_field_has_one_colour_read_written_labelled_or_declared() {
    let painting = Painting::of(COUNTER);
    painting.assert_one_kind("total", 5, "property");
    painting.assert_one_kind("left", 4, "property");
    painting.assert_one_kind("right", 3, "property");
}

#[test]
fn test_a_type_has_one_colour_and_a_wrapper_is_one() {
    let painting = Painting::of(COUNTER);
    painting.assert_one_kind("Shared", 2, "class");
    painting.assert_one_kind("Log", 4, "class");
    painting.assert_one_kind("Counter", 4, "class");
    painting.assert_one_kind("Pair", 3, "struct");
}

#[test]
fn test_a_method_has_one_colour_declared_or_called() {
    let painting = Painting::of(COUNTER);
    painting.assert_one_kind("add", 2, "method");
}

#[test]
fn test_a_verb_of_ownership_is_a_keyword_and_a_name_elsewhere() {
    assert_eq!(Painting::of(COUNTER).kinds_of("share"), ["keyword"]);
    let source = "fn f(share : i32) : i32 { return share + 1; }\n";
    Painting::of(source).assert_one_kind("share", 2, "parameter");
}

/// Every piece is one word or one literal, and starts after the one before it ends.
#[test]
fn test_pieces_never_overlap() {
    for source in [MIX, COUNTER, HOLES] {
        let painting = Painting::of(source);
        for pair in painting.pieces.windows(2) {
            let end = pair[0].offset + pair[0].length;
            assert!(end <= pair[1].offset, "overlap at byte {end} of:\n{source}");
        }
    }
}

const HOLES: &str = "fn greet(name : string) : string {
  return \"hi ${name.trim()} !\";
}
";

#[test]
fn test_the_code_in_a_string_is_painted_as_code() {
    let painting = Painting::of(HOLES);
    painting.assert_one_kind("name", 2, "parameter");
    painting.assert_one_kind("trim", 1, "method");
    let quote = HOLES.find("\"hi").expect("the string");
    let before = painting.piece_at(quote).expect("the text before the hole");
    assert_eq!((before.kind.as_str(), before.length), ("string", 4));
    let after = HOLES.find(" !\"").expect("the text after the hole");
    assert_eq!(
        painting.piece_at(after).map(|p| p.kind.as_str()),
        Some("string")
    );
}

/// The colours are there at once, and landing the analysis changes none of them in
/// a file that declares what it names.
#[test]
fn test_an_analysis_changes_no_kind_the_text_already_told() {
    for source in [MIX, COUNTER, HOLES] {
        let (before, after) = (Painting::before_analysis(source), Painting::of(source));
        assert_eq!(before.pieces.len(), after.pieces.len());
        for (early, late) in before.pieces.iter().zip(&after.pieces) {
            assert_eq!(early.offset, late.offset);
            let word = &source[early.offset..early.offset + early.length];
            let is_a_type = ["class", "struct"].contains(&early.kind.as_str());
            assert!(
                early.kind == late.kind || is_a_type,
                "`{word}` went from {} to {}",
                early.kind,
                late.kind
            );
        }
    }
}

const SHAPES: &str = "enum Shape { Side(i32), Empty }
const LIMIT : i32 = 4;
fn size(shape : Shape) : i32 {
  return match shape {
    Shape::Side(side) => side + LIMIT,
    Shape::Empty => 0
  };
}
";

#[test]
fn test_variants_constants_and_bound_names_have_their_own_kinds() {
    let painting = Painting::of(SHAPES);
    painting.assert_one_kind("Shape", 4, "enum");
    painting.assert_one_kind("Side", 2, "enumMember");
    painting.assert_one_kind("Empty", 2, "enumMember");
    painting.assert_one_kind("LIMIT", 2, "variable");
    painting.assert_one_kind("side", 2, "variable");
    let readonly = legend()
        .token_modifiers
        .iter()
        .position(|m| *m == SemanticTokenModifier::READONLY)
        .expect("in the legend");
    let constant = SHAPES.rfind("LIMIT").expect("the use");
    let constant = painting.piece_at(constant).expect("painted");
    assert_ne!(constant.modifiers & (1 << readonly), 0);
}

#[test]
fn test_an_import_over_several_lines_paints_modules_and_names() {
    let painting = Painting::before_analysis(
        "pub use crate::{\n  grid::Cell,\n  tools::{measure as gauge, LIMIT},\n};\n",
    );
    painting.assert_one_kind("grid", 1, "namespace");
    painting.assert_one_kind("tools", 1, "namespace");
    painting.assert_one_kind("Cell", 1, "class");
    painting.assert_one_kind("measure", 1, "function");
    painting.assert_one_kind("gauge", 1, "function");
    painting.assert_one_kind("as", 1, "keyword");
}

/// A text cut anywhere is still painted, each piece inside it.
#[test]
fn test_a_text_cut_anywhere_is_painted_without_a_crash() {
    for source in [COUNTER, HOLES, SHAPES] {
        for end in 0..source.len() {
            let doc = Document::new(&source[..end], 1);
            let tokens = semantic_tokens::tokens(&doc);
            assert!(tokens.data.iter().all(|t| t.length > 0), "cut at {end}");
        }
    }
}
