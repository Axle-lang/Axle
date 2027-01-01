//! Handler-level integration tests.
//!
//! Instead of spinning a full tower-lsp server with a mock stdio
//! pipe (which demands a whole JSON-RPC harness), these tests poke
//! the pure handler functions with a manually-constructed
//! [`Document`] and assert on the resulting LSP values. All the
//! hard work lives below the `async fn` boundary anyway — the
//! outer dispatcher is only a 10-line router per method.

use tower_lsp::lsp_types::{Position, SemanticTokenType, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{
    code_actions, completion, diagnostics, document_symbols, goto, hover, semantic_tokens,
    signature_help, stdlib,
};

/// The legend index a semantic-token type occupies, looked up from the
/// server's own legend rather than hard-coded — so a legend reorder can
/// never silently desync the assertions from the wire encoding.
fn tok_idx(ty: SemanticTokenType) -> u32 {
    semantic_tokens::token_types()
        .iter()
        .position(|t| *t == ty)
        .expect("token type present in the advertised legend") as u32
}

const URI: &str = "file:///tmp/scratch.axle";

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    URI.parse().unwrap()
}

#[test]
fn hover_on_bare_int_literal_returns_none() {
    // A bare literal not used as an argument carries nothing beyond its
    // type and no memory note — its hover is suppressed as noise.
    let doc = doc_with("fn main() : void { let x = 42; }");
    // "42" starts at byte 27 → the `4`. Cursor on the `2`.
    let pos = Position::new(0, 28);
    assert!(
        hover::hover_at(&doc, pos).is_none(),
        "a bare int literal should produce no hover"
    );
}

#[test]
fn hover_on_console_builtin_shows_name_and_stdlib_doc() {
    // `Console::println` resolves to a codegen builtin, not a stdlib
    // FunctionId. It must still hover with the declared `println`
    // signature and the runtime Console doc — never the bare "call — builtin".
    let src = "fn main() : void { Console::println(\"hi\"); }";
    let doc = doc_with(src);
    let h = hover::hover_at(&doc, pos_of(src, "println", 1)).expect("hover on builtin");
    let text = match h.contents {
        tower_lsp::lsp_types::HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup, got {:?}", other),
    };
    assert!(
        text.contains("fn println(") && !text.contains("call — builtin"),
        "builtin hover should name the method, not say 'call — builtin':\n{text}"
    );
    assert!(
        text.contains("newline"),
        "builtin hover should carry the Console::println stdlib doc:\n{text}"
    );
}

#[test]
fn semantic_tokens_split_static_call_path_into_class_and_method() {
    // A static-method call `Foo::bar()` must split at `::` so `Foo` is a
    // CLASS token and `bar` a FUNCTION token — regression guard for the
    // `Span::new` bug that dropped the SourceId and emitted no token at all.
    let t_function = tok_idx(SemanticTokenType::FUNCTION);
    let t_method = tok_idx(SemanticTokenType::METHOD);
    let t_class = tok_idx(SemanticTokenType::CLASS);
    let src = "class Foo { static fn bar() : void {} }\nfn main() : void { Foo::bar(); }";
    let doc = doc_with(src);
    let toks = semantic_tokens::tokens(&doc);
    let mut line = 0u32;
    let mut col = 0u32;
    let mut at: Vec<(u32, u32, u32, u32)> = Vec::new(); // (line, col, len, type)
    for t in &toks.data {
        if t.delta_line == 0 {
            col += t.delta_start;
        } else {
            line += t.delta_line;
            col = t.delta_start;
        }
        at.push((line, col, t.length, t.token_type));
    }
    // The call is on line 1: `Foo` at col 19 (len 3), `bar` at col 24.
    assert!(
        at.iter()
            .any(|&(l, c, len, ty)| l == 1 && c == 19 && len == 3 && ty == t_class),
        "`Foo` must be a class token; got {at:?}"
    );
    assert!(
        at.iter()
            .any(|&(l, c, _, ty)| l == 1 && c == 24 && (ty == t_method || ty == t_function)),
        "`bar` must be a method/function token distinct from the class; got {at:?}"
    );
}

#[test]
fn semantic_tokens_split_enum_variant_path_into_enum_and_member() {
    // `Color::Red` is a ScopedPath. It must split at `::` so `Color` is an
    // ENUM token and `Red` an ENUM_MEMBER — regression guard for the same
    // `Span::new`-drops-SourceId bug as the call path.
    let t_enum = tok_idx(SemanticTokenType::ENUM);
    let t_enum_member = tok_idx(SemanticTokenType::ENUM_MEMBER);
    let src = "enum Color { Red, Green }\nfn main() : void { var c : Color = Color::Red; }";
    let doc = doc_with(src);
    let toks = semantic_tokens::tokens(&doc);
    let mut line = 0u32;
    let mut col = 0u32;
    let mut at: Vec<(u32, u32, u32)> = Vec::new(); // (line, col, type)
    for t in &toks.data {
        if t.delta_line == 0 {
            col += t.delta_start;
        } else {
            line += t.delta_line;
            col = t.delta_start;
        }
        at.push((line, col, t.token_type));
    }
    let color_col = "fn main() : void { var c : Color = ".len() as u32;
    let red_col = color_col + "Color::".len() as u32;
    assert!(
        at.iter()
            .any(|&(l, c, ty)| l == 1 && c == color_col && ty == t_enum),
        "`Color` must be an enum token; got {at:?}"
    );
    assert!(
        at.iter()
            .any(|&(l, c, ty)| l == 1 && c == red_col && ty == t_enum_member),
        "`Red` must be an enum-member token; got {at:?}"
    );
}

/// Line/column of `needle` (plus `within` bytes into it) in `src`.
fn pos_of(src: &str, needle: &str, within: usize) -> Position {
    let idx = src.find(needle).expect("needle present") + within;
    let prefix = &src[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = (idx - prefix.rfind('\n').map(|n| n + 1).unwrap_or(0)) as u32;
    Position::new(line, col)
}

#[test]
fn hover_on_documented_call_shows_description_and_tags() {
    let src = "/** Adds two ints.\n * @param a the left addend\n * @return the sum */\n\
               pub fn add(a : i32, b : i32) : i32 { return a + b; }\n\
               fn main() : void { let r = add(1, 2); }";
    let doc = doc_with(src);
    // Cursor on the `add` of the call site in `main`.
    let h = hover::hover_at(&doc, pos_of(src, "add(1", 1)).expect("hover on call");
    let text = match h.contents {
        tower_lsp::lsp_types::HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup, got {:?}", other),
    };
    assert!(
        text.contains("fn add(a: i32, b: i32) : i32"),
        "hover on a call must show the callee's full signature, not just its return type:\n{text}"
    );
    assert!(
        text.contains("Adds two ints."),
        "missing description:\n{text}"
    );
    assert!(text.contains("**Parameters**"), "missing params:\n{text}");
    assert!(
        text.contains("the left addend"),
        "missing @param body:\n{text}"
    );
    assert!(text.contains("**Returns**"), "missing returns:\n{text}");
    assert!(text.contains("the sum"), "missing @return body:\n{text}");
}

#[test]
fn test_signature_help_parameter_carries_param_doc() {
    use tower_lsp::lsp_types::Documentation;
    let src = "/** Adds two ints.\n * @param a the left addend\n * @param b the right addend */\n\
               pub fn add(a : i32, b : i32) : i32 { return a + b; }\n\
               fn main() : void { let r = add(1, 2); }";
    let doc = doc_with(src);
    // Cursor between the two arguments of `add(1, 2)`.
    let help = signature_help::signature_at(&doc, pos_of(src, "add(1, ", 7))
        .expect("signature help on the call");
    let params = help.signatures[0]
        .parameters
        .as_ref()
        .expect("parameters present");
    let doc_text = |i: usize| match params[i].documentation.clone() {
        Some(Documentation::MarkupContent(m)) => m.value,
        other => panic!("expected markup param doc, got {:?}", other),
    };
    assert!(
        doc_text(0).contains("the left addend"),
        "first parameter should carry its @param body: {:?}",
        params[0].documentation
    );
    assert!(
        doc_text(1).contains("the right addend"),
        "second parameter should carry its @param body: {:?}",
        params[1].documentation
    );
}

#[test]
fn hover_on_stdlib_call_shows_metadata_doc() {
    // `now()` is a documented prelude free function — hovering its
    // call must surface the doc carried in the embedded metadata.
    let src = "fn main() : void { var t = now(); }";
    let doc = doc_with(src);
    let h = hover::hover_at(&doc, pos_of(src, "now(", 1)).expect("hover on stdlib call");
    let text = match h.contents {
        tower_lsp::lsp_types::HoverContents::Markup(m) => m.value,
        other => panic!("expected Markup, got {:?}", other),
    };
    assert!(
        text.contains("milliseconds since the Unix epoch"),
        "stdlib doc missing from hover:\n{text}"
    );
}

#[test]
fn code_action_offers_stdlib_auto_import() {
    use tower_lsp::lsp_types::{
        CodeActionContext, CodeActionOrCommand, CodeActionParams, Diagnostic, NumberOrString,
        PartialResultParams, Range, TextDocumentIdentifier, WorkDoneProgressParams,
    };
    let src = "fn main() : void { let m = new HashMap<i32, i32>(); }";
    let doc = doc_with(src);
    let diag = Diagnostic {
        range: Range::new(Position::new(0, 31), Position::new(0, 38)),
        code: Some(NumberOrString::String("E0002".into())),
        message: "`HashMap` is not in scope".into(),
        ..Default::default()
    };
    let params = CodeActionParams {
        text_document: TextDocumentIdentifier { uri: uri() },
        range: diag.range,
        context: CodeActionContext {
            diagnostics: vec![diag],
            only: None,
            trigger_kind: None,
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    let actions = code_actions::actions(&doc, &params);
    let import = actions.iter().find_map(|a| match a {
        CodeActionOrCommand::CodeAction(ca) if ca.title.contains("Import `HashMap`") => Some(ca),
        _ => None,
    });
    let import = import.expect("an auto-import action for HashMap");
    assert!(
        import.title.contains("std::collections"),
        "import path in title: {}",
        import.title
    );
    // The edit inserts a `use …::HashMap;` line.
    let edit = import
        .edit
        .as_ref()
        .and_then(|e| e.changes.as_ref())
        .unwrap();
    let text = &edit.values().next().unwrap()[0].new_text;
    assert!(
        text.starts_with("use std::collections") && text.contains("HashMap;"),
        "edit text: {text:?}"
    );
}

#[test]
fn stdlib_metadata_carries_recovered_docs() {
    // Guards the whole Phase-3 pipeline: build-time `/** */` scan →
    // metadata fields → embedded blob → decode. If the build scan
    // breaks, stdlib hover/completion silently lose all prose.
    let meta = stdlib::stdlib();
    let fn_docs = meta
        .modules
        .iter()
        .flat_map(|m| &m.hir.functions)
        .filter(|f| f.doc.is_some())
        .count();
    let class_docs = meta
        .modules
        .iter()
        .flat_map(|m| &m.hir.classes)
        .filter(|c| c.doc.is_some())
        .count();
    assert!(fn_docs > 0, "no stdlib function carries a recovered doc");
    assert!(class_docs > 0, "no stdlib class carries a recovered doc");
}

#[test]
fn hover_returns_none_outside_any_node() {
    let doc = doc_with("fn main() : void { }");
    // Position well past end of file.
    let pos = Position::new(100, 0);
    assert!(hover::hover_at(&doc, pos).is_none());
}

#[test]
fn goto_definition_on_local_resolves_to_declaration() {
    // The second `x` (reference in `x + 1`) should navigate to the
    // first `x` (declaration).
    let src = "fn main() : i32 { let x = 1; return x + 0; }";
    let doc = doc_with(src);
    // "return x + 0" — the `x` sits at byte 36.
    let loc = goto::definition_at(&doc, &uri(), Position::new(0, 36));
    assert!(loc.is_some(), "expected a location for the local reference");
    let loc = loc.unwrap();
    // The declaration `let x = 1` has `x` starting at byte 22; line 0.
    assert_eq!(loc.range.start.line, 0);
}

#[test]
fn goto_definition_of_a_function_lands_on_its_name_not_on_fn() {
    let src = "fn helper() : void { }
fn main() : void { helper(); }";
    let doc = doc_with(src);
    let loc = goto::definition_at(&doc, &uri(), Position::new(1, 20))
        .expect("a call resolves to its declaration");
    // `helper` follows `fn ` on line 0: columns 3 to 9.
    assert_eq!(loc.range.start, Position::new(0, 3));
    assert_eq!(loc.range.end, Position::new(0, 9));
}

/// One expression, two names: each word leads to its own declaration.
#[test]
fn test_goto_each_word_of_a_variant_path_leads_to_what_it_names() {
    let src = "enum State { Open, Shut }
fn main() : void { let s = State::Shut; }";
    let doc = doc_with(src);
    let column_of = |word: u32| {
        let found = goto::definition_at(&doc, &uri(), Position::new(1, word));
        found.expect("a declaration").range.start
    };
    assert_eq!(column_of(27), Position::new(0, 5), "State");
    assert_eq!(column_of(34), Position::new(0, 19), "Shut");
}

#[test]
fn document_symbols_lists_top_level_function() {
    let doc = doc_with("fn helper() : void { } fn main() : void { helper(); }");
    let syms = document_symbols::symbols(&doc);
    let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"main"), "missing main in {:?}", names);
    assert!(names.contains(&"helper"), "missing helper in {:?}", names);
}

#[test]
fn document_symbols_detail_shows_error_set() {
    // `IOException` is auto-imported from `std/lang`; the error set is
    // part of the function's surface and must reach the outline detail.
    let doc = doc_with("fn lookup(k : string) : i32 ! IOException { throw IOException(k); }");
    let syms = document_symbols::symbols(&doc);
    let lookup = syms
        .iter()
        .find(|s| s.name == "lookup")
        .expect("lookup symbol present");
    let detail = lookup.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("! IOException"),
        "outline detail should carry the `!` error set, got: {detail:?}"
    );
}

/// `Position` just past the first occurrence of `needle` in `source`
/// (ASCII sources only — char count equals the UTF-16 column).
fn pos_after(source: &str, needle: &str) -> Position {
    let idx = source.find(needle).expect("needle present") + needle.len();
    let prefix = &source[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    Position::new(line, col)
}

const BOX_SRC: &str = "class Box {\n\
  pub(file) v : i32,\n\
  Box() { self.v = 0; }\n\
  static fn make() : i32 { return 1; }\n\
  pub fn get(self) : i32 { return self.v; }\n\
}\n\
fn main() : void {\n\
  var b : Box = new Box();\n\
  let r : i32 = b.get();\n\
  let m : i32 = Box::make();\n\
}\n";

#[test]
fn member_completion_excludes_static_methods() {
    let doc = doc_with(BOX_SRC);
    let items = completion::items(&doc, pos_after(BOX_SRC, "let r : i32 = b."), false);
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"get"),
        "instance method `get` should be proposed on `b.`: {labels:?}"
    );
    assert!(
        labels.contains(&"v"),
        "field `v` should be proposed on `b.`: {labels:?}"
    );
    assert!(
        !labels.contains(&"make"),
        "static method `make` must NOT appear on an instance `.`: {labels:?}"
    );
}

#[test]
fn scoped_completion_shows_only_static_methods() {
    let doc = doc_with(BOX_SRC);
    let items = completion::items(&doc, pos_after(BOX_SRC, "let m : i32 = Box::"), false);
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"make"),
        "static method `make` should be proposed on `Box::`: {labels:?}"
    );
    assert!(
        !labels.contains(&"get"),
        "instance method `get` must NOT appear on `Box::`: {labels:?}"
    );
}

#[test]
fn hover_and_goto_survive_a_mid_edit_error() {
    use tower_lsp::lsp_types::Url;
    // `zz` is undefined → a semantic error. Recovering lowering keeps the
    // HIR rather than discarding the whole-file analysis, so hover / goto on
    // the valid parts still work on every keystroke.
    let src = "fn helper() : i32 { return 1; }\n\
               fn main() : void {\n\
               \x20 let x : i32 = helper();\n\
               \x20 let y = zz;\n\
               }\n";
    let doc = doc_with(src);
    assert!(
        doc.report
            .as_ref()
            .and_then(|r| r.analysis.as_ref())
            .is_some(),
        "recovering analysis must populate report.analysis even with errors"
    );
    assert!(
        hover::hover_at(&doc, pos_after(src, "let x")).is_some(),
        "hover must work on a file that has a transient error"
    );
    let uri = Url::parse("file:///tmp/scratch.axle").unwrap();
    assert!(
        goto::definition_at(&doc, &uri, pos_after(src, "= help")).is_some(),
        "go-to-definition must work on a file that has a transient error"
    );
}

#[test]
fn at_completion_proposes_doc_tags_and_annotations() {
    let src = "/** @par */\nfn f() : void {}\n";
    let items = completion::items(&doc_with(src), pos_after(src, "/** @par"), false);
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"param"),
        "`@par` should propose the `param` doc tag: {labels:?}"
    );
    assert!(
        labels.contains(&"return") && labels.contains(&"throws"),
        "doc tags missing: {labels:?}"
    );
    assert!(
        labels.contains(&"derive") && labels.contains(&"vectorize"),
        "annotation names should also be proposed after `@`: {labels:?}"
    );
}

#[test]
fn scoped_completion_on_unknown_namespace_does_not_flood() {
    // `Whatever::xyz` — an unresolvable scope must NOT fall back to the
    // bare-identifier surface (which would dump every stdlib free fn).
    let src = "fn main() : void {\n  let z = Whatever::xyz\n}\n";
    let items = completion::items(&doc_with(src), pos_after(src, "Whatever::xyz"), false);
    assert!(
        items.is_empty(),
        "an unknown `X::` scope must propose nothing, not flood: {} items",
        items.len()
    );
}

#[test]
fn hover_on_class_name_and_typed_variable_shows_axle_doc() {
    use tower_lsp::lsp_types::HoverContents;
    let src = "/** A 2D point. */\nclass Point {\n  x : i32,\n  Point(x : i32) { self.x = x; }\n}\nfn main() : void {\n  var p : Point = new Point(3);\n}\n";
    let doc = doc_with(src);
    let text = |p| match hover::hover_at(&doc, p).map(|h| h.contents) {
        Some(HoverContents::Markup(m)) => m.value,
        _ => "<<none>>".to_string(),
    };
    // Hover the class name in its declaration.
    let on_name = text(pos_after(src, "class Poin"));
    assert!(
        on_name.contains("A 2D point."),
        "class-declaration hover should show its axle-doc: {on_name}"
    );
    // Hover the `p` binding — its user type's doc surfaces.
    let on_var = text(pos_after(src, "var p"));
    assert!(
        on_var.contains("A 2D point."),
        "variable hover should surface the user type's axle-doc: {on_var}"
    );
}

#[test]
fn completion_includes_keywords_and_stdlib_and_user_symbols() {
    use tower_lsp::lsp_types::Position;
    let doc = doc_with("fn my_helper() : void { }");
    // Bare-identifier context: cursor on line 0 col 0 → empty
    // prefix, no `.`/`::`, so the handler returns keywords +
    // snippets + user fns + stdlib free fns / types / classes.
    let items = completion::items(&doc, Position::new(0, 0), false);
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"fn"), "missing keyword `fn`");
    assert!(labels.contains(&"let"), "missing keyword `let`");
    assert!(labels.contains(&"my_helper"), "missing user symbol");
    // Stdlib classes are surfaced as their bare names — `ArrayList`,
    // `Console`, etc. The mangled `ArrayList.new` form is reached only
    // through member completion on a receiver of that type.
    assert!(
        labels.iter().any(|l| *l == "Console" || *l == "ArrayList"),
        "expected a stdlib class label in {:?}",
        labels
    );
}

#[test]
fn completion_in_a_statement_position_offers_no_declaration_exception_or_internal() {
    use tower_lsp::lsp_types::Position;
    let doc = doc_with(
        "fn main() : void {
    
}
",
    );
    let items = completion::items(&doc, Position::new(1, 4), false);
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    for banned in ["trait", "class", "struct", "pub", "TimeoutException"] {
        assert!(
            !labels.contains(&banned),
            "`{banned}` has no place in a body"
        );
    }
    assert!(
        labels.iter().all(|l| !l.starts_with("__")),
        "an internal name leaked into the list"
    );
    assert!(labels.contains(&"return"), "statements keep their keywords");
}

#[test]
fn completion_after_a_declaring_word_offers_nothing() {
    use tower_lsp::lsp_types::Position;
    let doc = doc_with(
        "fn main() : void {
    var mu
}
",
    );
    let items = completion::items(&doc, Position::new(1, 10), false);
    assert!(
        items.is_empty(),
        "a fresh name has no candidate, got {} items",
        items.len()
    );
}

#[test]
fn document_with_sema_error_still_publishes_the_report() {
    // `undefined_var` is unbound → E0002.
    let src = "fn main() : void { let x = undefined_var; }";
    let doc = doc_with(src);
    let report = doc.report.as_ref().unwrap();
    assert!(!report.is_clean());
    assert!(
        !report.semantic_errors.is_empty(),
        "expected semantic errors"
    );
}

#[test]
fn diagnostics_carry_a_source_range() {
    let src = "fn main() : void { let x = undefined_var; }";
    let doc = doc_with(src);
    let report = doc.report.as_ref().unwrap();
    let diags = diagnostics::collect_for_source(report, report.source_id);
    assert!(!diags.is_empty());
    // Range must lie inside line 0 (the single-line source).
    assert_eq!(diags[0].range.start.line, 0);
    assert!(diags[0].range.end.character > diags[0].range.start.character);
}
