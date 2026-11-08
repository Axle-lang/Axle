//! `axle fmt` — format `.axle` sources in place, or report what would
//! change.
//!
//! For each target file the formatter's [`FmtConfig`] is resolved from the
//! project that owns the file (its `axle.toml` `[fmt]` table, defaults
//! otherwise), the source is run through [`axle_fmt::format_source`], and
//! the result is either written back (default), listed (`--check`), shown
//! as a coloured line diff (`--diff`), or reported as JSON (`--json`).
//! The three reporting modes never write; a file that fails to lex /
//! parse is reported and never rewritten in any mode.

use std::fs;
use std::path::{Path, PathBuf};

use colored::*;

use axle_cli::errors;
use axle_fmt::{config_for_project, line_diff, render_plain, DiffLineKind, FmtConfig, FmtError};
use axle_project::layout::AXLE_EXT;

/// Schema of the `--json` report; bumped when its shape changes, so an
/// external consumer can gate.
const REPORT_SCHEMA_VERSION: u32 = 1;

/// What the command does with a file that would change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FmtMode {
    /// Write the formatted text back.
    Write,
    /// List the files that would change (`--check`).
    Check,
    /// Print the change as a coloured diff (`--diff`).
    Diff,
    /// Print a JSON report (`--json`), with each file's line diff when
    /// `--diff` was named too.
    Json(ReportDiff),
}

/// Whether a `--json` entry carries the file's line diff (`--json --diff`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportDiff {
    /// Each entry that would change includes its plain-text diff.
    Included,
    /// Entries carry the status alone.
    Omitted,
}

/// The reporting flags of `axle fmt`, as the command line gave them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FmtFlags {
    pub(crate) check: bool,
    pub(crate) diff: bool,
    pub(crate) json: bool,
}

impl FmtMode {
    /// The mode the flags ask for. `--json` changes the report shape and
    /// therefore wins, `--diff` shows more than `--check`, and a run with
    /// none of them writes. `--diff` beside `--json` adds the diff to each
    /// entry instead of switching the report.
    pub(crate) fn of_flags(flags: FmtFlags) -> Self {
        if flags.json {
            FmtMode::Json(if flags.diff {
                ReportDiff::Included
            } else {
                ReportDiff::Omitted
            })
        } else if flags.diff {
            FmtMode::Diff
        } else if flags.check {
            FmtMode::Check
        } else {
            FmtMode::Write
        }
    }
}

/// Run the formatter over `files` (or the current directory when empty).
pub(crate) fn fmt_command(files: Vec<PathBuf>, mode: FmtMode) -> Result<(), String> {
    let targets = collect_targets(&files)?;
    if targets.is_empty() {
        // A JSON consumer reads stdout as a report, so an empty run is an empty one.
        if matches!(mode, FmtMode::Json(_)) {
            return print_json(&[]);
        }
        println!("{}", "no .axle files found".yellow());
        return Ok(());
    }

    let mut changed: Vec<PathBuf> = Vec::new();
    let mut report: Vec<FmtFileReport> = Vec::new();
    let mut had_error = false;
    let report_diff = if mode == FmtMode::Json(ReportDiff::Included) {
        ReportDiff::Included
    } else {
        ReportDiff::Omitted
    };

    for path in targets {
        let source = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "{}",
                    format!("error: cannot read {}: {}", path.display(), e).red()
                );
                had_error = true;
                report.push(FmtFileReport::error(&path));
                continue;
            }
        };
        // A manifest this file cannot be formatted under fails this file, not the run:
        // the files before it are already written and the report still has to print.
        let cfg = match config_for(&path) {
            Ok(cfg) => cfg,
            Err(message) => {
                eprintln!("{}", format!("error: {}: {message}", path.display()).red());
                had_error = true;
                report.push(FmtFileReport::error(&path));
                continue;
            }
        };
        match axle_fmt::format_source(&source, &cfg) {
            Ok(formatted) if formatted == source => {
                report.push(FmtFileReport::formatted(&path));
            }
            Ok(formatted) => {
                match mode {
                    FmtMode::Write => {
                        if let Err(e) = fs::write(&path, &formatted) {
                            eprintln!(
                                "{}",
                                format!("error: cannot write {}: {}", path.display(), e).red()
                            );
                            had_error = true;
                        } else {
                            println!("{}", format!("formatted {}", path.display()).green());
                        }
                    }
                    FmtMode::Diff => {
                        changed.push(path.clone());
                        print_diff(&path, &source, &formatted);
                    }
                    FmtMode::Check => changed.push(path.clone()),
                    FmtMode::Json(_) => {}
                }
                report.push(FmtFileReport::would_reformat(
                    &path,
                    report_diff,
                    &source,
                    &formatted,
                ));
            }
            Err(errs) => {
                report_errors(&path, &source, &errs);
                had_error = true;
                report.push(FmtFileReport::error(&path));
            }
        }
    }

    if matches!(mode, FmtMode::Json(_)) {
        print_json(&report)?;
        return finish_json(&report, had_error);
    }
    finish(mode, changed, had_error)
}

/// Render the outcome for the writing / listing / diff modes: the
/// would-change set under `--check` and `--diff` (failing if non-empty),
/// and any parse / IO failure as a non-zero exit.
fn finish(mode: FmtMode, changed: Vec<PathBuf>, had_error: bool) -> Result<(), String> {
    if matches!(mode, FmtMode::Check | FmtMode::Diff) && !changed.is_empty() {
        eprintln!("{}", "the following files are not formatted:".yellow());
        for p in &changed {
            eprintln!("  {}", p.display());
        }
        return Err(String::new());
    }
    if had_error {
        return Err(String::new());
    }
    if mode == FmtMode::Check {
        println!("{}", "✓ all files are formatted".green());
    }
    Ok(())
}

/// The `--json` outcome: non-zero while any file would change or failed,
/// so CI and editors can gate on the exit code alone.
fn finish_json(report: &[FmtFileReport], had_error: bool) -> Result<(), String> {
    let unformatted = report.iter().any(|f| f.status != FileStatus::Formatted);
    if unformatted || had_error {
        return Err(String::new());
    }
    Ok(())
}

/// What happened to one file in a `--json` report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum FileStatus {
    /// Already in the canonical layout.
    Formatted,
    /// The formatter would change it.
    WouldReformat,
    /// It could not be read, or does not lex / parse.
    Error,
}

/// One file's entry in the `--json` report.
#[derive(serde::Serialize)]
struct FmtFileReport {
    path: String,
    /// What happened to the file.
    status: FileStatus,
    /// The line diff, only under `--json --diff`.
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<String>,
}

impl FmtFileReport {
    fn formatted(path: &Path) -> Self {
        FmtFileReport {
            path: path.display().to_string(),
            status: FileStatus::Formatted,
            diff: None,
        }
    }

    fn would_reformat(path: &Path, with_diff: ReportDiff, before: &str, after: &str) -> Self {
        let diff =
            (with_diff == ReportDiff::Included).then(|| render_plain(&line_diff(before, after)));
        FmtFileReport {
            path: path.display().to_string(),
            status: FileStatus::WouldReformat,
            diff,
        }
    }

    fn error(path: &Path) -> Self {
        FmtFileReport {
            path: path.display().to_string(),
            status: FileStatus::Error,
            diff: None,
        }
    }
}

/// The report the `--json` mode prints: the one stable-consumer output of
/// the command, shaped like `axle bench`'s (`schema_version` first).
#[derive(serde::Serialize)]
struct FmtReport<'a> {
    schema_version: u32,
    files: &'a [FmtFileReport],
}

/// Print the JSON report.
fn print_json(report: &[FmtFileReport]) -> Result<(), String> {
    let out = FmtReport {
        schema_version: REPORT_SCHEMA_VERSION,
        files: report,
    };
    let rendered =
        serde_json::to_string_pretty(&out).map_err(|e| format!("cannot render the report: {e}"))?;
    println!("{rendered}");
    Ok(())
}

/// Print a file's would-be change as a coloured line diff.
fn print_diff(path: &Path, before: &str, after: &str) {
    println!("{}", format!("--- {}", path.display()).bold());
    for l in line_diff(before, after) {
        match l.kind {
            DiffLineKind::Keep => println!(" {}", l.text),
            DiffLineKind::Added => println!("{}", format!("+{}", l.text).green()),
            DiffLineKind::Removed => println!("{}", format!("-{}", l.text).red()),
        }
    }
}

/// Resolve the formatter config for `path` from its owning project — the
/// one conversion every driver shares, so two drivers cannot disagree
/// about what "formatted" means. An unknown `[fmt]` spelling surfaces
/// here as the manifest error it is.
fn config_for(path: &Path) -> Result<FmtConfig, String> {
    config_for_project(&axle_project::discover(path))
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
