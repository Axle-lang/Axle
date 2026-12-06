//! documentLink: a `use crate::module::Symbol;` line links to the
//! module's `.axle` file on disk.

use std::path::PathBuf;
use std::{env, fs, process};

use axle_lsp::document::Document;
use axle_lsp::document_link;

fn scratch_src(tag: &str) -> PathBuf {
    let dir = env::temp_dir()
        .join(format!("axle_lsp_dl_{}_{}", process::id(), tag))
        .join("src");
    fs::create_dir_all(&dir).expect("create scratch src");
    dir
}

#[test]
fn test_use_crate_path_links_to_sibling_module() {
    let src = scratch_src("link");
    fs::write(src.join("config.axle"), "const tubeR : f64 = 1.0;\n").unwrap();
    let main = src.join("main.axle");
    let main_text = "use crate::config::tubeR;\nfn main() : f64 { return tubeR; }\n";
    fs::write(&main, main_text).unwrap();

    let mut doc = Document::new(main_text, 1);
    doc.path = Some(main.clone());

    let links = document_link::links(&doc);
    assert!(
        !links.is_empty(),
        "expected a document link for the use path"
    );
    let link = links
        .iter()
        .find(|l| {
            l.target
                .as_ref()
                .is_some_and(|t| t.path().ends_with("config.axle"))
        })
        .expect("the `config` segment links to config.axle");
    assert_eq!(link.range.start.line, 0);
    // Only the segment is underlined: `config` sits after `use crate::`.
    assert_eq!(link.range.start.character, 11);
    assert_eq!(link.range.end.character, 17);
    // The `crate` segment links to the folder, not to the file.
    let root = links
        .iter()
        .find(|l| l.range.start.character == 4)
        .expect("crate segment");
    assert!(root
        .target
        .as_ref()
        .is_some_and(|t| !t.path().ends_with("config.axle")));
    // The imported symbol is not a module.
    assert_eq!(links.len(), 2, "{links:?}");

    let _ = fs::remove_dir_all(src.parent().unwrap());
}

#[test]
fn test_std_import_has_no_link() {
    // `std::…` has no on-disk target in a user project.
    let src = scratch_src("stdlink");
    let main = src.join("main.axle");
    let main_text = "use std::math;\nfn main() : void { }\n";
    fs::write(&main, main_text).unwrap();
    let mut doc = Document::new(main_text, 1);
    doc.path = Some(main.clone());

    let links = document_link::links(&doc);
    assert!(
        links.is_empty(),
        "std import must not produce a link: {links:?}"
    );

    let _ = fs::remove_dir_all(src.parent().unwrap());
}
