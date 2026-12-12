//! Unit tests of the `linker` module.

use super::driver::{
    create_lld_alias, find_on_path, LD_LLD_CANDIDATES, LD_LLD_UNVERSIONED, UNIX_DRIVERS,
};
use super::*;

#[test]
fn unversioned_ld_lld_is_recognised_by_filename() {
    // The aliasing decision is `file_name() == "ld.lld"`.
    let p = PathBuf::from("/usr/local/bin/ld.lld");
    assert_eq!(
        p.file_name().and_then(|n| n.to_str()),
        Some(LD_LLD_UNVERSIONED)
    );

    let p = PathBuf::from("/usr/bin/ld.lld-18");
    assert_ne!(
        p.file_name().and_then(|n| n.to_str()),
        Some(LD_LLD_UNVERSIONED)
    );
}

/// A candidate on no `$PATH` entry resolves to `None`, the branch behind
/// `cc_driver_not_found` / `ld_lld_not_found`.
#[test]
fn find_on_path_returns_none_for_absent_candidate() {
    let found = find_on_path(&["axle_definitely_not_a_real_binary_xyz_42"]);
    assert!(
        found.is_none(),
        "an absent candidate must resolve to None, got {found:?}"
    );
}

use std::collections::HashSet;
use std::env;
use std::process;

use crate::system_libs::SystemLibSource;

/// The prefix every versioned lld candidate shares before its number.
const VERSIONED_LLD_PREFIX: &str = "ld.lld-";

/// A system library an in-process link report can name as missing.
const MISSING_SYSTEM_LIB: &str = "kernel32.lib";

/// An LLD report that names no system library.
const UNDEFINED_SYMBOL_REPORT: &str = "lld-link: error: undefined symbol: frobnicate\n";

fn temp_file(tag: &str) -> PathBuf {
    let path = env::temp_dir().join(format!("axle_linker_{}_{}", process::id(), tag));
    fs::write(&path, b"x").expect("write the probe file");
    path
}

fn linker_search_libs() -> SystemLibs {
    SystemLibs {
        source: SystemLibSource::Linker,
        dirs: Vec::new(),
    }
}

fn emit_message(err: LinkError) -> String {
    let LinkError::Failed { message } = err else {
        panic!("expected an emit error");
    };
    message
}

#[test]
fn test_link_config_default_names_no_library_and_no_path() {
    let config = LinkConfig::default();

    assert!(config.libs.is_empty());
    assert!(config.paths.is_empty());
}

#[test]
fn test_link_config_clone_keeps_both_lists_and_their_order() {
    let config = LinkConfig {
        libs: vec!["SDL2".to_string(), "GL".to_string()],
        paths: vec!["/opt/sdl".to_string()],
    };

    let copy = config.clone();

    assert_eq!(copy.libs, config.libs);
    assert_eq!(copy.paths, config.paths);
}

#[test]
fn test_unix_drivers_are_tried_in_the_documented_order() {
    assert_eq!(UNIX_DRIVERS, ["cc", "gcc", "clang"]);
}

#[test]
fn test_lld_candidates_start_with_the_unversioned_name() {
    assert_eq!(LD_LLD_CANDIDATES.first(), Some(&LD_LLD_UNVERSIONED));
}

/// Newest first: an install holding several versions links with the latest.
#[test]
fn test_lld_versioned_candidates_descend_strictly() {
    let versions: Vec<u32> = LD_LLD_CANDIDATES
        .iter()
        .skip(1)
        .map(|name| {
            name.strip_prefix(VERSIONED_LLD_PREFIX)
                .expect("every candidate after the first is versioned")
                .parse::<u32>()
                .expect("the suffix is a number")
        })
        .collect();

    assert!(
        versions.windows(2).all(|pair| pair[0] > pair[1]),
        "got {versions:?}"
    );
}

#[test]
fn test_lld_candidates_are_distinct() {
    let distinct: HashSet<&&str> = LD_LLD_CANDIDATES.iter().collect();

    assert_eq!(distinct.len(), LD_LLD_CANDIDATES.len());
}

#[test]
fn test_find_on_path_returns_a_file_candidate_that_exists() {
    let present = temp_file("present");
    let candidate = present.to_str().expect("a UTF-8 temp path");

    let found = find_on_path(&[candidate]);

    let _ = fs::remove_file(&present);
    assert_eq!(found, Some(present));
}

/// The candidate list is the preference order: the first name that
/// resolves wins, even when a later one would resolve too.
#[test]
fn test_find_on_path_prefers_the_earlier_candidate() {
    let first = temp_file("first");
    let second = temp_file("second");
    let first_name = first.to_str().expect("a UTF-8 temp path");
    let second_name = second.to_str().expect("a UTF-8 temp path");

    let found = find_on_path(&[first_name, second_name]);

    let _ = fs::remove_file(&first);
    let _ = fs::remove_file(&second);
    assert_eq!(found, Some(first));
}

#[test]
fn test_find_on_path_skips_an_absent_candidate_for_a_later_present_one() {
    let present = temp_file("later");
    let absent = env::temp_dir().join(format!("axle_linker_absent_{}", process::id()));
    let absent_name = absent.to_str().expect("a UTF-8 temp path");
    let present_name = present.to_str().expect("a UTF-8 temp path");

    let found = find_on_path(&[absent_name, present_name]);

    let _ = fs::remove_file(&present);
    assert_eq!(found, Some(present));
}

/// A directory named like a driver is not a driver.
#[test]
fn test_find_on_path_refuses_a_directory() {
    let directory = env::temp_dir();
    let candidate = directory.to_str().expect("a UTF-8 temp path");

    assert_eq!(find_on_path(&[candidate]), None);
}

#[test]
fn test_find_on_path_with_no_candidate_finds_nothing() {
    assert_eq!(find_on_path(&[]), None);
}

#[test]
fn test_clear_partial_output_removes_the_image() {
    let image = temp_file("partial_image");

    clear_partial_output(&image);

    assert!(!image.exists(), "a half-written image must not survive");
}

#[test]
fn test_failed_link_unusable_state_gets_the_rerun_refusal_and_clears_output() {
    let image = temp_file("unusable_image");
    let host = HostPaths::default();

    let err = failed_link(
        &image,
        LldRefusal::Unusable("poisoned".to_string()),
        &linker_search_libs(),
        &host,
    );

    assert_eq!(emit_message(err), msg::lld_unusable("poisoned"));
    assert!(!image.exists());
}

#[test]
fn test_failed_link_ordinary_refusal_keeps_the_linker_report_and_clears_output() {
    let image = temp_file("refused_image");
    let host = HostPaths::default();

    let err = failed_link(
        &image,
        LldRefusal::LinkFailed(UNDEFINED_SYMBOL_REPORT.to_string()),
        &linker_search_libs(),
        &host,
    );

    assert_eq!(
        emit_message(err),
        msg::lld_link_failed(UNDEFINED_SYMBOL_REPORT)
    );
    assert!(!image.exists());
}

/// A missing system library is a missing toolchain, not a defect in the
/// program, so it must not be reported as a bare linker failure.
#[test]
fn test_failed_link_missing_system_library_is_the_toolchain_refusal() {
    let image = temp_file("toolchain_image");
    let host = HostPaths::default();
    let report = format!(
        "lld-link: error: could not open '{MISSING_SYSTEM_LIB}': no such file or directory"
    );

    let err = failed_link(
        &image,
        LldRefusal::LinkFailed(report),
        &linker_search_libs(),
        &host,
    );

    let LinkError::SystemLibsNotFound { missing, .. } = err else {
        panic!("expected the missing-toolchain refusal");
    };
    assert!(missing.contains(MISSING_SYSTEM_LIB), "got {missing}");
    assert!(!image.exists());
}

#[cfg(unix)]
#[test]
fn test_create_lld_alias_links_to_the_versioned_binary() {
    let versioned = temp_file("lld_versioned");
    let alias = env::temp_dir().join(format!("axle_linker_alias_{}", process::id()));
    let _ = fs::remove_file(&alias);

    let made = create_lld_alias(&versioned, &alias);

    let resolved = fs::read_link(&alias);
    let _ = fs::remove_file(&alias);
    let _ = fs::remove_file(&versioned);
    made.expect("a symlink can be made in the temp dir");
    assert_eq!(resolved.expect("the alias is a symlink"), versioned);
}

#[cfg(not(unix))]
#[test]
fn test_create_lld_alias_is_refused_on_a_host_without_symlinks() {
    use std::io::ErrorKind;

    let versioned = Path::new("ld.lld-18");
    let alias = Path::new("ld.lld");

    let refusal = create_lld_alias(versioned, alias).expect_err("no symlink on this host");

    assert_eq!(refusal.kind(), ErrorKind::Unsupported);
}
