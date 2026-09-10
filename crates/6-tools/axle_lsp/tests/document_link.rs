//! documentLink: a `use crate::module::Symbol;` line links to the
//! module's `.axle` file on disk.

use std::fs;
use std::path::PathBuf;
use std::process;

use axle_lsp::document::Document;
use axle_lsp::document_link;

fn scratch_src(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir()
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
    let link = &links[0];
    assert_eq!(link.range.start.line, 0);
    let target = link.target.as_ref().expect("link target");
    assert!(
        target.path().ends_with("config.axle"),
        "link should point at config.axle, got {target}"
    );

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
