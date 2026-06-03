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
mod sitemap;

use std::fs;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};

/// Environment variable GitLab populates with the live Pages URL.
/// Consulted as the auto base-url when `--base-url` is absent.
const CI_PAGES_URL_ENV: &str = "CI_PAGES_URL";

/// Built-in default origin when neither `--base-url` nor
/// `CI_PAGES_URL` is set. CI also passes this same value explicitly
/// via the `PAGES_BASE_URL` pipeline variable (`--base-url`), so the
/// canonical domain can be changed in one place without a rebuild.
const DEFAULT_BASE_URL: &str = "https://doc.axle-lang.dev";

#[derive(Parser, Debug)]
#[command(name = "axle_doc", about = "Auto-generate Axle stdlib API reference")]
struct Args {
    /// Optional sub-command. When absent, the stdlib API reference is
    /// generated (the default, backward-compatible behaviour).
    #[command(subcommand)]
    command: Option<Command>,
    /// Root directory to scan for `.axle` source files.
    #[arg(long, default_value = "crates/axle_stdlib/axle")]
    root: PathBuf,
    /// Output directory for the generated markdown.
    #[arg(long, default_value = "docs/src/stdlib/reference")]
    out: PathBuf,
    /// Path to the mdBook `SUMMARY.md` to patch with auto-generated
    /// sub-entries. mdBook only renders chapters listed in
    /// SUMMARY.md, so without this the per-module `.md` files exist
    /// on disk but never become HTML pages. axle_doc inserts the
    /// sub-entries between `<!-- AXLE_DOC_REFERENCE_BEGIN -->` and
    /// `<!-- AXLE_DOC_REFERENCE_END -->`; if the markers are absent
    /// it appends them after the first line ending with
    /// `reference/README.md)` so the user only has to set up the
    /// SUMMARY entry once.
    #[arg(long, default_value = "docs/src/SUMMARY.md")]
    summary: PathBuf,
    /// Print one summary line per processed file.
    #[arg(short, long)]
    verbose: bool,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Emit `sitemap.xml` + `robots.txt` from a built mdBook HTML
    /// tree. Run this AFTER `mdbook build`, pointing `--site` at the
    /// rendered output directory (`book/book` or the published
    /// `public`).
    Sitemap(SitemapArgs),
}

#[derive(clap::Args, Debug)]
struct SitemapArgs {
    /// Directory of rendered mdBook HTML to enumerate.
    #[arg(long)]
    site: PathBuf,
    /// Site origin used as the canonical `<loc>` base. When omitted,
    /// `CI_PAGES_URL` is used if set, otherwise the project's custom
    /// domain.
    #[arg(long)]
    base_url: Option<String>,
}

fn main() {
    let args = Args::parse();
    let result = match &args.command {
        Some(Command::Sitemap(sm)) => sitemap::generate(&sm.site, &resolve_base_url(sm)),
        None => run(&args),
    };
    if let Err(e) = result {
        eprintln!("axle_doc: {e}");
        std::process::exit(1);
    }
}

/// Resolve the sitemap base URL by precedence: explicit `--base-url`,
/// then the `CI_PAGES_URL` GitLab auto-provides, then the built-in
/// custom-domain default.
fn resolve_base_url(args: &SitemapArgs) -> String {
    if let Some(explicit) = &args.base_url {
        return explicit.clone();
    }
    std::env::var(CI_PAGES_URL_ENV).unwrap_or_else(|_| DEFAULT_BASE_URL.to_string())
}

fn run(args: &Args) -> Result<(), String> {
    fs::create_dir_all(&args.out).map_err(|e| format!("creating {}: {e}", args.out.display()))?;
    // Clean stale auto-generated files (`*.md` at the top level of
    // `--out`). Without this, renaming a module — or collapsing
    // `text/text` to `text` — would leave the old slug file behind
    // and the rendered nav would carry two entries pointing at the
    // same content. We only touch markdown files in the immediate
    // directory; the README is regenerated below.
    if let Ok(read) = fs::read_dir(&args.out) {
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("md") {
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

    // Sort by human label so a collapsed parent (`std/text`) lands
    // BEFORE its submodules (`std/text/json`) in the index and the
    // SUMMARY. Path-based sort would interleave `text/text.axle`
    // alphabetically among `text/regex.axle` etc., which reads
    // wrong in the rendered nav.
    entries.sort_by(|a, b| a.label.cmp(&b.label));

    let index = render::render_index(&entries);
    let index_path = args.out.join("README.md");
    fs::write(&index_path, index).map_err(|e| format!("writing {}: {e}", index_path.display()))?;

    // Patch SUMMARY.md so mdBook renders the per-module pages.
    // Skipped silently when the file is missing — keeps the tool
    // usable standalone (e.g. one-off `--out /tmp/foo` runs that
    // don't target the book).
    if args.summary.exists() {
        patch_summary(&args.summary, &entries)?;
    } else if args.verbose {
        println!(
            "axle_doc: --summary {} not found, skipping SUMMARY patch",
            args.summary.display()
        );
    }

    println!(
        "axle_doc: wrote {} module file(s) + index to {}",
        entries.len(),
        args.out.display()
    );
    Ok(())
}

/// Marker comments delimiting the auto-generated reference block
/// inside the user's SUMMARY.md. mdBook treats HTML comments as
/// invisible — they render to nothing in the side-nav.
const SUMMARY_BEGIN: &str = "<!-- AXLE_DOC_REFERENCE_BEGIN -->";
const SUMMARY_END: &str = "<!-- AXLE_DOC_REFERENCE_END -->";

/// Rewrite the block between `SUMMARY_BEGIN` and `SUMMARY_END` in
/// `summary_path` with one indented sub-entry per generated module.
/// If the markers are absent, insert them right after the line that
/// links the auto-gen index (`./stdlib/reference/README.md`) so the
/// user gets working nav on first run without editing the file.
///
/// Idempotent: re-runs replace the block in place, so module
/// add/remove cycles converge to the current `entries` set.
fn patch_summary(summary_path: &Path, entries: &[IndexEntry]) -> Result<(), String> {
    let source = fs::read_to_string(summary_path)
        .map_err(|e| format!("reading {}: {e}", summary_path.display()))?;

    let block = render_summary_block(entries);

    let patched = match (source.find(SUMMARY_BEGIN), source.find(SUMMARY_END)) {
        (Some(begin), Some(end)) if end > begin => {
            // Replace existing block (markers included so we keep
            // the same insertion shape on the next run).
            let end_line_end = source[end..]
                .find('\n')
                .map(|n| end + n + 1)
                .unwrap_or(source.len());
            let begin_line_start = source[..begin].rfind('\n').map(|n| n + 1).unwrap_or(0);
            format!(
                "{prefix}{block}{suffix}",
                prefix = &source[..begin_line_start],
                block = block,
                suffix = &source[end_line_end..],
            )
        }
        _ => {
            // Insert markers + block after the line that points at
            // the auto-gen index. If no such line exists we leave
            // SUMMARY.md untouched and surface a hint — the user has
            // to add the index link manually before we know where to
            // inject the sub-entries.
            let Some(anchor) = source
                .lines()
                .position(|l| l.contains("reference/README.md)"))
            else {
                eprintln!(
                    "axle_doc: SUMMARY.md has no `./stdlib/reference/README.md` \
                     link — skipping nav patch. Add the link once, then re-run."
                );
                return Ok(());
            };
            let split = source
                .split_inclusive('\n')
                .take(anchor + 1)
                .collect::<String>();
            let rest = &source[split.len()..];
            format!("{split}{block}{rest}")
        }
    };

    fs::write(summary_path, patched)
        .map_err(|e| format!("writing {}: {e}", summary_path.display()))?;
    Ok(())
}

/// Render the marker-delimited sub-entry block. Indented four
/// spaces so mdBook nests them under the parent `[API reference]`
/// link.
fn render_summary_block(entries: &[IndexEntry]) -> String {
    let mut out = String::new();
    out.push_str("    ");
    out.push_str(SUMMARY_BEGIN);
    out.push('\n');
    for entry in entries {
        out.push_str(&format!(
            "    - [`{label}`](./stdlib/reference/{slug}.md)\n",
            label = entry.label,
            slug = entry.slug,
        ));
    }
    out.push_str("    ");
    out.push_str(SUMMARY_END);
    out.push('\n');
    out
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
