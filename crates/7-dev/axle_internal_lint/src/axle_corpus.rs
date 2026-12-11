//! The `.axle` half of the corpus — the language's own sources, parsed.
//!
//! Entry: a repository root. Exit: every `.axle` file under the stdlib and the
//! runtime's Axle surface, read once and parsed once with the compiler's own
//! lexer and parser.
//!
//! # Why the real parser and not a scan
//!
//! A scan decides where a class ends by counting braces and whether it has a
//! member by matching `fn` on a line. Both are guesses: a brace inside a string
//! literal or a comment moves the end of the class, and a method written across
//! two lines is not on the line its name is. The parser has no guess to get
//! wrong, and it is the same
//! parser the compiler runs, so a shape it accepts here is a shape that
//! compiles.
//!
//! # A file that does not parse is a finding, not a skip
//!
//! `unparsed` is reported by the caller exactly as the Rust corpus reports its
//! own. A rule that silently sees nothing is the failure this crate exists to
//! remove, and a stdlib source the compiler cannot read is a worse one.

use std::fs;
use std::path::{Path, PathBuf};

use axle_ast::program::Program;
use axle_lexer::tokenize;

/// The stdlib crate's directory, repository-relative.
pub const STDLIB_CRATE: &str = "crates/5-stdlib/axle_stdlib";

/// The runtime crate's directory, repository-relative.
pub const RUNTIME_CRATE: &str = "crates/4-runtime/axle_runtime";

/// The trees whose `.axle` sources are the language's own, relative to a crate
/// directory.
///
/// The stdlib's surface and the runtime's: both are compiled into every user
/// program, and both are written against conventions a user's source is not
/// held to. A user's own `.axle` file is nobody's to lint from here.
const AXLE_TREES: &[(&str, &str)] = &[(STDLIB_CRATE, "axle"), (RUNTIME_CRATE, "axle")];

/// One parsed `.axle` source.
pub struct AxleFile {
    /// Repository-relative, so a finding names the file a reader can open.
    pub path: PathBuf,
    pub program: Program,
}

/// Every `.axle` source of the language's own trees.
pub struct AxleCorpus {
    files: Vec<AxleFile>,
    /// The sources the compiler's own front end refused, with why.
    pub unparsed: Vec<(PathBuf, String)>,
}

impl AxleCorpus {
    pub fn collect(root: &Path) -> Self {
        let mut files = Vec::new();
        let mut unparsed = Vec::new();
        for (krate, tree) in AXLE_TREES {
            let dir = root.join(krate).join(tree);
            if dir.is_dir() {
                collect_axle(&dir, root, &mut files, &mut unparsed);
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Self { files, unparsed }
    }

    pub fn files(&self) -> impl Iterator<Item = &AxleFile> {
        self.files.iter()
    }

    /// How many sources were read — the number that separates a clean report
    /// from a report over nothing.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

fn collect_axle(
    dir: &Path,
    root: &Path,
    files: &mut Vec<AxleFile>,
    unparsed: &mut Vec<(PathBuf, String)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_axle(&path, root, files, unparsed);
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("axle") {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let Ok(text) = fs::read_to_string(&path) else {
            unparsed.push((rel, "not readable as UTF-8".to_string()));
            continue;
        };
        match parse_source(&text) {
            Ok(program) => files.push(AxleFile { path: rel, program }),
            Err(why) => unparsed.push((rel, why)),
        }
    }
}

/// Lex and parse one source, reporting the first diagnostic of whichever phase
/// refused it.
fn parse_source(text: &str) -> Result<Program, String> {
    let tokens = tokenize(text).map_err(|errs| {
        errs.first()
            .map_or_else(|| "lexing failed".to_string(), |e| e.message.clone())
    })?;
    axle_parser::parse(tokens).map_err(|errs| {
        errs.first()
            .map_or_else(|| "parsing failed".to_string(), |e| e.to_string())
    })
}
