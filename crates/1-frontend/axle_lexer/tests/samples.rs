//! Every program of the corpus that must compile, lexed.

use std::fs;
use std::path::{Path, PathBuf};

use axle_lexer::tokenize;

/// The programs that must be refused, some of them by the lexer.
const REFUSED: &str = "compile_fail";

fn samples_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("the crate sits three levels under the repository root")
        .join("tests/samples")
}

/// Every `.axle` file under `folder`, less the ones that must be refused.
fn programs_under(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
    entries
        .map(|entry| entry.expect("a readable entry").path())
        .filter(|path| !path.ends_with(REFUSED))
        .flat_map(|path| match path.is_dir() {
            true => programs_under(&path),
            false => vec![path],
        })
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "axle")
        })
        .collect()
}

#[test]
fn test_every_sample_that_must_compile_lexes() {
    let programs = programs_under(&samples_root());
    assert!(!programs.is_empty(), "the corpus was not found");

    let refused: Vec<String> = programs
        .iter()
        .filter_map(|path| {
            let source = fs::read_to_string(path).expect("a readable sample");
            let errors = tokenize(&source).err()?;
            Some(format!("{}: {errors:?}", path.display()))
        })
        .collect();
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}
