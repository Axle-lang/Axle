//! The stdlib build exports every enum's `(variant, discriminant)` table from
//! a fold of its own (`build.rs`, pre-discovery), so that a sibling module
//! synthesising the enum from metadata carries the same tags as the owning
//! module's sema lowering. Two folds of one rule are one rule only while they
//! agree, and nothing in the build compares them: sema lowers the owning
//! module and codegen reads *its* tags, the metadata is read by *other*
//! modules, and a divergence shows up as a `match` in one module comparing
//! against a tag the other module never emits.
//!
//! This test lowers every stdlib `.axle` that declares an enum through sema,
//! the way the build does, and holds each variant table against the exported
//! one. It carries a non-vacuity assertion so an empty corpus cannot pass it.

use std::fs;
use std::path::{Path, PathBuf};

use axle_hir::program::HirTypeDef;
use axle_hir_exports::{HirTypeExportKind, StdlibMetadata};

use axle_sema::AnalyzeOptions;

/// The module path the build gives a stdlib file: the directory chain under
/// `axle/` plus the stem, with a stem that repeats its directory collapsed
/// (`axle/net/net.axle` is `std/net`). Mirrors `build.rs`'s discovery.
fn module_path_of(root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    let stem = rel
        .file_stem()
        .and_then(|s| s.to_str())
        .expect("an `.axle` file has a stem");
    let mut segments: Vec<String> = rel
        .parent()
        .into_iter()
        .flat_map(|p| p.components())
        .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
        .collect();
    if segments.last().map(String::as_str) != Some(stem) {
        segments.push(stem.to_string());
    }
    format!("std/{}", segments.join("/"))
}

fn axle_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("the stdlib source tree is readable") {
        let path = entry.expect("a readable directory entry").path();
        if path.is_dir() {
            axle_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("axle") {
            out.push(path);
        }
    }
}

#[test]
fn test_enum_tags_lockstep_every_exported_table_matches_the_owning_lowering() {
    let stdlib = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
        .expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    // Sema sees the runtime's modules under the stdlib's, as the build does:
    // `lang.axle` declares `Exception` and `Closeable`, which the io modules
    // extend and implement.
    let mut meta = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA)
        .expect("RUNTIME_METADATA must deserialize as StdlibMetadata");
    meta.modules.extend(stdlib.modules.iter().cloned());
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("axle");
    let mut files = Vec::new();
    axle_files(&root, &mut files);
    files.sort();

    let mut compared = 0usize;
    let mut mismatches = Vec::new();
    for file in &files {
        let text = fs::read_to_string(file).expect("a stdlib source file is readable");
        let declares_enum = text.lines().any(|l| l.trim_start().starts_with("enum "));
        if !declares_enum {
            continue;
        }
        let tokens = axle_lexer::tokenize(&text).expect("a stdlib module lexes");
        let program = axle_parser::parse(tokens).expect("a stdlib module parses");
        let module_path = module_path_of(&root, file);
        let opts = AnalyzeOptions::for_stdlib_with(&meta).in_module(&module_path);
        let hir = axle_sema::analyze_with_opts(&program, opts)
            .unwrap_or_else(|errs| panic!("sema rejected {}: {errs:?}", file.display()));

        for (_, def) in &hir.types {
            let HirTypeDef::Enum { name, variants, .. } = def else {
                continue;
            };
            let Some((owner, export)) = meta.find_enum_any_module(name) else {
                // A private enum of the module has no export to compare.
                continue;
            };
            // Only the module that declares the enum ran the fold under test;
            // an enum another module's signature named was synthesised from
            // this very export and would compare it against itself.
            if owner != module_path {
                continue;
            }
            let HirTypeExportKind::Enum {
                variants: exported, ..
            } = &export.kind
            else {
                unreachable!("`find_enum_any_module` returns an enum export");
            };
            let lowered: Vec<(String, i64)> = variants
                .iter()
                .map(|v| (v.name.clone(), v.discriminant))
                .collect();
            if &lowered != exported {
                mismatches.push(format!(
                    "{module_path}::{name}: sema {lowered:?}, export {exported:?}"
                ));
            }
            compared += 1;
        }
    }

    // Every exported stdlib enum is declared by one of the files walked
    // above, so the count of exports is the count of folds this test reads.
    let exported = stdlib
        .modules
        .iter()
        .flat_map(|m| m.hir.types.iter())
        .filter(|t| matches!(t.kind, HirTypeExportKind::Enum { .. }))
        .count();
    assert!(exported > 0, "the corpus declares no exported enum");
    assert_eq!(
        compared, exported,
        "every exported enum table is compared against its owning module's fold"
    );
    assert!(
        mismatches.is_empty(),
        "enum tag tables diverge:\n{}",
        mismatches.join("\n")
    );
}
