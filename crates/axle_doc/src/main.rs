//! `axle_doc` — auto-generate stdlib API reference from `.axle`
//! source files.
//!
//! Walks `--root` (default `crates/axle_stdlib/axle`) recursively,
//! tokenises each `*.axle` file via [`axle_lexer`], and emits one
//! markdown file per source file under `--out` (default
//! `docs/src/stdlib/reference`). Each declaration carries the
//! `///` doc-comment block that preceded it, so the human-written
//! prose stays attached to the canonical source.
//!
//! **Why `docs/` not `.claude/docs/`:** the latter is the
//! compiler's internal spec tree consumed by skills / contributors;
//! user-facing book content lives at the repo's top-level `docs/`.
//!
//! ## Output shape
//!
//! For `crates/axle_stdlib/axle/numeric/random.axle` we produce
//! `docs/src/stdlib/reference/numeric_random.md` with:
//!
//! ```markdown
//! # `std/numeric/random`
//!
//! ## Free functions
//!
//! ### `fn nextI64() : i64`
//! _doc comment lifted from the source._
//!
//! ## class Random
//!
//! Fields:
//! - `handle : i64`
//!
//! Methods:
//! ### `fn nextI32() : i32`
//! …
//! ```
//!
//! Plus a `README.md` index at the root listing every generated
//! file so the mdBook `SUMMARY.md` can link to a single entry.
//!
//! ## Why a separate crate, not `axle build --emit doc`
//!
//! `axle_doc` only needs the lexer — no parser, no sema, no
//! codegen — so it builds in seconds even on a clean checkout and
//! can run inside the CI Pages job without dragging in the LLVM
//! toolchain. Promoting it to an `axle doc` subcommand is a
//! follow-up once the CLI grows a hierarchical command surface
//! that justifies the extra `clap` boilerplate.

mod extract;
mod render;

use std::fs;
use std::path::{Path, PathBuf};

use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "axle_doc", about = "Auto-generate Axle stdlib API reference")]
struct Args {
    /// Root directory to scan for `.axle` source files.
    #[arg(long, default_value = "crates/axle_stdlib/axle")]
    root: PathBuf,
    /// Output directory for the generated markdown.
    #[arg(long, default_value = "docs/src/stdlib/reference")]
    out: PathBuf,
    /// Print one summary line per processed file.
    #[arg(short, long)]
    verbose: bool,
}

fn main() {
    let args = Args::parse();
    if let Err(e) = run(&args) {
        eprintln!("axle_doc: {e}");
        std::process::exit(1);
    }
}

fn run(args: &Args) -> Result<(), String> {
    fs::create_dir_all(&args.out).map_err(|e| format!("creating {}: {e}", args.out.display()))?;
    let sources = collect_axle_files(&args.root)?;
    if sources.is_empty() {
        return Err(format!(
            "no `.axle` files found under {}",
            args.root.display()
        ));
    }

    let mut entries: Vec<IndexEntry> = Vec::new();
    for src_path in &sources {
        let relative = src_path
            .strip_prefix(&args.root)
            .unwrap_or(src_path)
            .with_extension("");
        let module_slug = slug_from_relative(&relative);
        let module_label = module_label_from_relative(&relative);

        let source = fs::read_to_string(src_path)
            .map_err(|e| format!("reading {}: {e}", src_path.display()))?;
        let module = match extract::extract_module(&module_label, &source) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("axle_doc: skipping {} ({e})", src_path.display());
                continue;
            }
        };
        if module.is_empty() {
            continue;
        }

        let out_file = args.out.join(format!("{module_slug}.md"));
        let rendered = render::render_module(&module);
        fs::write(&out_file, rendered)
            .map_err(|e| format!("writing {}: {e}", out_file.display()))?;

        if args.verbose {
            println!(
                "  {} → {} ({} class(es), {} fn(s))",
                src_path.display(),
                out_file.display(),
                module.classes.len(),
                module.free_functions.len()
            );
        }
        entries.push(IndexEntry {
            slug: module_slug,
            label: module_label,
        });
    }

    let index = render::render_index(&entries);
    let index_path = args.out.join("README.md");
    fs::write(&index_path, index).map_err(|e| format!("writing {}: {e}", index_path.display()))?;

    println!(
        "axle_doc: wrote {} module file(s) + index to {}",
        entries.len(),
        args.out.display()
    );
    Ok(())
}

/// One line in the auto-generated index README.
struct IndexEntry {
    slug: String,
    label: String,
}

/// Recursively collect every `*.axle` file under `root`, sorted
/// for a deterministic output order across runs / platforms.
fn collect_axle_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    walk(root, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let read = fs::read_dir(dir).map_err(|e| format!("reading dir {}: {e}", dir.display()))?;
    for entry in read {
        let entry = entry.map_err(|e| format!("dir entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("axle") {
            out.push(path);
        }
    }
    Ok(())
}

/// `numeric/random` → `numeric_random` (filename-safe).
fn slug_from_relative(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("_")
}

/// `numeric/random` → `std/numeric/random` (human label).
fn module_label_from_relative(rel: &Path) -> String {
    let joined = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/");
    format!("std/{joined}")
}
