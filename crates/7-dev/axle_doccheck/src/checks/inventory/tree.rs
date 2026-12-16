//! The tree side of the module inventories: the walk that yields a directory's
//! block, and the metric it counts every file with.
//!
//! Entry: a directory and the extension of the files to count under it. Exit:
//! the rows of its fenced block — a `<name>/` header, then files first in name
//! order, then subdirectories, each row's number right-aligned at [`NUM_COL`] —
//! or a bare header for a directory that does not exist.
//!
//! # The metric
//!
//! A `.rs` file's number is its **production lines**: the file's line count
//! minus every `#[cfg(test)]` *module*. A `#[cfg(test)]` on a `use`, a `fn` or
//! an `impl` is not a region — the attribute guards an item, but only a module
//! holds whole-cloth test code this reading subtracts. A file the parent
//! module declares under `#[cfg(test)] mod <name>;` is such a module moved to
//! its own file though nothing inside it is marked: it is listed with its raw
//! line count behind a `[test]` tag, so its size is visible without being
//! counted as production. A directory the parent declares under the same
//! `#[cfg(test)] mod <name>;` — a `src/tests/` tree — wears the tag too and
//! reports its raw sum, so a whole test subtree is not read as production. A
//! directory's number is otherwise the sum over every counted file beneath it,
//! and its file count is how many there are.
//!
//! A directory walked for another extension — the stdlib's and the runtime's
//! `axle/` trees, counted in `.axle` — holds no `#[cfg(test)]` region at all:
//! the attribute is Rust's, and an Axle source carries no test module. Its
//! number is the file's raw line count, and the test-module machinery below
//! never runs.
//!
//! This is deliberately *not* `axle_internal_lint`'s production-lines reader,
//! which is built on the syntax tree and excludes **every** `#[cfg(test)]`
//! item, module or not: on a file carrying a `#[cfg(test)] use` or a
//! `#[cfg(test)] fn` beside its production code the two answer differently.
//! The pages' numbers are this reading, and reproducing it is what keeps them
//! true; a counter that measured the other would make every row wrong a second
//! way.
//!
//! # The layout
//!
//! Files first in name order, then subdirectories in name order, each row's
//! number right-aligned at [`NUM_COL`]. The column is stated here rather than
//! recovered from the page: a generated block has no history to honour, and a
//! layout nobody states is one the next writer has to guess.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

/// The column a row's number ends at.
const NUM_COL: usize = 48;

/// A directory's rows plus its folded totals, as the parent needs them.
struct Walk {
    /// The directory's own rows, in order.
    rows: Vec<String>,
    /// The sum of production lines over every non-test file beneath it.
    total: usize,
    /// The sum of raw line counts over every counted file beneath it, test or
    /// not — what a tagged file or directory reports, its size made visible
    /// without being counted as production.
    raw: usize,
    /// How many counted files there are beneath it.
    files: usize,
}

/// The block for one inventoried directory: the `<name>/` header and the rows.
pub(super) fn block_for(dir: &Path, ext: &str) -> Vec<String> {
    let walked = walk(dir, "  ", ext);
    let header = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map_or_else(String::new, |name| format!("{name}/"));
    let mut rows = vec![header];
    rows.extend(walked.rows);
    rows
}

/// The rows under `dir`, files first then subdirectories, each in name order.
fn walk(dir: &Path, indent: &str, ext: &str) -> Walk {
    let suffix = format!(".{ext}");
    let is_rust = ext == "rs";
    let mut rows = Vec::new();
    let mut total = 0usize;
    let mut raw = 0usize;
    let mut files = 0usize;

    let names = entries_sorted(dir);
    // Match on the extension's suffix, whatever the entry is.
    for name in names.iter().filter(|n| n.ends_with(suffix.as_str())) {
        let path = dir.join(name);
        let lines = newline_count(&path);
        let stem = name.strip_suffix(suffix.as_str()).unwrap_or(name);
        if is_rust && is_test_module(dir, stem) {
            rows.push(row(indent, name, lines, "  [test]"));
        } else {
            let n = if is_rust {
                production_lines(&path)
            } else {
                lines
            };
            rows.push(row(indent, name, n, ""));
            total += n;
        }
        raw += lines;
        files += 1;
    }

    for sub in names.iter().filter(|n| dir.join(n).is_dir()) {
        let inner = walk(&dir.join(sub), &format!("{indent}  "), ext);
        // A directory holding no counted file at any depth is not a module,
        // and git cannot carry it — an empty one is a local skeleton. Listing
        // it would describe this checkout rather than the tree, and a clean
        // clone would report it stale.
        if inner.files == 0 {
            continue;
        }
        let label = format!("{sub}/");
        // A directory the parent declares under `#[cfg(test)]` is a test
        // module just as a file one is: it wears the tag and reports its raw
        // sum, and its lines stay out of the parent's production total.
        if is_rust && is_test_module(dir, sub) {
            let suffix = format!("  ({} files)  [test]", inner.files);
            rows.push(row(indent, &label, inner.raw, &suffix));
        } else {
            let suffix = format!("  ({} files)", inner.files);
            rows.push(row(indent, &label, inner.total, &suffix));
            total += inner.total;
        }
        rows.extend(inner.rows);
        raw += inner.raw;
        files += inner.files;
    }

    Walk {
        rows,
        total,
        raw,
        files,
    }
}

/// One row: the number right-aligned at [`NUM_COL`], then the suffix.
fn row(indent: &str, label: &str, num: usize, suffix: &str) -> String {
    let num = num.to_string();
    let width = NUM_COL
        .saturating_sub(indent.len() + label.len() + num.len())
        .max(1);
    let pad = " ".repeat(width);
    format!("{indent}{label}{pad}{num}{suffix}")
}

/// A directory's direct entries, byte-sorted the way `LC_ALL=C sort` orders
/// the names.
fn entries_sorted(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names
}

/// The file's line count, as `wc -l` reads it — newlines, not lines.
fn newline_count(path: &Path) -> usize {
    match fs::read_to_string(path) {
        Ok(text) => text.matches('\n').count(),
        Err(_) => 0,
    }
}

/// Total lines minus every `#[cfg(test)]` module region.
fn production_lines(path: &Path) -> usize {
    let Ok(text) = fs::read_to_string(path) else {
        return 0;
    };
    let skipped: usize = test_regions(&text).iter().map(|(s, e)| e - s + 1).sum();
    newline_count(path).saturating_sub(skipped)
}

/// Does a declaring parent of `dir`'s children carry `<stem>` under
/// `#[cfg(test)] mod <stem>;`?
///
/// A module's children are declared by the module file that owns it, and in
/// this tree that file takes one of four spellings: the directory's `mod.rs`,
/// the sibling `<dir>.rs`, or — `dir` being a crate root — `lib.rs` or
/// `main.rs`. All four are read, so a child reached through any of them is the
/// same kind of file. The last two are what a crate root needs: `lib.rs` is
/// the file that declares a crate's top-level `mod`s.
fn is_test_module(dir: &Path, stem: &str) -> bool {
    let Ok(re) = Regex::new(&format!(
        r"^[[:space:]]*(pub[^ ]* )?mod[[:space:]]+{}[[:space:]]*;",
        regex::escape(stem)
    )) else {
        return false;
    };
    for parent in [
        dir.join("mod.rs"),
        PathBuf::from(format!("{}.rs", dir.display())),
        dir.join("lib.rs"),
        dir.join("main.rs"),
    ] {
        let Ok(text) = fs::read_to_string(&parent) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !cfg_test_only().is_match(line) {
                continue;
            }
            // The declaration follows the attribute; a blank line or another
            // attribute may sit between, but the first item ends the search —
            // a production module below a test module is not gated by it.
            for following in lines.iter().skip(i + 1) {
                let trimmed = following.trim();
                if trimmed.is_empty() || trimmed.starts_with("#[") || trimmed.starts_with("//") {
                    continue;
                }
                if re.is_match(following) {
                    return true;
                }
                break;
            }
        }
    }
    false
}

/// The inclusive line ranges of every `#[cfg(test)]`-attributed **module**
/// with a body: a region opens on `#[cfg(test)]` — the attribute's next
/// non-attribute, non-blank line being a `mod … {` — or on a bare
/// `mod tests {`, and closes at the first column-0 `}` that is not inside a
/// multi-line string literal.
fn test_regions(text: &str) -> Vec<(usize, usize)> {
    let lines: Vec<&str> = text.lines().collect();
    let n = lines.len();

    // `instr[k]` marks the lines that open inside a string literal, so a
    // column-0 `}` embedded in a test's Axle source does not close the module.
    let mut instr = vec![false; n];
    let mut in_raw = false;
    let mut in_plain = false;
    for (i, line) in lines.iter().enumerate() {
        instr[i] = in_raw || in_plain;
        if in_raw {
            if line.contains("\"#") {
                in_raw = false;
            }
        } else if line.contains("r#\"") && !line.contains("\"#") {
            in_raw = true;
        } else if quote_parity(line) {
            in_plain = !in_plain;
        }
    }

    let mut regions = Vec::new();
    let mut i = 0;
    while i < n {
        let line = lines[i];
        let start = if bare_mod_tests().is_match(line) {
            Some(i)
        } else if cfg_test_attr().is_match(line) {
            if has_mod().is_match(line) {
                line.contains('{').then_some(i)
            } else {
                let mut j = i + 1;
                while j < n && (attr_line().is_match(lines[j]) || blank_line().is_match(lines[j])) {
                    j += 1;
                }
                (j < n && mod_decl().is_match(lines[j]) && lines[j].contains('{')).then_some(i)
            }
        } else {
            None
        };
        let Some(start) = start else {
            i += 1;
            continue;
        };
        // `n` is the 1-based number of the last line; the region runs to the
        // first column-0 `}` after it, or to the end of the file.
        let mut end = n;
        let mut k = start + 1;
        while k < n {
            if !instr[k] && lines[k].starts_with('}') {
                end = k + 1;
                break;
            }
            k += 1;
        }
        regions.push((start + 1, end));
        i = end;
    }
    regions
}

/// The odd parity of unescaped `"` on a line before any `//` comment — a line
/// left open inside a plain string literal, which a later `}` must not close.
fn quote_parity(line: &str) -> bool {
    let mut quotes = 0usize;
    let mut in_string = false;
    let mut prev = 0u8;
    for &c in line.as_bytes() {
        if !in_string && c == b'/' && prev == b'/' {
            break;
        }
        if c == b'"' && prev != b'\\' {
            quotes += 1;
            in_string = !in_string;
        }
        prev = if prev == b'\\' && c == b'\\' { 0 } else { c };
    }
    quotes % 2 == 1
}

fn bare_mod_tests() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"^[[:space:]]*mod[[:space:]]+tests[[:space:]]*\{")
            .expect("a compile-time literal pattern")
    })
}

fn cfg_test_attr() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"^[[:space:]]*#\[cfg\(test\)\]").expect("a compile-time literal pattern")
    })
}

fn cfg_test_only() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"^[[:space:]]*#\[cfg\(test\)\][[:space:]]*$")
            .expect("a compile-time literal pattern")
    })
}

fn has_mod() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"[[:space:]]mod[[:space:]]").expect("a compile-time literal pattern")
    })
}

fn attr_line() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"^[[:space:]]*#\[").expect("a compile-time literal pattern"))
}

fn blank_line() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"^[[:space:]]*$").expect("a compile-time literal pattern"))
}

fn mod_decl() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| {
        Regex::new(r"^[[:space:]]*(pub[[:space:]]*(\([^)]*\))?[[:space:]]*)?mod[[:space:]]")
            .expect("a compile-time literal pattern")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_test_regions_covers_a_cfg_test_module() {
        let text = "pub fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n";
        assert_eq!(test_regions(text), vec![(2, 5)]);
    }

    #[test]
    fn test_test_regions_ignores_a_cfg_test_use() {
        let text = "#[cfg(test)]\nuse x::Y;\n\npub fn a() {}\n";
        assert_eq!(test_regions(text), Vec::new());
    }

    #[test]
    fn test_is_test_module_reads_a_parent_declaration() {
        let dir = tempfile::tempdir().expect("a temporary directory is creatable");
        fs::write(dir.path().join("mod.rs"), "#[cfg(test)]\nmod wire;\n")
            .expect("the fixture is writable");
        assert!(is_test_module(dir.path(), "wire"));
        assert!(!is_test_module(dir.path(), "grow"));
    }

    #[test]
    fn test_is_test_module_reads_a_crate_root_lib_declaration() {
        let dir = tempfile::tempdir().expect("a temporary directory is creatable");
        fs::write(dir.path().join("lib.rs"), "#[cfg(test)]\nmod wire;\n")
            .expect("the fixture is writable");
        assert!(is_test_module(dir.path(), "wire"));
        assert!(!is_test_module(dir.path(), "grow"));
    }

    #[test]
    fn test_is_test_module_skips_blank_lines_but_not_a_neighbour_module() {
        let dir = tempfile::tempdir().expect("a temporary directory is creatable");
        fs::write(
            dir.path().join("mod.rs"),
            "#[cfg(test)]\nmod operands_tests;\nmod vmath;\n",
        )
        .expect("the fixture is writable");
        assert!(is_test_module(dir.path(), "operands_tests"));
        assert!(
            !is_test_module(dir.path(), "vmath"),
            "a production module declared after a test module is not gated by it"
        );

        let spaced = tempfile::tempdir().expect("a temporary directory is creatable");
        fs::write(spaced.path().join("mod.rs"), "#[cfg(test)]\n\nmod wire;\n")
            .expect("the fixture is writable");
        assert!(is_test_module(spaced.path(), "wire"));
    }

    #[test]
    fn test_walk_tags_a_test_directory_with_its_raw_lines() {
        let dir = tempfile::tempdir().expect("a temporary directory is creatable");
        let src = dir.path();
        fs::write(src.join("lib.rs"), "#[cfg(test)]\nmod tests;\n")
            .expect("the fixture is writable");
        fs::create_dir_all(src.join("tests")).expect("the fixture tree is creatable");
        fs::write(src.join("tests/mod.rs"), "mod a;\n").expect("the fixture is writable");
        // Raw seven lines, two of production: the tag must report the seven,
        // so the fixture tells the raw sum from the production sum.
        fs::write(
            src.join("tests/a.rs"),
            "fn production() {}\n\n#[cfg(test)]\nmod t {\n    fn a() {}\n    fn b() {}\n}\n",
        )
        .expect("the fixture is writable");

        let rows = block_for(src, "rs");
        let got = rows
            .iter()
            .find(|r| r.contains("tests/"))
            .expect("the test directory has a row");
        assert_eq!(
            got,
            &row("  ", "tests/", 8, "  (2 files)  [test]"),
            "the directory is tagged and reports its raw sum"
        );
    }

    #[test]
    fn test_walk_counts_a_foreign_extension_by_raw_lines() {
        let dir = tempfile::tempdir().expect("a temporary directory is creatable");
        let src = dir.path().join("axle");
        fs::create_dir_all(&src).expect("the fixture tree is creatable");
        // An Axle source carries no `#[cfg(test)]` region, so its whole line
        // count is production — the file is counted raw, never tagged.
        fs::write(src.join("a.axle"), "fn a() {}\nfn b() {}\n").expect("the fixture is writable");
        let rows = block_for(&src, "axle");
        assert_eq!(
            rows[0], "axle/",
            "the block opens with the directory's name"
        );
        let got = rows
            .iter()
            .find(|r| r.contains("a.axle"))
            .expect("the .axle file has a row");
        assert_eq!(got, &row("  ", "a.axle", 2, ""));
    }

    #[test]
    fn test_row_right_aligns_the_number_at_the_column() {
        let got = row("  ", "lib.rs", 79, "");
        assert_eq!(got.len(), NUM_COL);
        assert!(got.ends_with("79"));
    }
}
