//! An import that leads nowhere is reported once, at the word it goes wrong at, in
//! place of an error at every use of the names it should have brought.

use std::path::{Path, PathBuf};
use std::{env, fs, process};

use tower_lsp::lsp_types::{Diagnostic, Position};

use axle_lsp::analysis::analyze_project;
use axle_lsp::diagnostics::collect_for_source;
use axle_project::model::discover;

/// A package whose folder `tools` holds a file the package does not import.
struct Package {
    folder: PathBuf,
}

impl Package {
    fn create(tag: &str) -> Self {
        let folder = env::temp_dir().join(format!("axle_lost_{}_{tag}", process::id()));
        let package = Self { folder };
        package.write("axle.toml", "[package]\nname = \"app\"\n");
        package.write("src/main.axle", "fn main() : void {}\n");
        package.write("src/shapes/disc.axle", "pub struct Disc { pub r : i32 }\n");
        package
    }

    fn write(&self, path: &str, text: &str) -> PathBuf {
        let file = self.folder.join(path);
        fs::create_dir_all(file.parent().expect("a folder")).expect("create the folder");
        fs::write(&file, text).expect("write the file");
        file
    }

    /// What the editor shows in `path`, which holds `text`.
    fn diagnostics_of(&self, path: &str, text: &str) -> Vec<Diagnostic> {
        let file: &Path = &self.write(path, text);
        let report = analyze_project(&discover(file), file, text);
        collect_for_source(&report, report.source_id)
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn test_diagnostics_an_undeclared_package_is_one_error_at_its_name() {
    let text = "\
use paint::{Brush, Canvas};
fn draw(mut on : Shared<Canvas>) : void {
    let brush = Brush::round();
    on.stroke(brush);
}
";
    let shown = Package::create("package").diagnostics_of("tools/probe.axle", text);
    assert_eq!(shown.len(), 1, "{shown:#?}");
    assert_eq!(shown[0].range.start, Position::new(0, 4));
    assert_eq!(shown[0].range.end, Position::new(0, 9));
    assert!(shown[0].message.contains("`paint`"), "{}", shown[0].message);
    assert!(shown[0].message.contains("[dependencies]"));
    assert!(shown[0].message.contains("axle.toml"));
    assert!(!shown[0].message.contains(r"\\?\"));
}

#[test]
fn test_diagnostics_a_missing_module_is_shown_at_the_segment_that_is_lost() {
    let text = "use crate::shapes::square::Square;\nfn side(_s : Square) : i32 { return 1; }\n";
    let shown = Package::create("module").diagnostics_of("src/probe.axle", text);
    assert_eq!(shown.len(), 1, "{shown:#?}");
    assert!(shown[0].message.contains("`crate::shapes::square`"));
    assert_eq!(shown[0].range.start, Position::new(0, 19));
}

#[test]
fn test_diagnostics_a_folder_is_not_the_module_of_an_item() {
    let text = "use crate::shapes::Square;\nfn size(_s : Square) : i32 { return 1; }\n";
    let shown = Package::create("folder").diagnostics_of("src/probe.axle", text);
    assert_eq!(shown.len(), 1, "{shown:#?}");
    assert!(shown[0].message.contains("folder of modules"));
}

/// The path stops at a file named as the item it declares, which is where the compiler
/// looks. The case is the same on both sides, since a file system may tell them apart.
#[test]
fn test_diagnostics_an_item_in_a_file_of_its_own_name_is_silent() {
    let text = "use crate::shapes::Ring;\nfn size(_r : Ring) : i32 { return 1; }\n";
    let package = Package::create("found");
    package.write("src/shapes/Ring.axle", "pub struct Ring { pub r : i32 }\n");
    let shown = package.diagnostics_of("src/probe.axle", text);
    assert!(shown.is_empty(), "{shown:#?}");
}

/// The name is unknown for a reason of its own, which an import beside it must not
/// hide.
#[test]
fn test_diagnostics_an_unknown_name_no_import_brings_keeps_its_error() {
    let text = "use paint::Brush;\nfn draw(a : Brush, b : Canvas) : void {}\n";
    let shown = Package::create("other").diagnostics_of("src/probe.axle", text);
    let messages: Vec<&str> = shown.iter().map(|d| d.message.as_str()).collect();
    assert!(
        messages.iter().any(|m| m.contains("`paint`")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("`Canvas`")),
        "{messages:?}"
    );
}

/// The editor refuses nothing the compiler accepts.
#[test]
fn test_diagnostics_imports_that_resolve_or_serve_nothing_are_silent() {
    let text = "\
use std::io::println;
use crate::shapes::disc::Disc;
use paint::Brush;
fn size(d : Disc) : i32 { println(\"x\"); return d.r; }
";
    let shown = Package::create("silent").diagnostics_of("src/probe.axle", text);
    assert!(shown.is_empty(), "{shown:#?}");
}
