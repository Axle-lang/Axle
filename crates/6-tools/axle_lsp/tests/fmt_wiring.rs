//! Formatting wiring: minimal edits, range scope, refusals as values, and the
//! client's indentation preference.

use std::fs;

use ropey::Rope;
use tower_lsp::lsp_types::{Position, Range, TextEdit};

use axle_fmt::FmtConfig;
use axle_lsp::formatting::{
    format_document, ClientFormatting, FormatOutcome, FormatRefusal, FormatRequest, FormatScope,
    Indentation,
};

const DEFAULT_CLIENT: ClientFormatting = ClientFormatting {
    tab_size: 4,
    indentation: Indentation::Spaces,
};

fn request(text: &str, scope: FormatScope) -> FormatRequest {
    FormatRequest {
        text: text.to_string(),
        rope: Rope::from_str(text),
        path: None,
        client: DEFAULT_CLIENT,
        scope,
    }
}

/// The byte offset of an editor position.
fn byte_of(src: &str, pos: Position) -> usize {
    let line_start: usize = src
        .split_inclusive('\n')
        .take(pos.line as usize)
        .map(str::len)
        .sum();
    let mut units = 0u32;
    let mut offset = line_start;
    for ch in src[line_start..].chars() {
        if units >= pos.character {
            break;
        }
        units += ch.len_utf16() as u32;
        offset += ch.len_utf8();
    }
    offset
}

/// `text` with `edits` applied (edits do not overlap; applied back to front).
fn apply(text: &str, edits: &[TextEdit]) -> String {
    let mut out = text.to_string();
    let mut ordered: Vec<&TextEdit> = edits.iter().collect();
    ordered.sort_by_key(|e| std::cmp::Reverse((e.range.start.line, e.range.start.character)));
    for e in ordered {
        let (start, end) = (byte_of(text, e.range.start), byte_of(text, e.range.end));
        out.replace_range(start..end, &e.new_text);
    }
    out
}

fn expect_edits(outcome: FormatOutcome) -> Vec<TextEdit> {
    match outcome {
        FormatOutcome::Edits(edits) => edits,
        other => panic!("expected edits, got {other:?}"),
    }
}

const THREE_FUNCTIONS: &str = "fn a() : i32 {\n    return 1;\n}\n\nfn b() : i32 {\n    return 2;\n}\n\nfn c() : i32 {\n    return 3;\n}\n";

fn canonical(text: &str) -> String {
    axle_fmt::format_source(text, &FmtConfig::default()).expect("fixture parses")
}

#[test]
fn test_format_one_misformatted_line_yields_one_line_sized_edit() {
    let formatted = canonical(THREE_FUNCTIONS);
    assert!(
        formatted.contains("return 2;"),
        "fixture shape: {formatted}"
    );
    let messy = formatted.replacen("return 2;", "return   2 ;", 1);
    let edits = expect_edits(format_document(&request(&messy, FormatScope::Document)));
    assert_eq!(
        edits.len(),
        1,
        "one hunk, not a whole-document replace: {edits:?}"
    );
    let span = edits[0].range;
    assert!(
        span.end.line - span.start.line <= 1,
        "the edit spans only the changed line: {span:?}"
    );
    assert_eq!(apply(&messy, &edits), formatted);
}

#[test]
fn test_format_already_formatted_text_is_unchanged() {
    let formatted = canonical(THREE_FUNCTIONS);
    let outcome = format_document(&request(&formatted, FormatScope::Document));
    assert!(matches!(outcome, FormatOutcome::Unchanged), "{outcome:?}");
}

#[test]
fn test_format_unparsable_buffer_is_a_refusal_not_an_empty_answer() {
    let outcome = format_document(&request("fn main( {", FormatScope::Document));
    match outcome {
        FormatOutcome::Refused(FormatRefusal::Source { count, .. }) => assert!(count >= 1),
        other => panic!("expected a source refusal, got {other:?}"),
    }
}

#[test]
fn test_format_non_ascii_line_positions_are_utf16_units() {
    let source = "fn main() : i32 {\n    let s = \"\u{1F600}é\";   \n    return 0;\n}\n";
    let formatted = canonical(source);
    let edits = expect_edits(format_document(&request(source, FormatScope::Document)));
    assert_eq!(apply(source, &edits), formatted);
}

#[test]
fn test_format_range_keeps_only_the_hunks_touching_the_range() {
    let messy = "fn   a( ) : i32 { return 1; }\n\nfn   b( ) : i32 { return 2; }\n";
    let first_line = Range::new(Position::new(0, 0), Position::new(0, 5));
    let edits = expect_edits(format_document(&request(
        messy,
        FormatScope::Range(first_line),
    )));
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(edits[0].range.start.line, 0);
    let whole = expect_edits(format_document(&request(messy, FormatScope::Document)));
    assert_eq!(
        whole.len(),
        2,
        "the whole-document request edits both: {whole:?}"
    );
}

#[test]
fn test_format_range_past_the_document_is_refused() {
    let far = Range::new(Position::new(0, 0), Position::new(999, 0));
    let outcome = format_document(&request(
        "fn a( ) : i32 { return 1; }\n",
        FormatScope::Range(far),
    ));
    assert!(matches!(
        outcome,
        FormatOutcome::Refused(FormatRefusal::RangeOutsideDocument)
    ));
}

#[test]
fn test_format_client_tab_size_applies_to_a_buffer_without_a_project() {
    let source = "fn main() : i32 {\nreturn 0;\n}\n";
    let two = FormatRequest {
        client: ClientFormatting {
            tab_size: 2,
            indentation: Indentation::Spaces,
        },
        ..request(source, FormatScope::Document)
    };
    let edits = expect_edits(format_document(&two));
    let result = apply(source, &edits);
    assert!(result.contains("\n  return 0;\n"), "{result:?}");
    assert!(!result.contains("\n    return 0;"), "{result:?}");

    let tabs = FormatRequest {
        client: ClientFormatting {
            tab_size: 4,
            indentation: Indentation::Tabs,
        },
        ..request(source, FormatScope::Document)
    };
    let result = apply(source, &expect_edits(format_document(&tabs)));
    assert!(result.contains("\n\treturn 0;\n"), "{result:?}");
}

#[test]
fn test_format_unreadable_fmt_table_is_a_config_refusal() {
    let dir = std::env::temp_dir().join(format!("axle_lsp_fmt_wiring_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).expect("scratch project");
    fs::write(
        dir.join("axle.toml"),
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[fmt]\nuse_sort = \"sideways\"\n",
    )
    .expect("manifest");
    let source_text = "fn   main( ) : i32 { return 0; }\n";
    let source_path = dir.join("src").join("main.axle");
    fs::write(&source_path, source_text).expect("source");
    let with_project = FormatRequest {
        path: Some(source_path),
        ..request(source_text, FormatScope::Document)
    };
    let outcome = format_document(&with_project);
    let _ = fs::remove_dir_all(&dir);
    match outcome {
        FormatOutcome::Refused(FormatRefusal::Config { message }) => {
            assert!(message.contains("use_sort"), "{message}");
        }
        other => panic!("expected a config refusal, got {other:?}"),
    }
    // With no project to read, the defaults apply and the text is reformatted.
    let loose = format_document(&request(source_text, FormatScope::Document));
    assert!(matches!(loose, FormatOutcome::Edits(_)), "{loose:?}");
}
