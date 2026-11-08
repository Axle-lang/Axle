//! `axle fmt` — format `.axle` sources in place, or check formatting.
//!
//! For each target file the formatter's [`FmtConfig`] is resolved from the
//! project that owns the file (its `axle.toml` `[fmt]` table, defaults
//! otherwise), the source is run through [`axle_fmt::format_source`], and
//! the result is either written back (default) or compared (`--check`).
//! A file that fails to lex / parse is reported and never rewritten.

use std::fs;
use std::path::{Path, PathBuf};

use colored::*;

use axle_cli::errors;
use axle_fmt::{FmtConfig, FmtError, FmtOverrides};
use axle_project::layout::AXLE_EXT;

/// Run the formatter over `files` (or the current directory when empty).
/// In check mode, prints the files that would change and fails if any do.
pub(crate) fn fmt_command(files: Vec<PathBuf>, check: bool) -> Result<(), String> {
    let targets = collect_targets(&files)?;
    if targets.is_empty() {
        println!("{}", "no .axle files found".yellow());
        return Ok(());
    }

    let mut changed: Vec<PathBuf> = Vec::new();
    let mut had_error = false;

    for path in targets {
        let source = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "{}",
                    format!("error: cannot read {}: {}", path.display(), e).red()
                );
                had_error = true;
                continue;
            }
        };
        let cfg = config_for(&path);
        match axle_fmt::format_source(&source, &cfg) {
            Ok(formatted) if formatted == source => {}
            Ok(formatted) => {
                if check {
                    changed.push(path);
                } else if let Err(e) = fs::write(&path, &formatted) {
                    eprintln!(
                        "{}",
                        format!("error: cannot write {}: {}", path.display(), e).red()
                    );
                    had_error = true;
                } else {
                    println!("{}", format!("formatted {}", path.display()).green());
                }
            }
            Err(errs) => {
                report_errors(&path, &source, &errs);
                had_error = true;
            }
        }
    }

    finish(check, changed, had_error)
}

/// Render the outcome: list the would-change set under `--check` (failing
/// if non-empty), and surface any parse / IO failure as a non-zero exit.
fn finish(check: bool, changed: Vec<PathBuf>, had_error: bool) -> Result<(), String> {
    if check && !changed.is_empty() {
        eprintln!("{}", "the following files are not formatted:".yellow());
        for p in &changed {
            eprintln!("  {}", p.display());
        }
        return Err(String::new());
    }
    if had_error {
        return Err(String::new());
    }
    if check {
        println!("{}", "✓ all files are formatted".green());
    }
    Ok(())
}

/// Resolve the formatter config for `path` from its owning project's
/// `[fmt]` table, falling back to the documented defaults.
fn config_for(path: &Path) -> FmtConfig {
    let model = axle_project::discover(path);
    FmtConfig::from_overrides(&FmtOverrides {
        max_line_width: model.fmt.max_line_width,
        indent_width: model.fmt.indent_width,
        use_tabs: model.fmt.use_tabs,
        brace_on_same_line: model.fmt.brace_on_same_line,
        trailing_comma: model.fmt.trailing_comma,
        max_blank_lines: model.fmt.max_blank_lines,
        single_line_if_max_width: model.fmt.single_line_if_max_width,
        ..FmtOverrides::default()
    })
}

/// Expand the requested paths into a flat list of `.axle` files: a
/// directory is walked recursively; an empty request means the current
/// directory.
fn collect_targets(files: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    if files.is_empty() {
        walk_dir(Path::new("."), &mut out);
        return Ok(out);
    }
    for f in files {
        if f.is_dir() {
            walk_dir(f, &mut out);
        } else if f.exists() {
            out.push(f.clone());
        } else {
            return Err(format!("no such file or directory: {}", f.display()));
        }
    }
    Ok(out)
}

/// Recursively collect `.axle` files under `dir`, skipping build / VCS
/// directories.
fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if is_skipped_dir(&path) {
                continue;
            }
            walk_dir(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some(AXLE_EXT) {
            out.push(path);
        }
    }
}

/// Whether a directory should be excluded from the recursive walk (build
/// output and version-control metadata).
fn is_skipped_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some("target") | Some(".git") | Some("node_modules")
    )
}

/// Render formatter (lex / parse) errors through the shared ariadne path.
fn report_errors(path: &Path, source: &str, errs: &[FmtError]) {
    let display = path.to_string_lossy();
    let mut lex = Vec::new();
    let mut parse = Vec::new();
    for e in errs {
        match e {
            FmtError::Lex(l) => lex.push(l.clone()),
            FmtError::Parse(p) => parse.push(p.clone()),
        }
    }
    if !lex.is_empty() {
        errors::print_lex_errors(&display, source, &lex);
    }
    if !parse.is_empty() {
        errors::print_parse_errors(&display, source, &parse);
    }
}
