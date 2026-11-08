//! `axle fmt --json` prints a report whatever the run found.
//!
//! The report is the one output an editor or a CI step parses, so a run with no
//! files, or one whose manifest cannot be read, must still end in JSON on stdout
//! and not in prose or an early return that skips the files already handled.

use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use crate::support::workspace_root;

fn scratch(tag: &str) -> PathBuf {
    let dir = workspace_root()
        .join("target")
        .join(format!("it_fmt_json_{tag}_{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

fn fmt_json(dir: &PathBuf) -> (bool, serde_json::Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_axle"))
        .args(["fmt", "--json"])
        .current_dir(dir)
        .output()
        .expect("run axle fmt");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let report = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is the JSON report: {e}\n{stdout}"));
    (out.status.success(), report)
}

#[test]
fn test_fmt_json_of_a_directory_without_sources_is_an_empty_report() {
    let dir = scratch("empty");
    let (ok, report) = fmt_json(&dir);
    assert!(ok, "nothing to format is not a failure");
    assert_eq!(report["files"].as_array().map(Vec::len), Some(0));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_fmt_json_reports_a_manifest_it_cannot_read_as_that_files_error() {
    let dir = scratch("bad_manifest");
    fs::write(
        dir.join("axle.toml"),
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[fmt]\nuse_sort = \"sideways\"\n",
    )
    .expect("manifest");
    fs::create_dir_all(dir.join("src")).expect("src");
    fs::write(
        dir.join("src").join("main.axle"),
        "fn main() : i32 { return 0; }\n",
    )
    .expect("source");
    let (ok, report) = fmt_json(&dir);
    assert!(!ok, "a file that could not be formatted fails the run");
    assert_eq!(report["files"][0]["status"], "error");
    let _ = fs::remove_dir_all(&dir);
}
