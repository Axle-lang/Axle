//! Project-aware (multi-file) analysis: `use crate::…` resolution,
//! cross-file goto, and local-module import completion.

use axle_lsp::analysis::analyze_project;
use axle_lsp::completion;
use axle_lsp::document::Document;
use axle_lsp::{goto, rename};
use axle_project::discover;
use std::fs;
use std::path::PathBuf;
use std::process;
use tower_lsp::lsp_types::{Position, Url};

/// A throwaway `src/` tree under the OS temp dir; the caller removes it.
fn scratch_src(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("axle_lsp_proj_{}_{}", process::id(), tag))
        .join("src");
    fs::create_dir_all(&dir).expect("create scratch src");
    dir
}

#[test]
fn cross_file_use_resolves_and_goto_lands_in_sibling() {
    let src = scratch_src("xfile");
    fs::create_dir_all(src.join("world")).unwrap();
    fs::write(
        src.join("world/thing.axle"),
        "fn val() : i32 { return 5; }\n",
    )
    .unwrap();
    let main = src.join("main.axle");
    let main_text = "use crate::world::thing::val;\nfn main() : i32 { return val(); }\n";
    fs::write(&main, main_text).unwrap();

    let model = discover(&main);
    let report = analyze_project(&model, &main, main_text);
    // `use crate::…` is no longer an undefined-symbol error: the sibling
    // module is folded into the unit and sema resolves `val` by name.
    assert!(
        report.analysis.is_some(),
        "multi-file analysis should succeed, errors: {:?}",
        report
            .semantic_errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
    );

    let mut doc = Document::new(main_text, 1);
    doc.path = Some(main.clone());
    doc.report = Some(report);
    let uri = Url::from_file_path(&main).unwrap();
    let col = main_text.lines().nth(1).unwrap().find("val(").unwrap() as u32;
    let loc = goto::definition_at(&doc, &uri, Position::new(1, col))
        .expect("goto on the cross-file call resolves");
    assert!(
        loc.uri.path().ends_with("thing.axle"),
        "goto should land in the sibling module, got {}",
        loc.uri
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}

#[test]
fn cross_file_rename_edits_every_project_file() {
    let src = scratch_src("xrename");
    fs::create_dir_all(src.join("world")).unwrap();
    fs::write(
        src.join("world/thing.axle"),
        "fn val() : i32 { return 5; }\n",
    )
    .unwrap();
    let main = src.join("main.axle");
    let main_text = "use crate::world::thing::val;\nfn main() : i32 { return val(); }\n";
    fs::write(&main, main_text).unwrap();

    let model = discover(&main);
    let report = analyze_project(&model, &main, main_text);
    let mut doc = Document::new(main_text, 1);
    doc.path = Some(main.clone());
    doc.report = Some(report);
    let uri = Url::from_file_path(&main).unwrap();

    // Rename the cross-file function `val` from its call site in main.
    let col = main_text.lines().nth(1).unwrap().find("val(").unwrap() as u32;
    let edit = rename::rename(&doc, &uri, Position::new(1, col), "value")
        .expect("rename returns a workspace edit")
        .expect("workspace edit present");
    let changes = edit.changes.expect("changes map");
    // The declaration (thing.axle) and the call site (main.axle) live in
    // different files, so the edit must span both.
    assert_eq!(
        changes.len(),
        2,
        "cross-file rename should edit both files, got {:?}",
        changes.keys().collect::<Vec<_>>()
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}

#[test]
fn import_completion_lists_local_modules() {
    let src = scratch_src("imp");
    fs::create_dir_all(src.join("world")).unwrap();
    fs::write(
        src.join("world/thing.axle"),
        "fn val() : i32 { return 5; }\n",
    )
    .unwrap();
    let main = src.join("main.axle");
    let main_text = "use crate::\n";
    fs::write(&main, main_text).unwrap();

    let mut doc = Document::new(main_text, 1);
    doc.path = Some(main.clone());
    // Cursor right after `use crate::`.
    let items = completion::items(&doc, Position::new(0, 11));
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"world"),
        "local module folder `world` should be proposed, got {:?}",
        labels
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}
