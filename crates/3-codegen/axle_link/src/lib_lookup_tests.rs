//! Unit tests of the `lib_lookup` module.

use std::{fs, process};

/// A directory holds the set only when it holds every archive: a partial
/// tree (every checkout, the moment an archive is added) must not answer
/// for the ones it has and let the missing one come from elsewhere.
///
/// Driven off [`ARCHIVES`], so a new archive is covered when declared.
#[test]
fn a_directory_holds_the_set_only_when_it_holds_every_archive() {
    let dir = env::temp_dir().join(format!("axle_libset_{}", process::id()));
    let _ = fs::create_dir_all(&dir);
    let linux = Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    };
    for (stem, _) in ARCHIVES {
        let _ = fs::remove_file(dir.join(lib_file_name(&linux, stem)));
    }

    // Every archive but the last: a partial tree, and not the set.
    let (last, rest) = ARCHIVES.split_last().expect("the set is never empty");
    for (stem, _) in rest {
        fs::write(dir.join(lib_file_name(&linux, stem)), b"!<arch>\n").expect("write");
        assert!(
            !holds_whole_set(&linux, &dir),
            "a directory missing {} answered as the whole set",
            last.0
        );
    }

    fs::write(dir.join(lib_file_name(&linux, last.0)), b"!<arch>\n").expect("write");
    assert!(
        holds_whole_set(&linux, &dir),
        "every archive beside each other is the set"
    );

    // And the Windows names are a different set in the same directory:
    // the suffix comes from the target, so a cross-compile does not
    // satisfy itself with the host's archives.
    let windows = Target {
        os: Platform::Windows,
        arch: Arch::X86_64,
    };
    assert!(!holds_whole_set(&windows, &dir));

    let _ = fs::remove_dir_all(&dir);
}

/// A full-path override names one archive on purpose, so the set rule
/// stands down rather than ignoring it.
#[test]
fn a_full_path_override_disables_the_set_rule() {
    let linux = Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    };
    unsafe {
        env::set_var(libraries::TLS_PATH_ENV, "/nonexistent/libaxle_tls.a");
    }
    let answered = whole_set_in_one_directory(&linux);
    unsafe {
        env::remove_var(libraries::TLS_PATH_ENV);
    }
    assert!(answered.is_none(), "an override is deliberate");
}

use axle_common::target::{Arch, Platform};

use super::*;

/// A full-path override wins over an archive of the same name beside the
/// executable. The stub is written into the test binary's parent — the
/// `cargo test` layout the relocatable search reads — so the shadowing
/// archive exists whatever else the tree holds.
#[test]
fn test_find_axle_lib_full_path_override_wins_over_the_exe_adjacent_archive() {
    let linux = Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    };
    let stem = "axle_override_precedence_stub";
    let exe = env::current_exe().expect("the test binary has a path");
    let beside = exe
        .parent()
        .and_then(Path::parent)
        .expect("a test binary sits two levels deep")
        .join(lib_file_name(&linux, stem));
    fs::write(&beside, b"!<arch>\n").expect("write the shadowing stub");
    let chosen = env::temp_dir().join(format!("axle_override_{}.a", process::id()));
    fs::write(&chosen, b"!<arch>\n").expect("write the override");
    unsafe {
        env::set_var(libraries::REACTOR_PATH_ENV, &chosen);
    }

    let found = find_axle_lib(&linux, stem, libraries::REACTOR_PATH_ENV);

    unsafe {
        env::remove_var(libraries::REACTOR_PATH_ENV);
    }
    let _ = fs::remove_file(&beside);
    let _ = fs::remove_file(&chosen);
    assert_eq!(
        found.expect("both candidates exist"),
        chosen.display().to_string()
    );
}

/// `find_axle_lib` must pick the library suffix from the
/// **target**, not the host, so cross-compile finds the right
/// library. Exercise both Windows (`.lib`) and Unix
/// (`libaxle_stdlib.a`) suffix selection.
#[test]
fn find_axle_lib_suffix_follows_target_not_host() {
    // SAFETY: `std::env::set_var` is `unsafe` in Rust 2024; we
    // isolate the mutation to this test and restore afterwards.
    #[allow(unused_unsafe)]
    unsafe {
        env::remove_var(libraries::STDLIB_PATH_ENV);
    }

    // Force AXLE_LIB_DIR to a directory that doesn't contain
    // our stub so the lookup fails and the error message names
    // the target-shaped lib_name.
    let lib_dir = env::temp_dir().display().to_string();
    unsafe {
        env::set_var(libraries::LIB_DIR_ENV, &lib_dir);
    }

    let windows = Target {
        os: Platform::Windows,
        arch: Arch::X86_64,
    };
    let linux = Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    };

    // A stem no real staticlib uses: the `<exe_dir>/..` lookup would
    // otherwise find the genuine `axle_stdlib.lib` in `target/{profile}/`
    // and the failure branch would never run.
    let stem = "nonexistent_axle_stub_lib";

    let win_err = find_axle_lib(&windows, stem, libraries::STDLIB_PATH_ENV)
        .expect_err("should fail for nonexistent stub");
    let linux_err = find_axle_lib(&linux, stem, libraries::STDLIB_PATH_ENV)
        .expect_err("should fail for nonexistent stub");

    let win_msg = format!("{}", win_err);
    let linux_msg = format!("{}", linux_err);
    assert!(
        win_msg.contains("nonexistent_axle_stub_lib.lib"),
        "windows target should look for `.lib`, got {}",
        win_msg
    );
    assert!(
        linux_msg.contains("libnonexistent_axle_stub_lib.a"),
        "unix target should look for `lib{{stem}}.a`, got {}",
        linux_msg
    );

    unsafe {
        env::remove_var(libraries::LIB_DIR_ENV);
    }
}

use std::collections::HashSet;
use std::ffi::OsStr;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Content of every stub archive: only the existence of the file matters to
/// the search.
const STUB_CONTENT: &[u8] = b"!<arch>\n";

/// A full-path override variable no test ever sets, so a lookup that names
/// it reads "unset" whatever the developer's shell exports.
const UNSET_OVERRIDE_VAR: &str = "AXLE_TEST_LOOKUP_UNSET_OVERRIDE";

/// A full-path override variable the override tests point at a missing file.
const MISSING_OVERRIDE_VAR: &str = "AXLE_TEST_LOOKUP_MISSING_OVERRIDE";

/// How many places an exhausted search reports: the override, the four
/// relocatable layouts around the executable, and `AXLE_LIB_DIR`.
const SEARCH_STEPS: usize = 6;

/// Serialises the tests below that read or write the process environment or
/// the directories around the test binary.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn env_guard() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set_env(key: &str, value: impl AsRef<OsStr>) {
    // SAFETY: every test of this module that writes the environment holds
    // `ENV_LOCK` while it does.
    unsafe {
        env::set_var(key, value);
    }
}

fn clear_env(key: &str) {
    // SAFETY: as in `set_env`, the writer holds `ENV_LOCK`.
    unsafe {
        env::remove_var(key);
    }
}

fn clear_overrides() {
    for (_, over) in ARCHIVES {
        clear_env(over);
    }
}

fn linux() -> Target {
    Target {
        os: Platform::Linux,
        arch: Arch::X86_64,
    }
}

fn exe_dir() -> PathBuf {
    env::current_exe()
        .expect("the test binary has a path")
        .parent()
        .expect("a test binary sits in a directory")
        .to_path_buf()
}

fn exe_parent() -> PathBuf {
    exe_dir()
        .parent()
        .expect("a test binary sits two levels deep")
        .to_path_buf()
}

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!("axle_lib_lookup_{}_{}", process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create the scratch directory");
    dir
}

fn write_full_set(dir: &Path, target: &Target) {
    for (stem, _) in ARCHIVES {
        fs::write(dir.join(lib_file_name(target, stem)), STUB_CONTENT).expect("write archive");
    }
}

/// An archive stub that removes itself, and the directories it had to
/// create, when dropped.
struct StubArchive {
    file: PathBuf,
    created_dirs: Vec<PathBuf>,
}

impl StubArchive {
    fn at(file: &Path) -> Self {
        let mut created_dirs = Vec::new();
        let mut ancestor = file.parent().map(Path::to_path_buf);
        while let Some(dir) = ancestor {
            if dir.exists() {
                break;
            }
            ancestor = dir.parent().map(Path::to_path_buf);
            created_dirs.push(dir);
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("create the stub's directory");
        }
        fs::write(file, STUB_CONTENT).expect("write the stub");
        Self {
            file: file.to_path_buf(),
            created_dirs,
        }
    }
}

impl Drop for StubArchive {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
        for dir in &self.created_dirs {
            let _ = fs::remove_dir(dir);
        }
    }
}

#[test]
fn test_lib_file_name_windows_target_gets_the_lib_suffix() {
    let windows = Target {
        os: Platform::Windows,
        arch: Arch::X86_64,
    };

    assert_eq!(
        lib_file_name(&windows, libraries::STDLIB_STEM),
        "axle_stdlib.lib"
    );
}

#[test]
fn test_lib_file_name_linux_target_gets_the_lib_prefix_and_a_suffix() {
    assert_eq!(
        lib_file_name(&linux(), libraries::STDLIB_STEM),
        "libaxle_stdlib.a"
    );
}

#[test]
fn test_lib_file_name_macos_target_follows_the_unix_shape() {
    let macos = Target {
        os: Platform::MacOs,
        arch: Arch::Aarch64,
    };

    assert_eq!(
        lib_file_name(&macos, libraries::RUNTIME_STEM),
        "libaxle_runtime.a"
    );
}

/// The order is the link line's: the reactor and TLS archives come after the
/// runtime, and each stem is paired with the override that names it.
#[test]
fn test_archives_pair_each_stem_with_its_override_in_link_order() {
    assert_eq!(
        ARCHIVES,
        [
            (libraries::STDLIB_STEM, libraries::STDLIB_PATH_ENV),
            (libraries::RUNTIME_STEM, libraries::RUNTIME_PATH_ENV),
            (libraries::TLS_STEM, libraries::TLS_PATH_ENV),
            (libraries::REACTOR_STEM, libraries::REACTOR_PATH_ENV),
        ]
    );
}

#[test]
fn test_archives_stems_and_overrides_are_pairwise_distinct() {
    let stems: HashSet<&str> = ARCHIVES.iter().map(|(stem, _)| *stem).collect();
    let overrides: HashSet<&str> = ARCHIVES.iter().map(|(_, over)| *over).collect();

    assert_eq!(stems.len(), ARCHIVE_COUNT);
    assert_eq!(overrides.len(), ARCHIVE_COUNT);
}

#[test]
fn test_search_directories_lead_with_the_four_relocatable_layouts() {
    let exe_dir = exe_dir();
    let exe_parent = exe_parent();
    let expected = [
        exe_dir.clone(),
        exe_dir.join("lib"),
        exe_parent.clone(),
        exe_parent.join("lib").join("axle"),
    ];

    let dirs = search_directories();

    let layouts: Vec<&PathBuf> = dirs
        .iter()
        .take(expected.len())
        .map(|directory| &directory.dir)
        .collect();
    assert_eq!(
        layouts.len(),
        expected.len(),
        "the four layouts are always present"
    );
    assert_eq!(layouts, expected.iter().collect::<Vec<_>>());
    assert!(dirs
        .iter()
        .take(expected.len())
        .all(|directory| directory.origin == DirectoryOrigin::Relocatable));
}

#[test]
fn test_search_directories_end_with_the_lib_dir_override_when_set() {
    let _env = env_guard();
    let chosen = env::temp_dir().join("axle_lib_dir_override_probe");
    set_env(libraries::LIB_DIR_ENV, &chosen);

    let dirs = search_directories();

    clear_env(libraries::LIB_DIR_ENV);
    assert_eq!(
        dirs.last(),
        Some(&SearchDirectory {
            dir: chosen,
            origin: DirectoryOrigin::LibDirOverride,
        })
    );
}

#[test]
fn test_search_directories_stop_at_the_layouts_when_no_lib_dir_is_set() {
    let _env = env_guard();
    clear_env(libraries::LIB_DIR_ENV);

    let dirs = search_directories();

    assert_eq!(
        dirs.len(),
        4,
        "only the relocatable layouts remain: {dirs:?}"
    );
}

#[test]
fn test_holds_whole_set_a_missing_directory_is_not_the_set() {
    let absent = env::temp_dir().join(format!("axle_lib_lookup_absent_{}", process::id()));

    assert!(!holds_whole_set(&linux(), &absent));
}

#[test]
fn test_whole_set_in_one_directory_answers_every_archive_in_link_order() {
    let _env = env_guard();
    clear_overrides();
    let target = linux();
    let dir = scratch_dir("whole_set_order");
    write_full_set(&dir, &target);
    set_env(libraries::LIB_DIR_ENV, &dir);

    let answered = whole_set_in_one_directory(&target);

    clear_env(libraries::LIB_DIR_ENV);
    let _ = fs::remove_dir_all(&dir);
    let set = answered.expect("a directory holding every archive answers as the set");
    for (path, (stem, _)) in set.iter().zip(ARCHIVES) {
        let file = Path::new(path).file_name().and_then(|name| name.to_str());
        assert_eq!(file, Some(lib_file_name(&target, stem).as_str()));
    }
    let parents: HashSet<Option<PathBuf>> = set
        .iter()
        .map(|path| Path::new(path).parent().map(Path::to_path_buf))
        .collect();
    assert_eq!(parents.len(), 1, "one build, one directory: {set:?}");
}

#[test]
fn test_whole_set_in_one_directory_never_answers_from_a_partial_directory() {
    let _env = env_guard();
    clear_overrides();
    let target = linux();
    let dir = scratch_dir("whole_set_partial");
    let (_, rest) = ARCHIVES.split_last().expect("the set is never empty");
    for (stem, _) in rest {
        fs::write(dir.join(lib_file_name(&target, stem)), STUB_CONTENT).expect("write archive");
    }
    set_env(libraries::LIB_DIR_ENV, &dir);

    let answered = whole_set_in_one_directory(&target);

    clear_env(libraries::LIB_DIR_ENV);
    let _ = fs::remove_dir_all(&dir);
    let from_partial = answered.is_some_and(|set| Path::new(&set[0]).starts_with(&dir));
    assert!(!from_partial, "a partial directory answered as the set");
}

#[test]
fn test_whole_set_in_one_directory_stands_down_for_every_archive_override() {
    let _env = env_guard();
    clear_overrides();
    let target = linux();

    for (stem, over) in ARCHIVES {
        set_env(over, "/nonexistent/override.a");
        let answered = whole_set_in_one_directory(&target);
        clear_env(over);
        assert!(
            answered.is_none(),
            "the override of {stem} was ignored by the set rule"
        );
    }
}

#[test]
fn test_locate_honours_every_override_in_archive_order() {
    let _env = env_guard();
    let dir = scratch_dir("all_overrides");
    let chosen: Vec<PathBuf> = ARCHIVES
        .iter()
        .map(|(stem, _)| {
            let path = dir.join(format!("custom_{stem}.a"));
            fs::write(&path, STUB_CONTENT).expect("write override");
            path
        })
        .collect();
    for ((_, over), path) in ARCHIVES.into_iter().zip(&chosen) {
        set_env(over, path);
    }
    let target = linux();

    let located = RuntimeArchives::locate(&target);

    clear_overrides();
    let _ = fs::remove_dir_all(&dir);
    let located = located.expect("every override names an existing file");
    let expected: Vec<String> = chosen
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    assert_eq!(located.paths.to_vec(), expected);
}

#[test]
fn test_find_axle_lib_names_the_override_it_found_missing() {
    let _env = env_guard();
    clear_env(libraries::LIB_DIR_ENV);
    let missing = env::temp_dir().join(format!("axle_missing_override_{}.a", process::id()));
    set_env(MISSING_OVERRIDE_VAR, &missing);

    let found = find_axle_lib(&linux(), "axle_lookup_absent_stub", MISSING_OVERRIDE_VAR);

    clear_env(MISSING_OVERRIDE_VAR);
    let err = found.expect_err("nothing holds the stub");
    let LinkError::RuntimeLibNotFound { searched, .. } = err else {
        panic!("expected the missing-library refusal");
    };
    let note = format!("{MISSING_OVERRIDE_VAR} env: {}", missing.display());
    assert!(searched.contains(&note), "got: {searched}");
}

#[test]
fn test_find_axle_lib_override_pointing_nowhere_falls_through_to_the_exe_layout() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_fallthrough_stub";
    let beside = exe_dir().join(lib_file_name(&target, stem));
    let _stub = StubArchive::at(&beside);
    set_env(MISSING_OVERRIDE_VAR, "/nonexistent/override.a");

    let found = find_axle_lib(&target, stem, MISSING_OVERRIDE_VAR);

    clear_env(MISSING_OVERRIDE_VAR);
    assert_eq!(
        found.expect("the exe layout holds the archive"),
        beside.display().to_string()
    );
}

#[test]
fn test_find_axle_lib_exhausted_search_carries_the_target_shaped_name() {
    let _env = env_guard();
    clear_env(libraries::LIB_DIR_ENV);

    let err = find_axle_lib(&linux(), "axle_lookup_absent_stub", UNSET_OVERRIDE_VAR)
        .expect_err("nothing holds the stub");

    let LinkError::RuntimeLibNotFound { lib_name, .. } = err else {
        panic!("expected the missing-library refusal");
    };
    assert_eq!(lib_name, "libaxle_lookup_absent_stub.a");
}

#[test]
fn test_find_axle_lib_exhausted_search_reports_every_step() {
    let _env = env_guard();
    clear_env(libraries::LIB_DIR_ENV);

    let err = find_axle_lib(&linux(), "axle_lookup_absent_stub", UNSET_OVERRIDE_VAR)
        .expect_err("nothing holds the stub");

    let LinkError::RuntimeLibNotFound { searched, .. } = err else {
        panic!("expected the missing-library refusal");
    };
    assert_eq!(searched.lines().count(), SEARCH_STEPS, "got: {searched}");
}

#[test]
fn test_find_axle_lib_exhausted_search_lists_the_steps_in_search_order() {
    let _env = env_guard();
    clear_env(libraries::LIB_DIR_ENV);
    let target = linux();
    let stem = "axle_lookup_absent_stub";
    let name = lib_file_name(&target, stem);

    let err = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR).expect_err("nothing holds it");

    let LinkError::RuntimeLibNotFound { searched, .. } = err else {
        panic!("expected the missing-library refusal");
    };
    let expected = [
        format!("{UNSET_OVERRIDE_VAR} env (unset)"),
        exe_dir().join(&name).display().to_string(),
        exe_dir().join("lib").join(&name).display().to_string(),
        exe_parent().join(&name).display().to_string(),
        exe_parent()
            .join("lib")
            .join("axle")
            .join(&name)
            .display()
            .to_string(),
        format!("{} env (unset)", libraries::LIB_DIR_ENV),
    ];
    let mut cursor = 0;
    for needle in &expected {
        let at = searched[cursor..]
            .find(needle.as_str())
            .unwrap_or_else(|| panic!("`{needle}` missing or out of order in:\n{searched}"));
        cursor += at + needle.len();
    }
}

#[test]
fn test_find_axle_lib_archive_beside_the_exe_is_found() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_beside_exe_stub";
    let beside = exe_dir().join(lib_file_name(&target, stem));
    let _stub = StubArchive::at(&beside);

    let found = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR);

    assert_eq!(
        found.expect("the archive sits beside the exe"),
        beside.display().to_string()
    );
}

#[test]
fn test_find_axle_lib_archive_in_the_exe_lib_directory_is_found() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_exe_lib_stub";
    let in_lib = exe_dir().join("lib").join(lib_file_name(&target, stem));
    let _stub = StubArchive::at(&in_lib);

    let found = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR);

    assert_eq!(
        found.expect("the archive sits in <exe_dir>/lib"),
        in_lib.display().to_string()
    );
}

#[test]
fn test_find_axle_lib_archive_in_the_prefix_layout_is_found() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_prefix_stub";
    let in_prefix = exe_parent()
        .join("lib")
        .join("axle")
        .join(lib_file_name(&target, stem));
    let _stub = StubArchive::at(&in_prefix);

    let found = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR);

    assert_eq!(
        found.expect("the archive sits in <prefix>/lib/axle"),
        in_prefix.display().to_string()
    );
}

#[test]
fn test_find_axle_lib_archive_beside_the_exe_beats_the_exe_lib_directory() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_precedence_stub";
    let name = lib_file_name(&target, stem);
    let beside = exe_dir().join(&name);
    let _beside_stub = StubArchive::at(&beside);
    let _lib_stub = StubArchive::at(&exe_dir().join("lib").join(&name));

    let found = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR);

    assert_eq!(
        found.expect("both layouts hold the archive"),
        beside.display().to_string()
    );
}

#[test]
fn test_find_axle_lib_archive_in_the_lib_dir_override_is_found() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_lib_dir_stub";
    let dir = scratch_dir("lib_dir_found");
    let held = dir.join(lib_file_name(&target, stem));
    fs::write(&held, STUB_CONTENT).expect("write archive");
    set_env(libraries::LIB_DIR_ENV, &dir);

    let found = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR);

    clear_env(libraries::LIB_DIR_ENV);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(
        found.expect("AXLE_LIB_DIR holds the archive"),
        held.display().to_string()
    );
}

#[test]
fn test_find_axle_lib_archive_beside_the_exe_beats_the_lib_dir_override() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_exe_over_dir_stub";
    let name = lib_file_name(&target, stem);
    let beside = exe_dir().join(&name);
    let _stub = StubArchive::at(&beside);
    let dir = scratch_dir("lib_dir_loses");
    fs::write(dir.join(&name), STUB_CONTENT).expect("write archive");
    set_env(libraries::LIB_DIR_ENV, &dir);

    let found = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR);

    clear_env(libraries::LIB_DIR_ENV);
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(
        found.expect("both places hold the archive"),
        beside.display().to_string()
    );
}

#[test]
fn test_find_axle_lib_names_the_lib_dir_path_it_found_empty() {
    let _env = env_guard();
    let target = linux();
    let stem = "axle_lookup_empty_dir_stub";
    let dir = scratch_dir("lib_dir_empty");
    set_env(libraries::LIB_DIR_ENV, &dir);

    let found = find_axle_lib(&target, stem, UNSET_OVERRIDE_VAR);

    clear_env(libraries::LIB_DIR_ENV);
    let _ = fs::remove_dir_all(&dir);
    let err = found.expect_err("the directory holds no archive");
    let LinkError::RuntimeLibNotFound { searched, .. } = err else {
        panic!("expected the missing-library refusal");
    };
    let note = format!(
        "{}: {}",
        libraries::LIB_DIR_ENV,
        dir.join(lib_file_name(&target, stem)).display()
    );
    assert!(searched.contains(&note), "got: {searched}");
}
