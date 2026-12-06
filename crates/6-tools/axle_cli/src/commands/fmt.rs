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
use axle_fmt::{
    config_for_file, format_checked, line_diff, render_plain, DiffLineKind, FmtConfig, FmtError,
    FormatBudget, Outcome, Refusal,
};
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
        match format_checked(&source, &cfg, &FormatBudget::default()) {
            Outcome::Unchanged => {
                report.push(FmtFileReport::formatted(&path));
            }
            Outcome::Changed(done) => {
                let formatted = done.text;
                match mode {
                    FmtMode::Write => {
                        if let Err(message) = write_verified(&path, &formatted, &cfg) {
                            eprintln!("{}", format!("error: {message}").red());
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
            Outcome::Refused(Refusal::Source(errs)) => {
                report_errors(&path, &source, &errs);
                had_error = true;
                report.push(FmtFileReport::error(&path));
            }
            Outcome::Refused(refusal) => {
                // The file stays as it was: a formatter that cannot prove it kept the
                // program must say so rather than hand back a different one.
                eprintln!(
                    "{}",
                    format!("error: {}: not formatted, {refusal}", path.display()).red()
                );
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

/// What is appended to a file's name while its formatted text is staged
/// beside it.
const STAGING_SUFFIX: &str = ".axle-fmt.tmp";

/// Replace `path` by `formatted`, only when the formatter's own output is
/// itself a program, and without a moment in which the file is half written.
///
/// The text is lexed and parsed again before anything is touched: a rewrite the
/// parser cannot read back is a formatter defect, and the user's file must not
/// be what pays for it. The write goes to a sibling and is renamed over the
/// original, so an interrupted run leaves the old file or the new one, never a
/// truncated one.
fn write_verified(path: &Path, formatted: &str, cfg: &FmtConfig) -> Result<(), String> {
    if axle_fmt::format_source(formatted, cfg).is_err() {
        return Err(format!(
            "refusing to rewrite {}: the formatted text does not parse back, so the file is left as it was",
            path.display()
        ));
    }
    let cannot_write = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    // A symlink is replaced by the rename, so the staging file sits beside the
    // file the link names and the link survives.
    let target = fs::canonicalize(path).map_err(cannot_write)?;
    let mut staging_name = target.file_name().unwrap_or_default().to_os_string();
    staging_name.push(STAGING_SUFFIX);
    let staging = target.with_file_name(staging_name);

    fs::write(&staging, formatted).map_err(cannot_write)?;
    let swapped = fs::metadata(&target)
        .and_then(|original| fs::set_permissions(&staging, original.permissions()))
        .and_then(|()| fs::rename(&staging, &target));
    if let Err(e) = swapped {
        let _ = fs::remove_file(&staging);
        return Err(cannot_write(e));
    }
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
/// one door every driver shares, so two drivers cannot disagree about what
/// "formatted" means. A malformed manifest or an out-of-range `[fmt]` value
/// is refused here; it never falls back to the defaults.
fn config_for(path: &Path) -> Result<FmtConfig, String> {
    config_for_file(path).map_err(|e| e.to_string())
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
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // A symbolic link is never followed: a link back into the tree would
        // make the walk endless, and its target is formatted where it lives.
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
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

#[cfg(test)]
mod tests {
    use std::process;

    use super::*;

    fn scratch_file(tag: &str, contents: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_fmt_cmd_{tag}_{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        let file = dir.join("a.axle");
        fs::write(&file, contents).expect("scratch file");
        file
    }

    #[cfg(unix)]
    #[test]
    fn test_write_verified_through_a_symlink_rewrites_the_target_and_keeps_the_link() {
        let file = scratch_file(
            "symlink",
            "fn main() : i32 { return 0; }
",
        );
        let link = file.with_file_name("link.axle");
        std::os::unix::fs::symlink(&file, &link).expect("symlink");
        let formatted = "fn main() : i32 {
    return 1;
}
";

        write_verified(&link, formatted, &FmtConfig::default()).expect("a valid rewrite");

        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_to_string(&file).unwrap(), formatted);
    }

    #[test]
    fn test_write_verified_replaces_the_file_and_leaves_no_staging_file() {
        let file = scratch_file("replaces", "fn main() : i32 { return 0; }\n");
        let formatted = "fn main() : i32 {\n    return 1;\n}\n";

        write_verified(&file, formatted, &FmtConfig::default()).expect("a valid rewrite");

        assert_eq!(fs::read_to_string(&file).unwrap(), formatted);
        let staged: Vec<_> = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(STAGING_SUFFIX))
            .collect();
        assert!(staged.is_empty(), "the staging file is renamed away");
    }

    /// A project whose `[fmt]` table misspells a key, with an unformatted source in it.
    fn project_with_misspelt_fmt_key(tag: &str, source: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_fmt_cmd_{tag}_{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("scratch project");
        fs::write(
            dir.join("axle.toml"),
            "[package]
name = \"p\"
version = \"0.1.0\"

[fmt]
max_line_wdith = 80
",
        )
        .expect("manifest");
        let file = dir.join("src").join("main.axle");
        fs::write(&file, source).expect("source");
        file
    }

    #[test]
    fn test_config_for_refuses_a_misspelt_fmt_key_instead_of_using_defaults() {
        let file = project_with_misspelt_fmt_key(
            "config",
            "fn   main( ) : i32 { return 0; }
",
        );

        let refusal = config_for(&file).expect_err("a malformed [fmt] table is refused");

        assert!(refusal.contains("max_line_wdith"), "{refusal}");
    }

    #[test]
    fn test_fmt_command_leaves_the_file_alone_under_a_malformed_manifest() {
        let original = "fn   main( ) : i32 { return 0; }
";
        let file = project_with_misspelt_fmt_key("untouched", original);

        let outcome = fmt_command(vec![file.clone()], FmtMode::Write);

        assert!(outcome.is_err(), "the run fails");
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }

    #[test]
    fn test_write_verified_refuses_text_that_does_not_parse_back() {
        let original = "fn main() : i32 { return 0; }\n";
        let file = scratch_file("refuses", original);

        let refusal = write_verified(&file, "fn main( {", &FmtConfig::default())
            .expect_err("unparseable output is refused");

        assert!(refusal.contains("does not parse back"), "{refusal}");
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }
}
