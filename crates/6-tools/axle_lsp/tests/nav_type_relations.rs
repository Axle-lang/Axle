//! Implementation / subtype relations and `workspace/symbol` uniqueness.

use dashmap::DashMap;
use tower_lsp::lsp_types::Url;

use axle_hir::program::HirTypeDef;
use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{type_nav, workspace_symbols};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

const AREA_SRC: &str = "trait Area {\n    fn area(self) : i32;\n}\nstruct Rect : Area {\n    w : i32;\n    fn area(self) : i32 {\n        return self.w;\n    }\n}\nclass Disc : Area {\n    r : i32,\n    constructor(r : i32) { self.r = r; }\n    fn area(self) : i32 {\n        return self.r;\n    }\n}\nfn main() : i32 {\n    return 0;\n}\n";

fn type_name(def: &HirTypeDef) -> &str {
    match def {
        HirTypeDef::Struct { name, .. }
        | HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name,
    }
}

#[test]
fn test_implementors_of_a_trait_include_struct_implementors() {
    let doc = doc_with(AREA_SRC);
    let hir = &doc
        .report
        .as_ref()
        .and_then(|r| r.analysis.as_ref())
        .expect("analysis")
        .hir;
    let area = hir
        .types
        .iter()
        .find(|(_, def)| matches!(def, HirTypeDef::Trait { name, .. } if name == "Area"))
        .map(|(tid, _)| *tid)
        .expect("trait Area is registered");
    let mut names: Vec<&str> = type_nav::implementors(hir, area)
        .into_iter()
        .filter_map(|tid| hir.types.iter().find(|(id, _)| *id == tid))
        .map(|(_, def)| type_name(def))
        .collect();
    names.sort_unstable();
    assert_eq!(names, vec!["Disc", "Rect"]);
}

#[test]
fn test_workspace_symbol_listed_once_when_two_open_documents_share_a_file() {
    let source =
        "fn helper() : i32 {\n    return 1;\n}\nfn main() : i32 {\n    return helper();\n}\n";
    let documents: DashMap<Url, Document> = DashMap::new();
    documents.insert("file:///tmp/a.axle".parse().unwrap(), doc_with(source));
    documents.insert("file:///tmp/b.axle".parse().unwrap(), doc_with(source));
    let found = workspace_symbols::search(&documents, "helper");
    assert_eq!(
        found.len(),
        1,
        "one symbol, not one per open document: {found:?}"
    );
}

#[test]
fn test_workspace_symbol_search_still_finds_a_symbol_in_a_single_document() {
    let source = "fn helper() : i32 {\n    return 1;\n}\n";
    let documents: DashMap<Url, Document> = DashMap::new();
    documents.insert("file:///tmp/a.axle".parse().unwrap(), doc_with(source));
    let found = workspace_symbols::search(&documents, "help");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "helper");
}
