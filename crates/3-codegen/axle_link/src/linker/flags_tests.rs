//! Unit tests of the `flags` module.

use super::*;

/// A profile run keeps `.symtab` via `--strip-debug`; the release default
/// drops everything with `--strip-all`. Tested through the pure selector
/// so the branch needs no process-global env mutation.
#[test]
fn test_elf_strip_flag_profiling_keeps_symbols() {
    assert_eq!(SymbolRetention::Keep.elf_strip_flag(), LINKER_STRIP_DEBUG);
}

#[test]
fn test_elf_strip_flag_release_strips_all() {
    assert_eq!(SymbolRetention::Strip.elf_strip_flag(), LINKER_STRIP_ALL);
}

/// Every GNU-ld-shaped policy flag the cc driver forwards to `ld.lld`.
const ELF_FORWARDED_FLAGS: [&str; 9] = [
    LINKER_AS_NEEDED,
    LINKER_NOEXECSTACK,
    LINKER_EXCLUDE_LIBS_ALL,
    LINKER_STRIP_ALL,
    LINKER_STRIP_DEBUG,
    LINKER_GC_SECTIONS,
    LINKER_BUILD_ID_NONE,
    LINKER_ICF_SAFE,
    LINKER_LTO_O2,
];

/// Every MSVC-shaped flag `lld-link` reads.
const WINDOWS_FLAGS: [&str; 5] = [
    LINKER_SUBSYSTEM_CONSOLE,
    LINKER_DEFAULTLIB,
    LINKER_LIBPATH,
    LINKER_OPT_REF_ICF,
    LINKER_DEBUG_PDB_WINDOWS,
];

/// The prefix that routes a flag through the cc driver to the linker.
const FORWARD_PREFIX: &str = "-Wl,";

#[test]
fn test_debug_info_env_name_is_the_documented_variable() {
    assert_eq!(ENV_AXLE_DEBUG_INFO, "AXLE_DEBUG_INFO");
}

/// The selector is the environment read and nothing else: set means keep.
/// The variable is only read here, never written, because the argv tests
/// share the process and expect the release default.
#[test]
fn test_from_environment_follows_the_debug_info_variable() {
    let expected = match env::var_os(ENV_AXLE_DEBUG_INFO) {
        Some(_) => SymbolRetention::Keep,
        None => SymbolRetention::Strip,
    };

    assert_eq!(SymbolRetention::from_environment(), expected);
}

#[test]
fn test_elf_strip_flags_differ_so_the_selector_has_two_outcomes() {
    assert_ne!(
        SymbolRetention::Keep.elf_strip_flag(),
        SymbolRetention::Strip.elf_strip_flag()
    );
}

/// `--strip-debug` is the flag that keeps `.symtab`; a profile run that got
/// `--strip-all` would resolve no function names.
#[test]
fn test_keep_retention_names_strip_debug_not_strip_all() {
    let flag = SymbolRetention::Keep.elf_strip_flag();

    assert!(flag.contains("strip-debug"), "got {flag}");
    assert!(!flag.contains("strip-all"), "got {flag}");
}

#[test]
fn test_windows_flags_are_all_msvc_shaped() {
    for flag in WINDOWS_FLAGS.iter().chain(&LINKER_NO_STATIC_CRT) {
        assert!(flag.starts_with('/'), "{flag} is not an lld-link flag");
    }
}

/// A library name or a directory is appended to these two, so they must end
/// where the value starts.
#[test]
fn test_windows_prefix_flags_end_with_a_colon() {
    assert!(LINKER_DEFAULTLIB.ends_with(':'));
    assert!(LINKER_LIBPATH.ends_with(':'));
}

/// An `/ENTRY` beside the subsystem would skip the CRT's startup.
#[test]
fn test_console_subsystem_flag_names_no_entry_point() {
    assert!(!LINKER_SUBSYSTEM_CONSOLE.contains("ENTRY"));
    assert!(LINKER_SUBSYSTEM_CONSOLE.ends_with("console"));
}

#[test]
fn test_static_crt_refusals_name_the_three_static_runtime_libraries() {
    let names = ["libcmt", "libucrt", "libvcruntime"];

    for (flag, name) in LINKER_NO_STATIC_CRT.iter().zip(names) {
        assert_eq!(*flag, format!("/NODEFAULTLIB:{name}.lib"));
    }
}

#[test]
fn test_elf_forwarded_flags_all_carry_the_driver_forward_prefix() {
    for flag in ELF_FORWARDED_FLAGS {
        assert!(
            flag.starts_with(FORWARD_PREFIX),
            "{flag} would not reach ld.lld"
        );
    }
}

/// `-no-pie` is the driver's own flag: forwarded with `-Wl,` it would reach
/// the linker, which does not know it.
#[test]
fn test_no_pie_is_a_driver_flag_not_a_forwarded_one() {
    assert_eq!(LINKER_NO_PIE, "-no-pie");
    assert!(!LINKER_NO_PIE.starts_with(FORWARD_PREFIX));
}

#[test]
fn test_elf_forwarded_flags_are_pairwise_distinct() {
    let distinct: std::collections::HashSet<&str> = ELF_FORWARDED_FLAGS.into_iter().collect();

    assert_eq!(distinct.len(), ELF_FORWARDED_FLAGS.len());
}

/// `safe` keeps function-pointer identity across instantiations; `all`
/// would not.
#[test]
fn test_icf_flag_asks_for_the_safe_mode() {
    assert!(LINKER_ICF_SAFE.ends_with("=safe"));
}

/// ld64 rejects the GNU spellings, so the macOS strip flags must not be the
/// ELF ones, yet they still travel through the driver.
#[test]
fn test_macos_flags_use_their_own_spelling_through_the_driver() {
    assert!(LINKER_DEAD_STRIP_MACOS.starts_with(FORWARD_PREFIX));
    assert!(LINKER_STRIP_MACOS.starts_with(FORWARD_PREFIX));
    assert_ne!(LINKER_DEAD_STRIP_MACOS, LINKER_GC_SECTIONS);
    assert_ne!(LINKER_STRIP_MACOS, LINKER_STRIP_ALL);
    assert_ne!(LINKER_STRIP_MACOS, LINKER_STRIP_DEBUG);
}

/// The three platform shapes are never mixed on one line.
#[test]
fn test_no_flag_is_shared_between_the_windows_and_unix_sets() {
    for windows in WINDOWS_FLAGS {
        assert!(
            !ELF_FORWARDED_FLAGS.contains(&windows),
            "{windows} appears in both sets"
        );
    }
}
