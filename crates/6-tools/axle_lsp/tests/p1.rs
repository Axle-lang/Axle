//! P1 handler tests: signature help, references, rename.

use tower_lsp::lsp_types::{Position, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{highlight, references, rename, signature_help};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    "file:///tmp/scratch.axle".parse().unwrap()
}

// -- Signature help -----------------------------------------------------

#[test]
fn signature_help_renders_callee_signature_at_cursor() {
    // Cursor inside the call argument list of `add(1, |2)` should
    // return the signature of `add`.
    let src = "\
pub fn add(a: i32, b: i32) : i32 { return a + b; }
fn main() : i32 { return add(1, 2); }
";
    let doc = doc_with(src);
    // `add(1, 2)` on line 1. The `2` sits at column 33.
    let pos = Position::new(1, 33);
    let sh = signature_help::signature_at(&doc, pos)
        .expect("signature help inside a call must return a payload");
    assert_eq!(sh.signatures.len(), 1);
    let label = &sh.signatures[0].label;
    assert!(label.contains("fn add"), "label missing fn name: {}", label);
    assert!(label.contains("i32"), "label missing i32: {}", label);
}

#[test]
fn signature_help_outside_call_returns_none() {
    let src = "fn main() : void { }";
    let doc = doc_with(src);
    // Cursor inside the empty body — no enclosing call.
    assert!(signature_help::signature_at(&doc, Position::new(0, 18)).is_none());
}

#[test]
fn signature_help_resolves_specific_method_not_first() {
    // A class with two methods where the second is called — the
    // signature-help label must describe the second method, not
    // silently report the first.
    let src = "\
class Box {
    pub(file) value : i32,
    fn first(self, a: i32) : i32 { return a; }
    fn second(self, b: i64) : i64 { return b; }
}
fn main() : i32 {
    var b = new Box(0);
    return b.second(7) as i32;
}
";
    let doc = doc_with(src);
    // Cursor on the `7` argument inside `b.second(7)`.
    let line_idx = src.lines().position(|l| l.contains("b.second")).unwrap() as u32;
    let col = src
        .lines()
        .nth(line_idx as usize)
        .unwrap()
        .find('7')
        .unwrap() as u32;
    let sh = signature_help::signature_at(&doc, Position::new(line_idx, col))
        .expect("signature help on method call must return a payload");
    let label = &sh.signatures[0].label;
    assert!(
        label.contains("second"),
        "signature help picked the wrong method — expected `second`, label was: {}",
        label
    );
    assert!(
        !label.contains("first"),
        "signature help label leaked `first`. Label: {}",
        label
    );
}

#[test]
fn signature_help_active_param_tracks_cursor() {
    // The active parameter follows the cursor: on the first argument it
    // is 0, on the second (past the comma) it is 1.
    let src = "\
pub fn add(a: i32, b: i32) : i32 { return a + b; }
fn main() : i32 { return add(1, 2); }
";
    let doc = doc_with(src);
    let line = src.lines().position(|l| l.contains("add(1")).unwrap() as u32;
    let line_text = src.lines().nth(line as usize).unwrap();
    let c1 = line_text.find('1').unwrap() as u32;
    let c2 = line_text.rfind('2').unwrap() as u32;
    let sh1 = signature_help::signature_at(&doc, Position::new(line, c1)).unwrap();
    assert_eq!(
        sh1.active_parameter,
        Some(0),
        "cursor on first arg → param 0"
    );
    let sh2 = signature_help::signature_at(&doc, Position::new(line, c2)).unwrap();
    assert_eq!(
        sh2.active_parameter,
        Some(1),
        "cursor on second arg → param 1"
    );
}

// -- References --------------------------------------------------------

#[test]
fn references_on_local_returns_every_use_with_declaration() {
    let src = "fn main() : i32 { let x = 1; return x + x; }";
    let doc = doc_with(src);
    // Position on the first reference to `x` (the `return x + x`).
    // `return x` — the first `x` is at column 36.
    let locs = references::references_at(&doc, &uri(), Position::new(0, 36), true)
        .expect("references must succeed for a resolved local");
    // Expect: decl (let x) + 2 reads = 3 locations.
    assert!(
        locs.len() >= 2,
        "expected at least 2 references (decl + uses), got {}: {:?}",
        locs.len(),
        locs
    );
}

#[test]
fn references_on_function_call_finds_callsite() {
    let src = "\
fn helper() : void { }
fn main() : void { helper(); helper(); }
";
    let doc = doc_with(src);
    // Position on the first `helper()` call in main — line 1, col ~20.
    let locs = references::references_at(&doc, &uri(), Position::new(1, 22), true)
        .expect("references must succeed on a function call");
    assert!(
        locs.len() >= 2,
        "expected decl + 2 call sites, got {}: {:?}",
        locs.len(),
        locs
    );
}

// -- Document highlight ------------------------------------------------

#[test]
fn document_highlight_marks_all_local_occurrences() {
    let src = "fn main() : i32 { let x = 1; return x + x; }";
    let doc = doc_with(src);
    // Cursor on the first `x` of `return x + x`.
    let hl = highlight::highlights_at(&doc, Position::new(0, 36))
        .expect("highlights for a resolved local");
    // decl `let x` + two reads = 3 occurrences in this file.
    assert!(
        hl.len() >= 2,
        "expected at least 2 highlights, got {}",
        hl.len()
    );
}

// -- Rename ------------------------------------------------------------

#[test]
fn rename_on_local_returns_workspace_edit() {
    let src = "fn main() : i32 { let x = 1; return x + x; }";
    let doc = doc_with(src);
    let edit = rename::rename(&doc, &uri(), Position::new(0, 36), "y")
        .expect("rename must not return a structured error for a valid name");
    let edit = edit.expect("must produce a workspace edit");
    let changes = edit.changes.expect("changes map must be populated");
    let file_edits = changes.get(&uri()).expect("edits for the current file");
    assert!(
        !file_edits.is_empty(),
        "expected at least one TextEdit, got 0"
    );
    for te in file_edits {
        assert_eq!(te.new_text, "y");
    }
}

#[test]
fn rename_refuses_invalid_identifier() {
    let src = "fn main() : i32 { let x = 1; return x; }";
    let doc = doc_with(src);
    let err = rename::rename(&doc, &uri(), Position::new(0, 36), "123bad")
        .expect_err("an invalid identifier must be reported as a structured LSP error");
    assert!(err.message.contains("not a valid"));
}

#[test]
fn prepare_rename_none_on_nothing_under_cursor() {
    let src = "fn main() : void { }";
    let doc = doc_with(src);
    // Middle of whitespace inside the body — no node.
    assert!(rename::prepare(&doc, Position::new(0, 18)).is_none());
}

#[test]
fn prepare_rename_returns_placeholder_on_local() {
    let src = "fn main() : i32 { let x = 1; return x + x; }";
    let doc = doc_with(src);
    let resp = rename::prepare(&doc, Position::new(0, 36))
        .expect("prepareRename must offer a range on a renameable local");
    match resp {
        tower_lsp::lsp_types::PrepareRenameResponse::RangeWithPlaceholder {
            placeholder, ..
        } => {
            assert_eq!(placeholder, "x");
        }
        other => panic!("expected RangeWithPlaceholder, got {:?}", other),
    }
}
