//! Rename scope rules that cross declarations: a free function may not take the
//! name of a global, and a method may not be renamed on its own while a method of
//! the same name sits on its inheritance line, nor to a name that line declares.

use tower_lsp::lsp_types::{Position, Url, WorkspaceEdit};

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::rename;

const GLOBAL_AND_FUNCTION: &str = "const count : i32 = 3;\nfn helper() : i32 { return 1; }\nfn main() : i32 { return helper() + count; }\n";

const OVERRIDE: &str = "class Base {\n    fn area(self) : i32 { return 1; }\n}\nclass Derived extends Base {\n    fn area(self) : i32 { return 2; }\n}\nfn main() : i32 {\n    var b : Base = new Derived();\n    var d : Derived = new Derived();\n    return b.area() + d.area();\n}\n";

const DERIVED_DECLARES_NEW_NAME: &str = "class Base {\n    fn area(self) : i32 { return 1; }\n}\nclass Derived extends Base {\n    fn size(self) : i32 { return 2; }\n}\nfn main() : i32 {\n    var b : Base = new Base();\n    return b.area();\n}\n";

const UNRELATED_CLASSES: &str = "class First {\n    fn go(self) : i32 { return 1; }\n}\nclass Second {\n    fn go(self) : i32 { return 2; }\n}\nfn main() : i32 {\n    var f : First = new First();\n    return f.go();\n}\n";

/// Rename the identifier `name_offset` bytes into the first `needle`.
fn rename_at(
    src: &str,
    needle: &str,
    name_offset: usize,
    new_name: &str,
) -> Result<Option<WorkspaceEdit>, String> {
    let mut doc = Document::new(src, 1);
    doc.report = Some(analyze_once(src, "/tmp/scratch.axle"));
    let byte = src.find(needle).expect("needle present") + name_offset;
    let before = &src[..byte];
    let line = u32::try_from(before.matches('\n').count()).unwrap();
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let column = u32::try_from(byte - line_start).unwrap();
    let uri = Url::parse("file:///tmp/scratch.axle").unwrap();
    rename::rename(&doc, &uri, Position::new(line, column), new_name)
        .map_err(|e| e.message.to_string())
}

#[test]
fn test_rename_function_to_global_name_is_refused() {
    let result = rename_at(GLOBAL_AND_FUNCTION, "helper() +", 0, "count");
    assert!(
        result
            .as_ref()
            .is_err_and(|m| m.contains("already declared")),
        "the global would be declared twice, got {result:?}"
    );
}

#[test]
fn test_rename_function_to_unused_name_succeeds() {
    let result = rename_at(GLOBAL_AND_FUNCTION, "helper() +", 0, "assist");
    assert!(matches!(result, Ok(Some(_))), "got {result:?}");
}

#[test]
fn test_rename_overridden_method_is_refused() {
    let result = rename_at(OVERRIDE, "b.area()", 2, "size");
    assert!(
        result.as_ref().is_err_and(|m| m.contains("overrides")),
        "renaming the base alone would end the override, got {result:?}"
    );
}

#[test]
fn test_rename_overriding_method_is_refused() {
    let result = rename_at(OVERRIDE, "d.area()", 2, "size");
    assert!(
        result.as_ref().is_err_and(|m| m.contains("overrides")),
        "renaming the override alone would end the override, got {result:?}"
    );
}

#[test]
fn test_rename_method_to_a_name_a_subclass_declares_is_refused() {
    let result = rename_at(DERIVED_DECLARES_NEW_NAME, "b.area()", 2, "size");
    assert!(
        result
            .as_ref()
            .is_err_and(|m| m.contains("already declared")),
        "the subclass method would become an override, got {result:?}"
    );
}

#[test]
fn test_rename_method_of_an_unrelated_class_with_the_same_name_succeeds() {
    let result = rename_at(UNRELATED_CLASSES, "f.go()", 2, "run");
    assert!(matches!(result, Ok(Some(_))), "got {result:?}");
}
