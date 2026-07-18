//! `axle_doc` — auto-generate the stdlib API reference from `.axle`
//! source files.
//!
//! Walks `--root` (default `crates/5-stdlib/axle_stdlib/axle`) recursively,
//! tokenises each `*.axle` file via [`axle_lexer`], and emits one
//! `{slug}.json` per source file under `--out` plus an `index.json`.
//! Each declaration carries the `///` doc-comment block that preceded
//! it (prose rendered to inline HTML), so the human-written
//! documentation stays attached to the canonical source.
//!
//! ## Consumer
//!
//! The Svelte docs site (`web/apps/docs`) reads this JSON directly for
//! its stdlib reference pages: `web/tools/gen-reference.mjs` runs this
//! tool, then the `MethodSummary` / `MethodDetail` components transcribe
//! the model — no Markdown is re-parsed in JS.
//!
//! **Why `docs/` not `.claude/docs/`:** the latter is the compiler's
//! internal spec tree consumed by skills / contributors; user-facing
//! content lives under the repo's top-level `docs/` and `web/`.
//!
//! ## Why a separate crate, not `axle build --emit doc`
//!
//! `axle_doc` only needs the lexer — no parser, no sema, no codegen —
//! so it builds in seconds even on a clean checkout and runs in CI
//! without dragging in the LLVM toolchain.

mod extract;
mod render;

use std::fs;
use std::path::{Path, PathBuf};

use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "axle_doc", about = "Auto-generate Axle stdlib API reference")]
struct Args {
    /// Root directory to scan for `.axle` source files.
    #[arg(long, default_value = "crates/5-stdlib/axle_stdlib/axle")]
    root: PathBuf,
    /// Output directory for the generated JSON (`{slug}.json` per module
    /// plus `index.json`).
    #[arg(long, default_value = "web/apps/docs/src/content/reference")]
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
    // Clean stale generated `*.json` at the top level of `--out`.
    // Without this, renaming a module — or collapsing `text/text` to
    // `text` — would leave the old slug file behind and the rendered
    // nav would carry two entries pointing at the same content. The
    // index is regenerated below.
    if let Ok(read) = fs::read_dir(&args.out) {
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("json") {
                let _ = fs::remove_file(&path);
            }
        }
    }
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

        let out_file = args.out.join(format!("{module_slug}.json"));
        let rendered = render::render_module_json(&module, &module_slug)?;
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

    // Sort by human label so a collapsed parent (`std/text`) lands
    // BEFORE its submodules (`std/text/json`) in the index. Path-based
    // sort would interleave `text/text.axle` alphabetically among
    // `text/regex.axle` etc., which reads wrong in the rendered nav.
    entries.sort_by(|a, b| a.label.cmp(&b.label));

    let index = render::render_index_json(&entries)?;
    let index_path = args.out.join("index.json");
    fs::write(&index_path, index).map_err(|e| format!("writing {}: {e}", index_path.display()))?;

    println!(
        "axle_doc: wrote {} module file(s) + index to {}",
        entries.len(),
        args.out.display()
    );
    Ok(())
}

/// One module in the generated `index.json`.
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

/// Path-component vec, with the trailing duplication collapsed:
/// `text/text` → `["text"]`, `collections/collections` → `["collections"]`.
/// The stdlib convention is one `<name>.axle` per `<name>/` directory
/// as the package entry point; doubling the segment in the slug /
/// label is noise. Submodule files (`text/json.axle`) stay
/// `text/json` because the leaf differs from its parent.
fn parts_collapsed(rel: &Path) -> Vec<&str> {
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if parts.len() >= 2 && parts[parts.len() - 1] == parts[parts.len() - 2] {
        parts[..parts.len() - 1].to_vec()
    } else {
        parts
    }
}

/// `numeric/random` → `numeric_random` (filename-safe).
/// `text/text` → `text` (parent-name collapse, see [`parts_collapsed`]).
fn slug_from_relative(rel: &Path) -> String {
    parts_collapsed(rel).join("_")
}

/// `numeric/random` → `std/numeric/random` (human label).
/// `text/text` → `std/text` (parent-name collapse, see [`parts_collapsed`]).
fn module_label_from_relative(rel: &Path) -> String {
    let joined = parts_collapsed(rel).join("/");
    format!("std/{joined}")
}
