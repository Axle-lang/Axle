//! The generated module inventories — a page that lists a source directory's
//! files with their line counts, held to the tree it counts.
//!
//! A page like `sema/tree.md` answers "where is this decided" and "how many
//! decisions are there" by lookup rather than by a tree walk, and both answers
//! are worth having only while they are current. Hand-maintained, they drift:
//! a row disagrees with the tree, a crate's rows carry another's counts, a
//! file that has become a directory is still listed as a file — and none of it
//! is visible to a reader, because a stale inventory reads exactly like a
//! fresh one. So it is a gate, not a duty.
//!
//! # The file that declares the pages is this one
//!
//! Which page inventories which source directories is a decision of the
//! repository, not a configuration a later run discovers: it lives in
//! [`INVENTORIES`], so a page this check must guard cannot exist off its list.
//! The walk, the row layout and the line count are crate-agnostic, so one
//! reading serves every area; the tree half is the `tree` submodule.
//!
//! # What it decides, and what it declines to
//!
//! A page carries one fenced block per inventoried directory, in order, each
//! opening with the directory's own `<name>/` header. A block too many or one
//! too few, a row that diverges, a row count that disagrees — each fails the
//! run, naming the page, the block and the row.
//! A page that does not exist is skipped rather than reported: a repository
//! without it is not the one this registry describes, and a fixture tree is
//! such a repository. The repository's own pages are asserted to exist by this
//! module's test, which is what keeps a deleted page from turning the gate
//! silent.
//!
//! [`check`] reports; [`write_all`] regenerates the blocks in place, which is
//! how a page is created and how a drifted one is repaired.

mod tree;

use std::fs;
use std::path::Path;

use crate::report::{Finding, Rule};
use crate::Scan;

/// One page and the directories it inventories, one fenced block each, in the
/// order they appear.
pub struct Inventory {
    /// Repository-relative page.
    pub page: &'static str,
    /// Repository-relative directories, one block each, in page order.
    pub trees: &'static [Tree],
}

/// One inventoried directory: the root walked, and the extension of the files
/// counted under it.
///
/// The extension is what tells an `.axle` surface from a Rust `src/` tree: a
/// `.rs` file is counted in production lines with its `#[cfg(test)]` modules
/// subtracted, a `.axle` file in raw lines (the language has no `#[cfg(test)]`).
pub struct Tree {
    /// Repository-relative directory.
    pub dir: &'static str,
    /// Extension of the files counted under it, without the dot.
    pub ext: &'static str,
}

/// The registry: which page inventories which directories.
///
/// A decision of the repository, declared here rather than parsed from a data
/// file — the page set changes with the tree, and it should change in the same
/// edit that adds the page.
pub const INVENTORIES: &[Inventory] = &[
    Inventory {
        page: "docs/internal/sema/tree.md",
        trees: &[
            Tree {
                dir: "crates/2-sema/axle_sema/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/2-sema/axle_sema_lowering/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/2-sema/axle_sema_passes/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/2-sema/axle_sema_core/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/2-sema/axle_sema_facts/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/2-sema/axle_sema_decisions/src",
                ext: "rs",
            },
        ],
    },
    Inventory {
        page: "docs/internal/codegen/tree.md",
        trees: &[
            Tree {
                dir: "crates/3-codegen/axle_codegen_lowering/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/3-codegen/axle_codegen/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/3-codegen/axle_link/src",
                ext: "rs",
            },
        ],
    },
    Inventory {
        page: "docs/internal/overview/tree.md",
        trees: &[
            Tree {
                dir: "crates/0-base/axle_common/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/0-base/axle_diagnostics/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/0-base/axle_ast/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/1-frontend/axle_lexer/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/1-frontend/axle_parser/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/0-base/axle_hir_core/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/0-base/axle_hir/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/0-base/axle_hir_exports/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/0-base/axle_interval/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/2-sema/axle_sema_kernel/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/3-codegen/axle_codegen_kernel/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/3-codegen/axle_codegen_llvm_kernel/src",
                ext: "rs",
            },
        ],
    },
    Inventory {
        page: "docs/internal/runtime/tree.md",
        trees: &[
            Tree {
                dir: "crates/4-runtime/axle_runtime/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/4-runtime/axle_runtime/axle",
                ext: "axle",
            },
            Tree {
                dir: "crates/5-stdlib/axle_tls/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/4-runtime/axle_reactor/src",
                ext: "rs",
            },
        ],
    },
    Inventory {
        page: "docs/internal/stdlib/tree.md",
        trees: &[
            Tree {
                dir: "crates/5-stdlib/axle_stdlib/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/5-stdlib/axle_stdlib/axle",
                ext: "axle",
            },
            Tree {
                dir: "crates/5-stdlib/axle_stdlib/native",
                ext: "rs",
            },
            Tree {
                dir: "crates/5-stdlib/axle_stdlib_macros/src",
                ext: "rs",
            },
        ],
    },
    Inventory {
        page: "docs/internal/lsp/tree.md",
        trees: &[
            Tree {
                dir: "crates/6-tools/axle_lsp/src",
                ext: "rs",
            },
            Tree {
                dir: "crates/6-tools/axle_project/src",
                ext: "rs",
            },
        ],
    },
    Inventory {
        page: "docs/internal/fmt/tree.md",
        trees: &[Tree {
            dir: "crates/6-tools/axle_fmt/src",
            ext: "rs",
        }],
    },
];

/// One fenced block found in a page.
struct Block {
    /// 1-based line of the block's header line, for a finding to point at.
    line: usize,
    /// The body rows, from the header line through the line before the fence.
    rows: Vec<String>,
}
/// Report every registered page whose blocks disagree with the tree.
pub fn check(scan: &Scan) -> (Vec<Finding>, usize) {
    let mut findings = Vec::new();
    let mut examined = 0usize;
    for inv in INVENTORIES {
        let path = scan.repo.join(inv.page);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let blocks = blocks_of(&text);
        if blocks.len() != inv.trees.len() {
            findings.push(Finding::new(
                Rule::StaleInventory,
                inv.page,
                blocks.last().map_or(1, |b| b.line),
                &format!("{} inventory block(s)", blocks.len()),
                format!(
                    "{} directories are inventoried — one block each",
                    inv.trees.len()
                ),
            ));
            continue;
        }
        for (tree, block) in inv.trees.iter().zip(&blocks) {
            let want = tree::block_for(&scan.repo.join(tree.dir), tree.ext);
            examined += want.len();
            compare(inv.page, block, &want, &mut findings);
        }
    }
    (findings, examined)
}

/// Regenerate every registered page's blocks in place. Returns one line per
/// page rewritten, or the first failure — nothing is written for a page whose
/// block count does not match the registry, so a half-rewritten page is not a
/// state this can leave behind. A page the repository does not hold is skipped,
/// as [`check`] skips it: a fixture tree is not the repository the registry
/// describes.
pub fn write_all(repo: &Path) -> Result<Vec<String>, String> {
    let mut written = Vec::new();
    for inv in INVENTORIES {
        let path = repo.join(inv.page);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let blocks = blocks_of(&text);
        if blocks.len() != inv.trees.len() {
            return Err(format!(
                "{} holds {} inventory block(s); {} directories are inventoried",
                inv.page,
                blocks.len(),
                inv.trees.len()
            ));
        }
        let generated: Vec<Vec<String>> = inv
            .trees
            .iter()
            .map(|tree| tree::block_for(&repo.join(tree.dir), tree.ext))
            .collect();
        fs::write(&path, replace_blocks(&text, &generated))
            .map_err(|e| format!("cannot write {} — {e}", inv.page))?;
        written.push(format!(
            "rewrote {} block(s) in {}",
            generated.len(),
            inv.page
        ));
    }
    Ok(written)
}

/// Compare one page block against the tree's, pushing a finding per diverging
/// row and one for a row-count mismatch.
fn compare(page: &str, block: &Block, want: &[String], findings: &mut Vec<Finding>) {
    let have = block.rows.len();
    let common = have.min(want.len());
    for (r, (got, expected)) in block.rows.iter().zip(want).enumerate() {
        let got = got.trim_end_matches([' ', '\t']);
        if got != expected {
            findings.push(Finding::new(
                Rule::StaleInventory,
                page,
                block.line + r,
                got,
                format!("the tree says `{expected}`"),
            ));
        }
    }
    if have != want.len() {
        findings.push(Finding::new(
            Rule::StaleInventory,
            page,
            block.line + common,
            &format!("{have} rows"),
            format!(
                "the tree has {} — regenerate with `cargo run -p axle_doccheck -- --write`",
                want.len()
            ),
        ));
    }
}

/// The fenced inventory blocks of a page, in order — each a fence followed by
/// a directory header, whatever the directory is called.
///
/// A row carries no line ending. `text.split('\n')` leaves the `\r` of a CRLF
/// checkout on the row, and a generated row never has one, so a page read on a
/// Windows tree would report every row of every block — with both sides
/// printing character for character identical. The artefact belongs to the
/// checkout, not to the page: strip it where the row is read.
fn blocks_of(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim() != "```" || i + 1 >= lines.len() || !is_block_header(lines[i + 1]) {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut j = i + 2;
        while j < lines.len() && lines[j].trim() != "```" {
            j += 1;
        }
        out.push(Block {
            line: start + 1,
            rows: lines[start..j]
                .iter()
                .map(|s| s.trim_end_matches('\r').to_string())
                .collect(),
        });
        i = j;
    }
    out
}

/// Whether a line opens a generated inventory block: a directory's own label,
/// one name ending in `/` and holding no other slash or whitespace (`src/`,
/// `axle/`, `native/`). A prose line that ends in `/` because it was wrapped
/// carries a space, and is not mistaken for a block.
fn is_block_header(line: &str) -> bool {
    let Some(name) = line.trim().strip_suffix('/') else {
        return false;
    };
    !name.is_empty() && !name.contains(['/', ' ', '\t'])
}

/// Replace each inventory block's body with its generated rows, leaving the
/// fences and everything between blocks untouched.
fn replace_blocks(text: &str, generated: &[Vec<String>]) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    let mut g = 0;
    while i < lines.len() {
        if lines[i].trim() != "```" || i + 1 >= lines.len() || !is_block_header(lines[i + 1]) {
            out.push(lines[i].to_string());
            i += 1;
            continue;
        }
        out.push(lines[i].to_string());
        let mut j = i + 2;
        while j < lines.len() && lines[j].trim() != "```" {
            j += 1;
        }
        match generated.get(g) {
            Some(rows) => {
                out.extend(rows.iter().cloned());
                g += 1;
            }
            None => out.extend(lines[i + 1..j].iter().map(|s| s.to_string())),
        }
        i = j;
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    /// How many trees the sema page inventories, one block each.
    const SEMA_TREES: usize = 6;

    /// A page the check must reject, and the writer's repair of it, over a
    /// synthetic tree — the two halves of "a gate is tested or it is
    /// decoration".
    #[test]
    fn test_a_drifted_block_is_rejected_and_the_writer_repairs_it() {
        let dir = tempfile::tempdir().expect("a temporary directory is creatable");
        let root = dir.path();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").expect("the fixture is writable");
        for parent in [
            "docs/internal/sema",
            "crates/2-sema/axle_sema/src",
            "crates/2-sema/axle_sema_lowering/src",
            "crates/2-sema/axle_sema_passes/src",
            "crates/2-sema/axle_sema_core/src",
            "crates/2-sema/axle_sema_facts/src",
            "crates/2-sema/axle_sema_decisions/src",
        ] {
            fs::create_dir_all(root.join(parent)).expect("the fixture tree is creatable");
        }
        fs::write(
            root.join("crates/2-sema/axle_sema/src/lib.rs"),
            "pub fn a() {}\n",
        )
        .expect("the fixture is writable");
        // The page holds one block per registered tree, with the rows
        // deliberately wrong.
        let block = "```
src/
  lib.rs  999
```

";
        let page = format!(
            "# sema

{}",
            block.repeat(SEMA_TREES)
        );
        fs::write(root.join("docs/internal/sema/tree.md"), page).expect("the fixture is writable");

        let report = crate::run(&Config::for_repo(root.to_path_buf()));
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.rule == Rule::StaleInventory),
            "a row that disagrees with the tree must be reported"
        );

        write_all(root).expect("the writer repairs a page whose block count matches");
        let report = crate::run(&Config::for_repo(root.to_path_buf()));
        assert!(
            !report
                .findings
                .iter()
                .any(|f| f.rule == Rule::StaleInventory),
            "the regenerated page must agree with the tree:\n{}",
            report.render()
        );
    }

    /// A page that does not exist declares no inventory, so the check stays
    /// silent in a synthetic tree — which is why the repository's own pages
    /// are asserted to exist here. Without this, deleting a page would turn
    /// its half of the gate off with nothing going red.
    #[test]
    fn test_every_registered_page_and_directory_exists() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|p| p.join("CLAUDE.md").is_file())
            .expect("the repository root is above this crate");
        for inv in INVENTORIES {
            assert!(
                root.join(inv.page).is_file(),
                "{} is registered and does not exist",
                inv.page
            );
            for tree in inv.trees {
                assert!(
                    root.join(tree.dir).is_dir(),
                    "{} is inventoried on {} and does not exist",
                    tree.dir,
                    inv.page
                );
            }
        }
    }

    /// A block opens on a directory label and nothing else: a prose line that
    /// merely ends in `/` because it wrapped must not be mistaken for one.
    #[test]
    fn test_is_block_header_rejects_a_wrapped_prose_line() {
        assert!(is_block_header("src/"));
        assert!(is_block_header("  native/"));
        assert!(!is_block_header("`tokenize_recovering` /"));
        assert!(!is_block_header("path/to/"));
        assert!(!is_block_header("src"));
    }

    /// A page whose working-tree checkout is CRLF is not a page that drifted.
    ///
    /// Windows' `core.autocrlf=true` leaves the checkout in CRLF while git
    /// stores LF, so a row read from such a page carries a trailing `\r` the
    /// generated row does not. Comparing the two verbatim reports every row of
    /// every block, and prints both sides character for character identical —
    /// a report that names no repair, since `--write` regenerates the very rows
    /// it would have to change.
    #[test]
    fn test_a_crlf_page_is_not_reported_stale_against_lf_rows() {
        let page = "# sema\r\n\r\n```\r\nsrc/\r\n  lib.rs  12\r\n```\r\n";
        let blocks = blocks_of(page);
        assert_eq!(blocks.len(), 1, "the fixture holds one fenced block");

        let want = vec!["src/".to_string(), "  lib.rs  12".to_string()];
        let mut findings = Vec::new();
        compare("page.md", &blocks[0], &want, &mut findings);

        assert!(
            findings.is_empty(),
            "a CRLF checkout is not a divergence, got {findings:?}"
        );
    }
}
