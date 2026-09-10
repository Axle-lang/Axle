//! Project-aware (multi-file) analysis: `use crate::…` resolution,
//! cross-file goto, and local-module import completion.

use std::fs;
use std::path::PathBuf;
use std::process;

use tower_lsp::lsp_types::{HoverContents, Position, Range, Url};

use axle_lsp::analysis::analyze_project;
use axle_lsp::completion;
use axle_lsp::document::Document;
use axle_lsp::{goto, hover, inlay_hints, rename};
use axle_project::discover;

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
fn inlay_hints_only_annotate_the_open_file() {
    let src = scratch_src("inlay_xfile");
    fs::create_dir_all(src.join("world")).unwrap();
    // A sibling module with an *inferred* `let`. Its byte offsets are
    // small, so they fall inside main's viewport — a source-blind walk
    // would leak a `: i32` hint mis-anchored into the open file.
    fs::write(
        src.join("world/thing.axle"),
        "fn helper() : i32 { let z = 7; return z; }\n",
    )
    .unwrap();
    let main = src.join("main.axle");
    let main_text = "use crate::world::thing::helper;\nfn main() : i32 { let x = 1; return x; }\n";
    fs::write(&main, main_text).unwrap();

    let model = discover(&main);
    let report = analyze_project(&model, &main, main_text);
    assert!(
        report.analysis.is_some(),
        "multi-file analysis should succeed"
    );

    let mut doc = Document::new(main_text, 1);
    doc.path = Some(main.clone());
    doc.report = Some(report);

    let range = Range::new(Position::new(0, 0), Position::new(2, 0));
    let hints = inlay_hints::hints_in_range(&doc, range);
    // Exactly one hint — `let x` in main on line 1. The sibling's `let z`
    // carries a foreign `SourceId` and must be filtered, not leaked in.
    assert_eq!(
        hints.len(),
        1,
        "only the open file's declaration should be hinted, got {:?}",
        hints
            .iter()
            .map(|h| (h.position.line, h.position.character))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        hints[0].position.line, 1,
        "the hint belongs to main, not the sibling"
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}

#[test]
fn cross_file_hover_surfaces_sibling_type_doc() {
    let src = scratch_src("xhover");
    fs::create_dir_all(src.join("world")).unwrap();
    // `Game`'s doc lives in a sibling file; hovering a local of that type
    // in `main` must recover the doc from the sibling, not only same-file.
    fs::write(
        src.join("world/game.axle"),
        "/** A game. */\nclass Game {\n  score : i32,\n  constructor() { self.score = 0; }\n}\n",
    )
    .unwrap();
    let main = src.join("main.axle");
    let main_text =
        "use crate::world::game::Game;\nfn main() : void {\n  let g : Game = new Game();\n}\n";
    fs::write(&main, main_text).unwrap();

    let model = discover(&main);
    let report = analyze_project(&model, &main, main_text);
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

    // Hover the local `g` on line 2.
    let line = main_text.lines().nth(2).unwrap();
    let col = line.find("g :").unwrap() as u32;
    let hover = hover::hover_at(&doc, Position::new(2, col)).expect("hover on the local resolves");
    let HoverContents::Markup(m) = hover.contents else {
        panic!("expected a markup hover");
    };
    assert!(
        m.value.contains("A game."),
        "hovering a local of a sibling-file type should surface its doc, got: {}",
        m.value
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
    let items = completion::items(&doc, Position::new(0, 11), false);
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"world"),
        "local module folder `world` should be proposed, got {:?}",
        labels
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}
