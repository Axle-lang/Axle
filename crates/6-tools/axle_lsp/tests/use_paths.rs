//! Every word of a `use` statement hovers as what it names and leads to it.

use std::path::PathBuf;
use std::{env, fs, process};

use tower_lsp::lsp_types::{HoverContents, Position, Url};

use axle_lsp::analysis::analyze_project;
use axle_lsp::document::Document;
use axle_lsp::{goto, hover};
use axle_project::model::discover;

const BITS: &str = "\
/// Thirty-two bits.
pub struct Mask { pub v : i32 }

/// Turns the bits over.
pub fn flip(x : i32) : i32 { return x; }
";

const MAIN: &str = "\
use crate::math::bits::Mask;
use crate::math::{
    bits::flip as turn,
    bits,
};
use crate::facade::Mask as Shown;
use shapes::Disc;

fn main() : void {}
";

/// A program `app`, a module that hands a name on, and a library it depends on.
struct Workspace {
    folder: PathBuf,
}

impl Workspace {
    fn create(tag: &str) -> Self {
        let folder = env::temp_dir().join(format!("axle_use_{}_{tag}", process::id()));
        let files = [
            (
                "app/axle.toml",
                "[package]\nname = \"app\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n",
            ),
            ("app/src/main.axle", MAIN),
            ("app/src/math/bits.axle", BITS),
            ("app/src/facade.axle", "pub use crate::math::bits::Mask;\n"),
            (
                "shapes/axle.toml",
                "[package]\nname = \"shapes\"\nkind = \"lib\"\n",
            ),
            ("shapes/src/lib.axle", "pub use crate::round::Disc;\n"),
            (
                "shapes/src/round.axle",
                "/// A flat circle.\npub struct Disc { pub r : i32 }\n",
            ),
        ];
        for (path, text) in files {
            let file = folder.join(path);
            fs::create_dir_all(file.parent().expect("a folder")).expect("create the folder");
            fs::write(file, text).expect("write the file");
        }
        Self { folder }
    }

    fn main_file(&self) -> PathBuf {
        self.folder.join("app/src/main.axle")
    }

    fn document(&self) -> Document {
        let file = self.main_file();
        let mut doc = Document::new(MAIN, 1);
        doc.report = Some(analyze_project(&discover(&file), &file, MAIN));
        doc.path = Some(file);
        doc
    }

    /// The card at `word` on `line`.
    fn hover(&self, line: u32, word: &str) -> String {
        let hovered = hover::hover_at(&self.document(), place_of(line, word));
        match hovered.expect("a hover").contents {
            HoverContents::Markup(markup) => markup.value,
            other => panic!("expected markup, got {other:?}"),
        }
    }

    /// The name of the file `word` on `line` leads to, and the line reached.
    fn goto(&self, line: u32, word: &str) -> Option<(String, u32)> {
        let uri = Url::from_file_path(self.main_file()).expect("an absolute path");
        let reached = goto::definition_at(&self.document(), &uri, place_of(line, word))?;
        let name = reached.uri.path_segments()?.next_back()?.to_string();
        Some((name, reached.range.start.line))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// The middle of `word` on `line` of [`MAIN`].
fn place_of(line: u32, word: &str) -> Position {
    let text = MAIN.lines().nth(line as usize).expect("the line");
    let column = text.find(word).expect("the word") + word.len() / 2;
    Position::new(line, column as u32)
}

#[test]
fn test_goto_each_segment_leads_to_what_it_names() {
    let workspace = Workspace::create("goto");
    for (line, word, file, reached) in [
        (0, "crate", "main.axle", 0),
        (0, "math", "bits.axle", 0),
        (0, "bits", "bits.axle", 0),
        (0, "Mask", "bits.axle", 1),
        (2, "bits", "bits.axle", 0),
        (2, "flip", "bits.axle", 4),
        (2, "turn", "bits.axle", 4),
        (3, "bits", "bits.axle", 0),
        (6, "shapes", "lib.axle", 0),
    ] {
        let wanted = Some((file.to_string(), reached));
        assert_eq!(workspace.goto(line, word), wanted, "{word} on line {line}");
    }
}

/// The file that hands the name on is not where it is declared.
#[test]
fn test_goto_an_item_follows_the_files_that_hand_it_on() {
    let workspace = Workspace::create("handed");
    let bits = Some(("bits.axle".to_string(), 1));
    assert_eq!(workspace.goto(5, "Mask"), bits);
    assert_eq!(workspace.goto(5, "Shown"), bits);
    let round = Some(("round.axle".to_string(), 1));
    assert_eq!(workspace.goto(6, "Disc"), round);
}

#[test]
fn test_hover_an_imported_item_shows_its_declaration_and_doc() {
    let workspace = Workspace::create("item");
    let mask = workspace.hover(0, "Mask");
    assert!(mask.contains("struct Mask"), "{mask}");
    assert!(mask.contains("Thirty-two bits."), "{mask}");

    for word in ["flip", "turn"] {
        let flip = workspace.hover(2, word);
        assert!(flip.contains("fn flip(x : i32) : i32"), "{flip}");
        assert!(flip.contains("Turns the bits over."), "{flip}");
    }
    let disc = workspace.hover(6, "Disc");
    assert!(disc.contains("A flat circle."), "{disc}");
}

#[test]
fn test_hover_a_module_says_where_it_is_and_what_it_offers() {
    let workspace = Workspace::create("module");
    let bits = workspace.hover(0, "bits");
    assert!(bits.contains("crate::math::bits"), "{bits}");
    assert!(bits.contains("`Mask`") && bits.contains("`flip`"), "{bits}");

    let math = workspace.hover(0, "math");
    assert!(math.contains("folder of modules"), "{math}");
}

/// The form the system stores a path under is of no use to a reader.
#[test]
fn test_hover_a_path_never_shows_the_verbatim_prefix() {
    let workspace = Workspace::create("prefix");
    for (line, word) in [
        (0, "crate"),
        (0, "math"),
        (0, "bits"),
        (0, "Mask"),
        (6, "shapes"),
    ] {
        let card = workspace.hover(line, word);
        assert!(!card.contains(r"\\?\"), "{card}");
    }
    let shown = PathBuf::from("src").join("math").join("bits.axle");
    let bits = workspace.hover(0, "bits");
    assert!(bits.contains(&shown.display().to_string()), "{bits}");
}
