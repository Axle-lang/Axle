//! CONV-017 — a production file is at most 450 lines.
//!
//! A focused file stays readable and reviewable, and the cap is what has driven
//! every split this repository has made. Past it the answer is to cut along the
//! seam the file already has; an allowlist entry is the answer only when the
//! bulk is a data table with no cohesion boundary to cut at.
//!
//! # The boundary is the tree's, not a guess
//!
//! Only production lines count, and deciding which those are is where a line
//! scan goes wrong. Cutting the file at the first `#[cfg(test)]` reads
//! `#[cfg(test)] mod helper;` — a **file** declaration, not an inline module —
//! as the start of test code, so every production line below it is uncounted
//! and a file of any length passes the cap.
//!
//! [`SourceFile::production_lines`](crate::corpus::SourceFile::production_lines)
//! takes the exact span of each test-gated item instead. There is no boundary to
//! get right: a `mod helper;` declares a sibling file and spans one line, an
//! inline `mod tests { … }` spans its braces, and production code beside either
//! is read because it is a sibling.
//!
//! # The allowlist is entries, not paths
//!
//! Each row carries the reason it is there. A path with no reason is a path
//! somebody added to make a build green, and the difference is the whole value
//! of the list.
//!
//! A row that silences nothing is reported too — the same rule
//! `tools/doccheck.toml` holds its own exceptions to. A file split below the cap
//! keeps its entry otherwise, and the entry is then a standing permission
//! nobody granted for the file it now names.
//!
//! The other way a row goes stale — the file moved, so nothing is read at that
//! path — is a claim about *this repository's* table rather than about a
//! corpus, and it is asserted where the table lives, in the tests below. Asked
//! of any corpus, it would report every row over every fixture tree.

use super::Pass;
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

pub struct FileLength;

/// The cap.
const MAX_LINES: usize = 450;

/// A file whose bulk is a data table with no cohesion boundary to cut at.
struct Oversized {
    /// Repository-relative path.
    path: &'static str,
    /// Why splitting it would be arbitrary. One line, and the row is worthless
    /// without it.
    why: &'static str,
}

/// The allowlist.
const ORGANIC: &[Oversized] = &[
    Oversized {
        path: "crates/0-base/axle_common/src/abi/symbol.rs",
        why: "one `pub const NAME: &str` per linker symbol — a flat name table whose value is that every symbol reads in one place (sibling of limits.rs / labels.rs)",
    },
    Oversized {
        path: "crates/0-base/axle_common/src/limits.rs",
        why: "the shared-threshold table (CONV-007 requires one module); each constant carries its conservativity direction, so the bulk is doc comment over a flat list",
    },
    Oversized {
        path: "crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs",
        why: "one `RuntimeFnDef` row per runtime symbol — a flat table with no cohesion seam, split from its descriptors and queries in `runtime_fn/mod.rs` (sibling of symbol.rs / limits.rs)",
    },
    Oversized {
        path: "crates/3-codegen/axle_codegen/src/labels.rs",
        why: "LL_* string constants",
    },
    Oversized {
        path: "crates/5-stdlib/axle_stdlib/build.rs",
        why: "the stdlib build pipeline, whose stages are one sequence: lex and parse \
              every `.axle`, run sema, emit bitcode, and check each `native/*.rs` against \
              its `.axle` sibling. Splitting it would put the order in a `mod.rs` and the \
              stages beside it, and the order is the contract — if this script succeeds, \
              the stdlib is functional by construction"
    },
    Oversized {
        path: "crates/4-runtime/axle_runtime/build.rs",
        why: "runtime HIR→metadata extraction build script — flat per-variant export arms, no natural split",
    },
    Oversized {
        path: "crates/5-stdlib/axle_stdlib/build_modules/metadata.rs",
        why: "stdlib metadata table — dense, no natural split",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/stdlib_metadata/types.rs",
        why: "stdlib metadata schema — cohesive export struct definitions, no natural split",
    },
    Oversized {
        path: "crates/2-sema/axle_sema/src/pretty/hir_dump/expr.rs",
        why: "one render arm per HirExprKind — flat dispatcher, no natural split",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/expr/payloads.rs",
        why: "the HirExpr per-variant payload struct/enum definitions — one cohesive data-shape set, no natural split",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/expr/mod.rs",
        why: "the HirExprKind variant set — one documented variant per language construct; a Rust enum cannot be split across files and the exhaustiveness contract IS that enum (sibling of expr/payloads.rs)",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/program/function.rs",
        why: "the HirFunction struct definition — cohesive field set, no natural split",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/program/mod.rs",
        why: "the HirProgram state struct — one documented field per analysis result, no cohesion split (sibling of program/function.rs)",
    },
    Oversized {
        path: "crates/2-sema/axle_sema/src/hir_analyses/schedule.rs",
        why: "the analyses order table — one documented row per analysis (label, requires, entry point, ran-bit); the file's value IS that the whole order reads in one place, so any split is arbitrary",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/ty/classify.rs",
        why: "one enumerated verdict per HirType variant per predicate — flat predicate table, no natural split",
    },
    Oversized {
        path: "crates/2-sema/axle_sema/src/hir_passes/escape/arena/escape.rs",
        why: "frame-escape walker + the rustfmt-expanded exhaustive HirExprKind no-op enumeration (compile-forced arena-UAF guard) — the overage is a flat variant list, no cohesion split",
    },
    Oversized {
        path: "crates/3-codegen/axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs/catalog.rs",
        why: "one LLVM attribute set per runtime symbol — a flat table with no cohesion boundary to cut at; its projection and appliers live in the sibling plan.rs",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/visitor/visit.rs",
        why: "the HIR visitor descent skeleton — one arm per HirExprKind/HirStmtKind, the exhaustiveness contract lives in one match, no cohesion split",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/visitor/visit_mut.rs",
        why: "the mutable twin of visit.rs — same one-arm-per-kind exhaustive descent skeleton, the CONV-028 contract lives in one match, no cohesion split",
    },
    Oversized {
        path: "crates/2-sema/axle_sema/src/hir_analyses/param_ref_attrs.rs",
        why: "per-variant reference-attribute walker — flat HirExprKind enumeration, no natural split (sibling of escape/arena/escape.rs)",
    },
    Oversized {
        path: "crates/2-sema/axle_sema/src/error/code.rs",
        why: "the E0xxx catalogue — one documented variant per diagnostic plus the wire list that must name every one; a Rust enum cannot be split across files, and splitting the docs off the codes is what the file exists to prevent",
    },
    Oversized {
        path: "crates/0-base/axle_hir/src/stmt/payloads.rs",
        why: "the HirStmt per-variant payload struct/enum definitions — one cohesive data-shape set, no natural split (sibling of expr/payloads.rs)",
    },
    Oversized {
        path: "crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs",
        why: "collection-construct lowering (list / map / set literals + element ops) — one cohesive per-construct dispatch, the overage is the flat construct enumeration",
    },
    Oversized {
        path: "crates/2-sema/axle_sema/src/hir_passes/async_lowering/segments.rs",
        why: "the async state-machine segmentation — one cohesive suspension-point split walk, no natural cohesion boundary within a single machine's segmenter",
    },
];

impl Pass for FileLength {
    fn rule(&self) -> Rule {
        Rule::FileTooLong
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production_and_build_scripts() {
            let path = file.path.to_string_lossy().replace('\\', "/");
            let lines = file.production_lines().count();
            if let Some(row) = ORGANIC.iter().find(|o| o.path == path) {
                if lines <= MAX_LINES {
                    report.push(Finding {
                        rule: Rule::FileTooLong,
                        file: file.path.clone(),
                        line: 0,
                        found: format!("allowlisted at {lines} lines, under the cap"),
                        remedy: format!(
                            "drop the row: it reads `{}`, and the file no longer needs \
                             saying so. An entry that silences nothing is a standing \
                             permission nobody granted for the file it now names",
                            row.why
                        ),
                    });
                }
                continue;
            }
            if lines <= MAX_LINES {
                continue;
            }
            report.push(Finding {
                rule: Rule::FileTooLong,
                file: file.path.clone(),
                line: MAX_LINES + 1,
                found: format!("{lines} production lines"),
                remedy: "split it along the seam it already has — by the question each \
                         part answers, not by the Rust type (CONV-017/018). If the bulk \
                         really is a data table with no boundary to cut at, add a row to \
                         `ORGANIC` with the reason, which is what makes the list worth \
                         reading"
                    .to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row carries its reason. A path with no reason is a path somebody
    /// added to make a build green.
    #[test]
    fn test_every_allowlist_row_says_why() {
        for row in ORGANIC {
            assert!(
                row.why.len() > 20,
                "{} is allowlisted with no reason worth reading",
                row.path
            );
        }
    }

    /// And every row names a file that exists — an entry silencing nothing is
    /// a claim about a file nobody can check.
    #[test]
    fn test_every_allowlist_row_names_a_real_file() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|p| p.join("CLAUDE.md").is_file())
            .expect("the repository root is above this crate");
        for row in ORGANIC {
            assert!(
                root.join(row.path).is_file(),
                "{} is allowlisted and does not exist",
                row.path
            );
        }
    }
}
