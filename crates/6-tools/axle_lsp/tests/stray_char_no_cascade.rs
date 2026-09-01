//! A stray character inside a class body must stay a *local* parse error.
//! Reproduces the editor report where one mistyped token reddened the whole
//! file: the parser used to drop the entire enclosing class, so every
//! reference to it (its type, its methods) became an undefined-name error
//! across the merged compilation unit — colours and resolution collapsed.
//!
//! With per-member recovery the class keeps its other members, its name stays
//! registered, and downstream references still resolve. The stray token is the
//! only diagnostic; it never cascades.

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::semantic_tokens;

const PATH: &str = "/tmp/scratch.axle";

/// `Engine` has a stray `%` between two well-formed members; `Car` then
/// references `Engine` (as a field type, a constructor parameter, and a method
/// call). Before recovery, the `%` discarded all of `Engine`, so every use of
/// it in `Car` went undefined. `Car` carries a constructor so the stray token
/// is the fixture's only fault (a reference field with none is E0740).
const SRC: &str = "\
class Engine {
  power : i32,
  %
  pub fn rev(self) : i32 { return self.power; }
}
class Car {
  engine : Engine,
  constructor(own engine : Engine) { self.engine = engine; }
  fn go(self) : i32 {
    let e : Engine = new Engine();
    return e.rev();
  }
}
";

#[test]
fn test_stray_char_keeps_analysis() {
    let report = analyze_once(SRC, PATH);
    assert!(
        report.analysis.is_some(),
        "recovery must keep an analysis despite the stray char"
    );
    assert!(
        !report.parse_errors.is_empty(),
        "the stray `%` must still be reported as a parse error"
    );
}

#[test]
fn test_stray_char_does_not_cascade_into_undefined_engine() {
    let report = analyze_once(SRC, PATH);
    // The dropped-class signature: `Car` losing `Engine` would raise
    // undefined-name errors naming `Engine`. None must mention it — the class
    // survived the stray token, so its references still resolve.
    let offenders: Vec<&str> = report
        .semantic_errors
        .iter()
        .filter(|e| e.message.contains("Engine"))
        .map(|e| e.message.as_str())
        .collect();
    assert!(
        offenders.is_empty(),
        "a stray char in `Engine`'s body must not cascade into undefined-`Engine` \
         errors in `Car`; got: {offenders:?}"
    );
}

#[test]
fn test_stray_char_keeps_semantic_tokens() {
    let mut doc = Document::new(SRC, 1);
    doc.report = Some(analyze_once(SRC, PATH));
    let toks = semantic_tokens::tokens(&doc);
    assert!(
        !toks.data.is_empty(),
        "a stray char must not blank the semantic-token colouring of the file"
    );
}
