//! A missing `;` must not make a later, validly-declared variable resolve to
//! "Undefined variable" (E0002) / an error-recovery placeholder. Reproduces
//! the editor report where `gravityFrames` went undefined after a dropped
//! terminator elsewhere in the function body.

use axle_lsp::analysis::analyze_once;

const PATH: &str = "/tmp/scratch.axle";

const SRC: &str = "\
fn main() : void {
  let gravityFrames : i32 = 30;
  let gravity : i32 = 0;
  gravity = gravity + 1
  if (gravity >= gravityFrames) {
    gravity = 0;
  }
}
";

/// Closer to the editor screenshot: `gravityFrames` is a *parameter*, the body
/// has an `if / else if` chain with method calls, and the dropped `;` sits just
/// before the block that reads `gravityFrames`.
const SRC_SCREENSHOT: &str = "\
fn loop(game : i32, gravityFrames : i32) : void {
  let gravity : i32 = 0;
  let act : i32 = 5;
  if (act == 1) {
    gravity = 0;
  } else if (act == 2) {
    gravity = 1;
  }
  gravity = gravity + 1
  if (gravity >= gravityFrames) {
    gravity = 0;
  }
}
";

#[test]
fn test_missing_semicolon_keeps_parameter_in_scope() {
    let report = analyze_once(SRC_SCREENSHOT, PATH);
    assert!(
        !report.parse_errors.is_empty(),
        "missing `;` must be reported"
    );
    let undefined = report
        .semantic_errors
        .iter()
        .any(|e| e.message.contains("gravityFrames"));
    assert!(
        !undefined,
        "a missing `;` must not undefine the `gravityFrames` parameter; sema errors: {:?}",
        report
            .semantic_errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_missing_semicolon_does_not_undefine_a_later_variable() {
    let report = analyze_once(SRC, PATH);
    // The missing `;` after `gravity = gravity + 1` must be reported...
    assert!(
        !report.parse_errors.is_empty(),
        "the missing `;` must still be a parse error"
    );
    // ...but `gravityFrames`, declared on line 1, must NOT become an undefined
    // variable: recovery has to keep the declaration and the later use bound.
    let undefined_gravity = report
        .semantic_errors
        .iter()
        .any(|e| e.message.contains("gravityFrames"));
    assert!(
        !undefined_gravity,
        "a missing `;` must not undefine `gravityFrames`; sema errors: {:?}",
        report
            .semantic_errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );
}
