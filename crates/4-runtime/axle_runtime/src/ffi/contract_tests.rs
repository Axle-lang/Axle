//! Contract tests for the C symbols and numeric codes the runtime shares with
//! the stdlib's `.axle` half and with the reactor archive.
//!
//! None of these names can be taken from a constant at the definition site
//! (`#[no_mangle]` and `@link` both want a literal), so each spelling lives once
//! in `axle_common::abi::{runtime_ffi_symbol, reactor_symbol}` and the sources
//! that repeat it are read as text and compared. A rename or renumbering on
//! any one side turns a test red here instead of surfacing as a link error or a
//! misread negative return.

use alloc::collections::BTreeSet;

use axle_common::abi::reactor_symbol;
use axle_common::abi::runtime_ffi_symbol::{code, entry, libc_stream};
use axle_common::abi::symbol;

/// The `.axle` modules binding the runtime's own symbols, one per theme.
const RUNTIME_BINDINGS: [&str; 5] = [
    include_str!("../../../../5-stdlib/axle_stdlib/axle/ffi/panic.axle"),
    include_str!("../../../../5-stdlib/axle_stdlib/axle/ffi/path.axle"),
    include_str!("../../../../5-stdlib/axle_stdlib/axle/ffi/file.axle"),
    include_str!("../../../../5-stdlib/axle_stdlib/axle/ffi/env.axle"),
    include_str!("../../../../5-stdlib/axle_stdlib/axle/ffi/args.axle"),
];
const STDIN_BINDING: &str = include_str!("../../../../5-stdlib/axle_stdlib/axle/io/io.axle");
const CONSOLE_BINDINGS: &str = include_str!("../../axle/console.axle");
const FS_ENTRIES: &str = include_str!("fs_shims/abi.rs");
const ENV_ENTRIES: &str = include_str!("process_env/abi.rs");
const ARG_ENTRIES: &str = include_str!("process_args/abi.rs");
const STREAM_ENTRIES: &str = include_str!("stdio_streams.rs");
const STRING_FREE_LEAF: &str = include_str!("marshal/string_free.rs");
const REACTOR_EXTERN_BLOCK: &str = include_str!("../concurrency/coro/io_poller.rs");

/// Every identifier following `fn ` that starts with `prefix`.
fn functions_named(source: &str, prefix: &str) -> BTreeSet<String> {
    source
        .split("fn ")
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
        })
        .filter(|name| name.starts_with(prefix))
        .collect()
}

/// Every `@link(symbol = "…")` target in an `.axle` source that starts with `prefix`.
fn linked_symbols(source: &str, prefix: &str) -> BTreeSet<String> {
    const MARKER: &str = "@link(symbol = \"";
    source
        .split(MARKER)
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .filter(|symbol| symbol.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

/// The integer a `pub const NAME : T = VALUE;` line of an `.axle` source holds.
fn axle_constant(source: &str, name: &str) -> i64 {
    let declaration = format!("pub const {name} :");
    let line = source
        .lines()
        .find(|line| line.starts_with(&declaration))
        .unwrap_or_else(|| panic!("the .axle half declares no `{name}`"));
    line.split('=')
        .nth(1)
        .and_then(|value| value.trim().trim_end_matches(';').trim().parse().ok())
        .unwrap_or_else(|| panic!("`{name}` is not an integer literal"))
}

/// The integer constant `name`, read from whichever runtime binding module declares it.
fn runtime_constant(name: &str) -> i64 {
    let declaration = format!("pub const {name} :");
    let source = RUNTIME_BINDINGS
        .iter()
        .find(|source| source.lines().any(|line| line.starts_with(&declaration)))
        .unwrap_or_else(|| panic!("no runtime binding module declares `{name}`"));
    axle_constant(source, name)
}

fn set_of(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn test_runtime_entries_defined_in_the_abi_files_are_the_shared_set() {
    let defined: BTreeSet<String> = [FS_ENTRIES, ENV_ENTRIES, ARG_ENTRIES]
        .iter()
        .flat_map(|source| functions_named(source, "axle_rt_"))
        .collect();
    assert_eq!(defined, set_of(&entry::ALL));
}

#[test]
fn test_runtime_entries_bound_by_the_stdlib_are_the_shared_set() {
    assert_eq!(
        RUNTIME_BINDINGS
            .iter()
            .flat_map(|source| linked_symbols(source, "axle_rt_"))
            .collect::<BTreeSet<String>>(),
        set_of(&entry::ALL)
    );
}

#[test]
fn test_reactor_entries_declared_by_the_io_poller_are_the_shared_set() {
    assert_eq!(
        functions_named(REACTOR_EXTERN_BLOCK, "axle_reactor_"),
        set_of(&reactor_symbol::ALL)
    );
}

#[test]
fn test_libc_stream_shims_match_every_binding_that_names_them() {
    assert_eq!(
        functions_named(STREAM_ENTRIES, "axle_libc_"),
        set_of(&libc_stream::ALL)
    );
    let bound: BTreeSet<String> = [CONSOLE_BINDINGS, STDIN_BINDING]
        .iter()
        .flat_map(|source| linked_symbols(source, "axle_libc_"))
        .collect();
    assert_eq!(bound, set_of(&libc_stream::ALL));
}

/// The standalone leaf cannot name `crate::string_cache`, so it declares the
/// recycler's release by C symbol; the spelling is the ABI constant's.
#[test]
fn test_string_free_leaf_declares_the_pool_release_by_its_abi_symbol() {
    assert!(STRING_FREE_LEAF.contains(&format!("fn {}(", symbol::STRING_POOL_FREE)));
}

#[test]
fn test_the_axle_numeric_codes_equal_the_rust_constants() {
    let mirrored: [(&str, i64); 19] = [
        ("ENV_UNSET", code::ENV_UNSET),
        ("ENV_DOES_NOT_FIT", code::ENV_DOES_NOT_FIT),
        ("ENV_WRITE_OK", code::ENV_WRITE_OK.into()),
        (
            "ENV_WRITE_REFUSED_THREADS",
            code::ENV_WRITE_REFUSED_THREADS.into(),
        ),
        (
            "ENV_WRITE_REFUSED_MALFORMED",
            code::ENV_WRITE_REFUSED_MALFORMED.into(),
        ),
        ("ARG_OUT_OF_RANGE", code::ARG_OUT_OF_RANGE),
        ("ARG_DOES_NOT_FIT", code::ARG_DOES_NOT_FIT),
        ("PATH_UNAVAILABLE", code::PATH_UNAVAILABLE),
        ("PATH_NOT_UTF8", code::PATH_NOT_UTF8),
        ("PATH_TOO_LONG", code::PATH_TOO_LONG),
        ("PATH_DOES_NOT_FIT", code::PATH_DOES_NOT_FIT),
        ("PATH_IS_ABSENT", code::PATH_IS_ABSENT.into()),
        ("PATH_IS_FILE", code::PATH_IS_FILE.into()),
        ("PATH_IS_DIRECTORY", code::PATH_IS_DIRECTORY.into()),
        ("OPEN_READ", code::OPEN_READ.into()),
        ("OPEN_WRITE", code::OPEN_WRITE.into()),
        ("OPEN_APPEND", code::OPEN_APPEND.into()),
        ("OPEN_UPDATE", code::OPEN_UPDATE.into()),
        ("OPEN_RECREATE", code::OPEN_RECREATE.into()),
    ];
    for (name, expected) in mirrored {
        assert_eq!(runtime_constant(name), expected, "{name}");
    }
}
