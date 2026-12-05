//! A local or parameter renamed to the name of a global or a free function
//! would capture every read of that symbol in its own scope; the rename is
//! refused, while a name nothing else answers to still goes through.

use tower_lsp::lsp_types::{Position, Url, WorkspaceEdit};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::rename;

const GLOBAL_SOURCE: &str = "const count : i32 = 3;\nfn main() : i32 {\n    let a : i32 = 1;\n    let b : i32 = count + a;\n    return b;\n}\n";
const FUNCTION_SOURCE: &str = "fn helper() : i32 {\n    return 1;\n}\nfn main(p : i32) : i32 {\n    let a : i32 = helper();\n    return a + p;\n}\n";

fn rename_at(src: &str, needle: &str, new_name: &str) -> Result<Option<WorkspaceEdit>, String> {
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, "/tmp/scratch.axle"));
    let byte = src.find(needle).expect("needle present");
    let before = &src[..byte];
    let line = u32::try_from(before.matches('\n').count()).unwrap();
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let column = u32::try_from(byte - line_start).unwrap();
    let uri = Url::parse("file:///tmp/scratch.axle").unwrap();
    rename::rename(&doc, &uri, Position::new(line, column), new_name)
        .map_err(|e| e.message.to_string())
}

#[test]
fn test_rename_local_to_global_name_is_refused() {
    let result = rename_at(GLOBAL_SOURCE, "a;", "count");
    assert!(
        result
            .as_ref()
            .is_err_and(|m| !m.contains("can't be renamed")),
        "the global would be captured, got {result:?}"
    );
}

#[test]
fn test_rename_local_to_free_function_name_is_refused() {
    let result = rename_at(FUNCTION_SOURCE, "a + p", "helper");
    assert!(
        result
            .as_ref()
            .is_err_and(|m| !m.contains("can't be renamed")),
        "the call would be captured, got {result:?}"
    );
}

#[test]
fn test_rename_parameter_to_free_function_name_is_refused() {
    let result = rename_at(FUNCTION_SOURCE, "p;", "helper");
    assert!(
        result
            .as_ref()
            .is_err_and(|m| !m.contains("can't be renamed")),
        "the call would be captured, got {result:?}"
    );
}

#[test]
fn test_rename_local_to_unused_name_succeeds() {
    let result = rename_at(GLOBAL_SOURCE, "a;", "delta");
    assert!(matches!(result, Ok(Some(_))), "got {result:?}");
}
