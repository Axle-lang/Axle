//! The stdlib must export at least 50 `__axle_stdlib_*` FFI symbols.
//!
//! This test parses `native/*.rs` with `syn` and counts
//! `#[axle_native]` annotations. The coupling to actual export
//! symbols is guaranteed by two mechanisms:
//!
//! - The `#[axle_native]` proc-macro expands to a
//!   `#[no_mangle] pub extern "C"` shim whose name is the mangled
//!   `__axle_stdlib_*` form (verified by
//!   `axle_stdlib_macros/tests/expansion.rs`).
//! - `build.rs` asserts every `extern "C" fn` in the `.axle` sibling
//!   has a matching Rust `#[axle_native]` export with the right
//!   mangled name, and fails the build otherwise.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use axle_common::abi::symbol;
use axle_hir_core::naming;

const MIN_EXPECTED: usize = 50;

/// Walk `native/**/*.rs` recursively and return all function
/// idents whose attribute list contains an `#[axle_native]` entry.
/// The recursive walk lets `native/<group>/<stem>.rs` siblings
/// surface alongside the flat files beside them.
fn collect_axle_native_exports() -> Vec<(PathBuf, String)> {
    let native_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("native");
    let mut out = Vec::new();
    walk(&native_dir, &mut out);
    out
}

fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    for entry in fs::read_dir(dir).expect("native/ readdir") {
        let entry = entry.expect("readdir");
        let path = entry.path();
        let ft = entry.file_type().expect("file_type");
        if ft.is_dir() {
            walk(&path, out);
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read native file");
        let file: syn::File = match syn::parse_str(&text) {
            Ok(f) => f,
            Err(e) => panic!("native/{}: syn parse failed: {}", path.display(), e),
        };
        for item in file.items {
            let syn::Item::Fn(func) = item else { continue };
            let is_native = func.attrs.iter().any(|a| {
                a.path()
                    .segments
                    .last()
                    .map(|seg| seg.ident == "axle_native")
                    .unwrap_or(false)
            });
            if is_native {
                out.push((path.clone(), func.sig.ident.to_string()));
            }
        }
    }
}

#[test]
fn stdlib_exports_at_least_fifty_ffi_symbols() {
    let exports = collect_axle_native_exports();
    assert!(
        exports.len() >= MIN_EXPECTED,
        "expected ≥ {} `#[axle_native]` exports, got {}",
        MIN_EXPECTED,
        exports.len(),
    );
}

/// The generated `stdlib.bc` must declare every Rust
/// `#[axle_native]` export under its mangled FFI name. Walks the
/// bitcode emitted by the build pipeline and asserts that every
/// function name in the resulting module starts with
/// `__axle_stdlib_`, matching the Rust-side linker contract.
#[test]
fn stdlib_bc_declares_only_mangled_ffi_names() {
    let bc_path = env!("AXLE_STDLIB_BC_PATH");
    let bytes = fs::read(bc_path).expect("stdlib.bc must exist in OUT_DIR");
    assert_eq!(
        &bytes[..4],
        &[0x42, 0x43, 0xC0, 0xDE],
        "stdlib.bc must start with LLVM bitcode magic",
    );

    // Parse and enumerate function names via inkwell. Using a
    // separate context keeps this test self-contained.
    use inkwell::context::Context;
    let ctx = Context::create();
    let mem = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(&bytes, "stdlib.bc");
    let module = inkwell::module::Module::parse_bitcode_from_buffer(&mem, &ctx)
        .expect("stdlib.bc must parse as valid LLVM bitcode");

    let mut fns = Vec::new();
    let mut current = module.get_first_function();
    while let Some(f) = current {
        let name = f.get_name().to_string_lossy().into_owned();
        fns.push(name);
        current = f.get_next_function();
    }
    assert!(
        !fns.is_empty(),
        "stdlib.bc must contain at least one function",
    );
    // Runtime helpers (libc + axle runtime) aren't stdlib exports
    // themselves — they're declared as externs by the HIR codegen
    // so stdlib bodies can call them. The "every symbol mangled"
    // invariant only applies to stdlib-originated functions.
    // `__axle_throw` is the canonical runtime symbol (axle_common::abi::symbol::THROW).
    // Runtime helpers declared as externs by the HIR codegen so stdlib
    // bodies can call them. `malloc` comes from build_malloc (heap alloc);
    // the others are libc + axle runtime.
    const RUNTIME_EXTERNS: &[&str] = &[
        "printf",
        "free",
        "malloc",
        "__axle_throw",
        // Polling-model exception primitives — declared as externs by
        // the HIR codegen so the throw lowering can call them.
        "axle_unhandled_exception",
        // Post-call check the codegen emits around any extern "C" fn
        // declared `throws X`. Defined in `axle_runtime::exception`.
        "axle_has_exception",
        "axle_take_exception",
        "axle_current_exception_class_id",
        // Release of a caught exception object, emitted at the end of a
        // `catch` handler in a stdlib body — `axle/net/http.axle`'s status
        // and path parsers handle the `IndexOutOfBoundsException` their
        // `substring` cuts can raise rather than propagating it out of a
        // `: i32` / `: string` signature. Defined in
        // `axle_runtime::exception::free`.
        "axle_exception_free",
        // `axle_native_throw(class_name, message)` — emitted by the
        // codegen's `lower_throw` for stdlib exception classes so
        // the runtime registry resolves the class id at runtime
        // (cross-module class identity).
        "axle_native_throw",
        // Runtime guard helper referenced by `new T[count]` when
        // `count` isn't statically known positive — e.g. the pure-Axle
        // HashMap's `rehashInto(new_cap + 16)` path. Defined in
        // `axle_runtime`.
        "axle_panic_msg",
        // Array-bounds trap referenced by the dynamic-array bounds
        // guard: the pure-Axle HashMap's scalar `keys[slot]` /
        // `values[slot]` / `meta[slot]` accesses are `Checked`, so
        // codegen emits the runtime length-compare that traps through
        // `axle_panic_oob(idx, len)`. Defined in `axle_runtime`.
        "axle_panic_oob",
        // O(1) `string` byte length read off the length-prefixed string
        // header. Bound by `strByteLen` in `axle/ffi/libc/cstr.axle` and
        // called by the pure-Axle `std/io` / `std/text` classes. Defined
        // in `axle_runtime`.
        "axle_string_byte_len",
        // Bounds-checked single-byte read (`strByteAt`) and UTF-8
        // codepoint-count-over-a-byte-prefix (`strCharCountPrefix`), both
        // bound in `axle/ffi/libc/cstr.axle` and called by the pure-Axle
        // `std/text` string maths. `byte_at` also folds inline via the
        // native-IR-leaf path; `char_count_prefix` stays out-of-line (a
        // scan loop, not a leaf). Defined in `axle_runtime::marshal`.
        "axle_string_byte_at",
        "axle_string_char_count_prefix",
        // Free-side counterpart of `axle_string_byte_len`: releases an
        // owned `string` buffer (header + bytes + NUL) built by the
        // runtime. Codegen emits a call wherever a stdlib `.axle` body
        // drops an owned string temporary (e.g. a `StringBuilder` /
        // formatting helper that builds a result it does not return).
        // Defined in `axle_runtime::marshal`; resolved against
        // `libaxle_runtime.a` at user-program link time.
        "axle_string_free",
        // Portable libc `stdin` FILE* accessor — the read-side shim
        // (`axle_libc_stdout` / `axle_libc_stderr` are the write side)
        // bound by `axle_libc_stdin` in `axle/io/io.axle` for the
        // pure-Axle `Scanner`. Defined in `axle_runtime::ffi`.
        "axle_libc_stdin",
        // Filesystem shims behind the pure-Axle `Path` (`std/io/path`) and the
        // `std/io` streams. Bound once by `@link(symbol = …)` in
        // `axle/ffi/path.axle` and `axle/ffi/file.axle`; defined in `axle_runtime::fs_shims` and
        // resolved against `libaxle_runtime.a` at user-program link time.
        // `axle_rt_file_open` is among them and `fopen` is not used to open
        // anything: the narrow C entry point renders a path through the
        // process code page on Windows, so a non-ASCII name would not open.
        "axle_rt_path_kind",
        "axle_rt_file_open",
        "axle_rt_path_mtime_ms",
        "axle_rt_mkdir",
        "axle_rt_mkdirs",
        "axle_rt_remove_recursive",
        "axle_rt_getcwd",
        "axle_rt_chdir",
        "axle_rt_exe_path",
        // Tier-dispatching array-buffer free. A dynamic `T[]` field/local may
        // hold either a libc or an mmap'd huge buffer, so the array-field
        // destructor recovers the byte size from the `[capacity|length]`
        // header and routes through `__axle_runtime_huge_free(base, n)`
        // (munmap when huge, `libc::free` otherwise). Every stdlib class with
        // an owned array field references it. Defined in
        // `axle_runtime::memory`.
        "__axle_runtime_huge_free",
        // `spawn f(args)` in a stdlib body: codegen packs the arguments
        // into an untyped block, hands the pair and the release an
        // unclaimed result is owed to the runtime's task entry, and frees
        // the block on the far side. Defined in the runtime's carrier and thread modules.
        symbol::SPAWN_ARGS_ALLOC,
        symbol::TASK_SPAWN_RELEASING,
        symbol::SPAWN_ARGS_FREE,
        // The copy an acquiring call site makes of a `string` it is handed (a
        // stdlib exception's message, a container element): the inlined fast
        // path allocates from the string pool and the cold edge calls the clone.
        // Defined in `axle_runtime::marshal`.
        symbol::STRING_POOL_ALLOC,
        symbol::STRING_CLONE,
        // A stdlib body's `new T[n]` scratch buffer outside any loop is an
        // inlined arena bump: the cold edge of a full chunk calls the slow
        // allocation, and the function's exit rewinds to its mark. Both are
        // defined in the runtime's arena module.
        symbol::ARENA_ALLOC_SLOW,
        symbol::ARENA_RESET_TO_MARK,
    ];
    // libm symbols introduced by the `@link(symbol = "...")` bindings in
    // `axle/ffi/libm.axle` (consumed by `axle/numeric/math.axle`
    // through a cross-module `use`). They resolve to libm at
    // user-program link time — same model as `RUNTIME_EXTERNS` above,
    // but the surface lives in the libm binding module rather than the
    // runtime/codegen pair.
    const LIBM_EXTERNS: &[&str] = &[
        "pow", "sqrt", "cbrt", "exp", "log", "log2", "log10", "hypot", "sin", "cos", "tan", "asin",
        "acos", "atan", "atan2", "sinh", "cosh", "tanh", "floor", "ceil", "trunc", "round", "fabs",
        "fmod", "powf", "cbrtf", "expf", "logf", "log2f", "log10f", "sinf", "cosf", "tanf",
        "asinf", "acosf", "atanf", "sinhf", "coshf", "tanhf", "floorf", "ceilf", "roundf",
    ];
    // libc memory / C-string symbols introduced by `@link(symbol = "...")`
    // bindings in pure-Axle stdlib classes, resolved against libc at user
    // link time like `LIBM_EXTERNS`. `calloc` is not hand-written: the `-Os`
    // `instcombine` pass folds a `malloc(n)` plus the pre-ctor `memset(self, 0)`
    // into one `calloc(1, n)`.
    const LIBC_EXTERNS: &[&str] = &["realloc", "memcpy", "memmove", "strlen", "calloc"];
    // The process primitives `std/sys/process` binds rather than shims:
    // `abort` has one spelling everywhere, and the id query is the one whose
    // *name* diverges, so `getpid` and `_getpid` are two `@target`-selected
    // declarations of which exactly one survives into a given build. Both
    // names are listed because the surviving one depends on the target this
    // stdlib was compiled for.
    const LIBC_PROCESS_EXTERNS: &[&str] = &["abort", "getpid", "_getpid", "getppid"];
    // The runtime seams `std/sys` binds directly rather than shimming through a
    // native. Each answers one question the platform spells two ways, and the
    // runtime is where that split lives — the Axle side names one symbol.
    // `GetActiveProcessorCount` sits beside them because it is the Windows arm
    // of a `@target` pair whose unix arm is `sysconf`: exactly one survives into
    // a given build, and which one depends on the target this stdlib was
    // compiled for, so both spellings are listed.
    const RUNTIME_SYS_EXTERNS: &[&str] = &[
        "axle_rt_env_get",
        "axle_rt_env_is_set",
        "axle_rt_env_set",
        "axle_rt_env_unset",
        "axle_rt_arg_count",
        "axle_rt_arg_at",
        "GetActiveProcessorCount",
        "sysconf",
        "gethostname",
    ];
    // ISO C `<stdio.h>` symbols introduced by the pure-Axle `std/io` classes
    // (`axle/io/io.axle`): universal file I/O in binary mode, so byte-exact.
    // Same link-time-resolved model. Opening is not among them — that goes
    // through `axle_rt_file_open` above — but `fopen` stays declared for a
    // caller that binds `std/ffi/libc/fs` directly.
    const LIBC_STDIO_EXTERNS: &[&str] = &[
        "fopen",
        "fclose",
        "fflush",
        "fread",
        "fwrite",
        "fputs",
        "fgetc",
        "ungetc",
        "fputc",
        "fseek",
        "ftell",
        "feof",
        "remove",
        "rename",
        // The Windows CRT's 64-bit spellings: its plain `fseek` / `ftell` take
        // and answer a 32-bit `long`, so `std/ffi/libc/fs` binds these there.
        "_fseeki64",
        "_ftelli64",
    ];
    // Every entry point of `axle_tls`, resolved at user-program link time
    // like the runtime and libc externs above.
    const TLS_PREFIX: &str = "__axle_tls_";
    let bad: Vec<&String> = fns
        .iter()
        .filter(|n| {
            !n.starts_with("__axle_stdlib_")
                && !n.starts_with("llvm.")
                && !RUNTIME_EXTERNS.contains(&n.as_str())
                && !LIBM_EXTERNS.contains(&n.as_str())
                && !LIBC_EXTERNS.contains(&n.as_str())
                && !LIBC_PROCESS_EXTERNS.contains(&n.as_str())
                && !RUNTIME_SYS_EXTERNS.contains(&n.as_str())
                && !LIBC_STDIO_EXTERNS.contains(&n.as_str())
                // The other half of a `spawn` in a stdlib body, and the
                // only entry here that is *defined* rather than declared:
                // codegen synthesises one thunk per spawn site, numbered,
                // to unpack the argument block on the worker thread. The
                // name is minted by `axle_common::abi::symbol::
                // spawn_thunk_name`, so it can carry no module mangling —
                // it belongs to no module.
                && !n.starts_with(symbol::SPAWN_THUNK_PREFIX)
                // The two companions of that thunk, defined and named the same
                // way: what gives a refused launch's argument block back, and
                // the one body that releases what a launch handed over.
                && !n.starts_with(symbol::SPAWN_RECLAIM_PREFIX)
                && !n.starts_with(symbol::SPAWN_RELEASE_PREFIX)
                // The release of an owned `T[]` coroutine frame slot, defined
                // for the same reason and named by the same builder family.
                && !n.starts_with(symbol::ARRAY_DROP_THUNK_PREFIX)
                // The variadic concatenation a `+` chain of enough parts folds
                // to: a runtime entry point like the string runtime names in
                // `RUNTIME_EXTERNS`, spelled by the ABI table.
                && n.as_str() != symbol::STRING_CONCAT_N
                // `axle_tls`'s surface, bound with `@link(symbol = …)` in
                // `axle/net/tls.axle`. It carries no stdlib mangling
                // because it is not a stdlib symbol: it lives in its own
                // staticlib, so that a program which never names one links
                // none of the TLS stack.
                && !n.starts_with(TLS_PREFIX)
        })
        .collect();
    assert!(
        bad.is_empty(),
        "every stdlib-originated function in stdlib.bc must use the mangled FFI name — violations: {:?}",
        bad,
    );
}

/// The embedded `stdlib_meta.bin` must deserialize with the current
/// schema version and list every stdlib module that has a compiled
/// `.axle`. Catches a schema bump without a corresponding metadata
/// rebuild, or a module disappearing from the build.
#[test]
fn stdlib_meta_deserializes_with_current_schema() {
    use axle_hir_exports::{StdlibMetadata, CURRENT_SCHEMA_VERSION};

    let bytes = axle_stdlib::STDLIB_METADATA;
    let meta =
        StdlibMetadata::decode(bytes).expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    assert_eq!(meta.schema_version, CURRENT_SCHEMA_VERSION);
    let paths: Vec<&str> = meta.modules.iter().map(|m| m.path.as_str()).collect();
    for required in ["std/sys", "std/io", "std/net", "std/concurrent"] {
        assert!(
            paths.contains(&required),
            "embedded metadata missing expected module `{}` — found {:?}",
            required,
            paths,
        );
    }
}

/// A generic stdlib class that applies another generic class to its own type
/// parameter exports the abstract instance it names, with the arguments and the
/// method slots a user compilation mints it from. `OptionalCell<T>` holds an
/// `Optional<T>`, so the entry is `Optional<T0>`.
#[test]
fn stdlib_generic_class_exports_the_abstract_instance_it_names() {
    use axle_hir_exports::{HirTypeRef, StdlibMetadata};

    let meta = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
        .expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    let (_, cell) = meta
        .find_class_any_module("OptionalCell")
        .expect("std/core/util declares `OptionalCell`");
    let [entry] = cell.abstract_instances.as_slice() else {
        panic!(
            "`OptionalCell` names one abstract instance, it exports {:?}",
            cell.abstract_instances
        );
    };
    assert_eq!(entry.name, "Optional<T0>");
    assert_eq!(entry.template, "Optional");
    assert!(matches!(
        entry.args.as_slice(),
        [HirTypeRef::TypeParam(at)] if at.index() == 0
    ));
    assert!(
        entry.method_slots.iter().any(|name| name == "isPresent"),
        "the slots name the template's methods: {:?}",
        entry.method_slots
    );
    let (_, optional) = meta
        .find_class_any_module("Optional")
        .expect("std/core/util declares `Optional`");
    assert!(
        optional.abstract_instances.is_empty(),
        "a class that applies no generic class to its parameters exports none"
    );
}

/// The reserved `Closeable` contract is declared in the runtime source exactly
/// as the compiler spells it.
///
/// `axle_hir_core::naming::{CLOSEABLE_TRAIT_NAME, CLOSEABLE_RELEASE_METHOD}` are
/// reserved language names, the way `AutoCloseable` is in Java — the leak check
/// (E0511) finds the trait by the first and a release call by the second, and a
/// stdlib handle class gets its scope-exit teardown from the same pair.
///
/// **Nothing else would notice them drifting.** Rename the trait and the leak
/// check finds nothing to track; rename the method and every release call stops
/// counting and every handle stops registering a teardown. Both failures are
/// silent — the build succeeds, every sample passes, and the checks are simply
/// gone. This is the one place the declaration and the constants are held
/// against each other.
#[test]
fn the_reserved_closeable_contract_is_declared_as_written() {
    use axle_hir_core::naming::{CLOSEABLE_RELEASE_METHOD, CLOSEABLE_TRAIT_NAME};

    use axle_hir_exports::StdlibMetadata;

    let meta = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA)
        .expect("RUNTIME_METADATA must deserialize as StdlibMetadata");
    let declared = meta
        .modules
        .iter()
        .flat_map(|m| m.hir.traits.iter())
        .find(|t| t.name == CLOSEABLE_TRAIT_NAME)
        .unwrap_or_else(|| {
            panic!(
                "the runtime must declare the reserved `{CLOSEABLE_TRAIT_NAME}` trait; \
                 it declares {:?}",
                meta.modules
                    .iter()
                    .flat_map(|m| m.hir.traits.iter())
                    .map(|t| t.name.as_str())
                    .collect::<Vec<_>>()
            )
        });
    let names: Vec<&str> = declared.methods.iter().map(|m| m.name.as_str()).collect();
    assert!(
        names.contains(&CLOSEABLE_RELEASE_METHOD),
        "`{CLOSEABLE_TRAIT_NAME}` must declare the reserved `{CLOSEABLE_RELEASE_METHOD}`; \
         it declares {names:?}"
    );
}

/// The iteration protocol is declared in the stdlib exactly as the compiler
/// spells it.
///
/// `axle_hir_core::naming::{ITERATOR_TRAIT_NAME, HAS_NEXT_METHOD, NEXT_METHOD,
/// ITERABLE_TRAIT_NAME, NEXT_SLOT_METHOD, ELEMENT_AT_METHOD}` are the names
/// `for (x of it)` recognises a type by and writes its loop in. **Nothing else
/// would notice them drifting**: rename a method on one side and the loop is
/// refused as not iterable, or a collection stops being walkable, with every
/// other check still green.
#[test]
fn test_reserved_iteration_contract_is_declared_as_written() {
    use axle_hir_core::naming::{
        ELEMENT_AT_METHOD, HAS_NEXT_METHOD, ITERABLE_TRAIT_NAME, ITERATOR_TRAIT_NAME, NEXT_METHOD,
        NEXT_SLOT_METHOD,
    };

    use axle_hir_exports::StdlibMetadata;

    let meta = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
        .expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    let declared_methods = |trait_name: &str| -> Vec<String> {
        meta.modules
            .iter()
            .flat_map(|m| m.hir.traits.iter())
            .find(|t| t.name == trait_name)
            .map(|t| t.methods.iter().map(|m| m.name.clone()).collect())
            .unwrap_or_default()
    };
    for (trait_name, required) in [
        (ITERATOR_TRAIT_NAME, [HAS_NEXT_METHOD, NEXT_METHOD]),
        (ITERABLE_TRAIT_NAME, [NEXT_SLOT_METHOD, ELEMENT_AT_METHOD]),
    ] {
        let declared = declared_methods(trait_name);
        for method in required {
            assert!(
                declared.iter().any(|m| m == method),
                "the stdlib must declare `{trait_name}.{method}`; it declares {declared:?}"
            );
        }
    }
    for class in ["ArrayList", "HashSet", "HashMap"] {
        let methods: Vec<&str> = meta
            .modules
            .iter()
            .flat_map(|m| m.hir.classes.iter())
            .filter(|c| c.name == class)
            .flat_map(|c| c.methods.iter().map(String::as_str))
            .collect();
        for method in [NEXT_SLOT_METHOD, ELEMENT_AT_METHOD] {
            assert!(
                methods.contains(&method),
                "`{class}` must declare the cursor method `{method}` its `for-of` walks by; \
                 it declares {methods:?}"
            );
        }
    }
}

/// The reserved `Thread.join` verb is declared with the exact spelling the
/// compiler keys its `may_throw` seed on.
///
/// `axle_hir_core::naming::{THREAD_TYPE_NAME, THREAD_JOIN_METHOD}` are the pair
/// `hir_builder::stdlib_class::native_fn` matches to register a call in
/// [`HirProgram::reraises_captured_exception`](axle_hir::program::HirProgram::reraises_captured_exception),
/// which is what puts the post-call poll after a `join`. The declaration names
/// only `IllegalStateException` — the thread body chooses the class it throws —
/// so the seed is what states that the body's exception crosses the join.
///
/// **Nothing else would notice a rename**: the build and the type checker stay
/// green, and every `t.join()` keeps its poll only by the accident of that
/// declaration.
#[test]
fn the_reserved_thread_join_verb_is_declared_as_written() {
    use axle_hir_core::naming::{THREAD_JOIN_METHOD, THREAD_TYPE_NAME};

    use axle_hir_exports::StdlibMetadata;

    let meta = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
        .expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    let declared = meta
        .modules
        .iter()
        .flat_map(|m| m.hir.classes.iter())
        .find(|c| c.name == THREAD_TYPE_NAME)
        .unwrap_or_else(|| {
            panic!(
                "the stdlib must declare the reserved `{THREAD_TYPE_NAME}` class; it declares {:?}",
                meta.modules
                    .iter()
                    .flat_map(|m| m.hir.classes.iter())
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
            )
        });
    assert!(
        declared.methods.iter().any(|m| m == THREAD_JOIN_METHOD),
        "`{THREAD_TYPE_NAME}` must declare the reserved `{THREAD_JOIN_METHOD}` verb; it declares {:?}",
        declared.methods
    );
}

/// A stdlib method that hands its receiver back is an Axle body ending in
/// `return self`, and the build exports the position its solve proved.
///
/// A consumer receives the method bodiless, so this export is all it reads: a
/// setter written as a native, or a solve that stopped reaching the body,
/// leaves `None`, the fresh reading. `let c = b.addArg(x);` then names the
/// builder twice and hands its registry slot back twice. `start()` is the
/// control: its `Process` is minted for the call.
#[test]
fn test_returned_argument_chained_setters_export_their_receiver() {
    use axle_hir_core::naming;

    use axle_hir_exports::StdlibMetadata;

    /// A method's receiver is its argument at this position.
    const RECEIVER: usize = 0;

    let meta = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
        .expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    let export = |class: &str, method: &str| {
        let name = naming::llvm_name(class, method);
        meta.modules
            .iter()
            .flat_map(|m| m.hir.functions.iter())
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("the stdlib must export `{name}`"))
    };
    let receiver_returning = [
        ("ProcessBuilder", "addArg"),
        ("ProcessBuilder", "setDirectory"),
        ("ProcessBuilder", "setEnv"),
        ("ProcessBuilder", "inheritIO"),
        ("StringBuilder", "append"),
    ];
    for (class, method) in receiver_returning {
        let f = export(class, method);
        assert!(!f.is_native, "`{class}.{method}` must be an Axle body");
        assert_eq!(
            f.returned_argument,
            Some(RECEIVER),
            "`{class}.{method}` returns `self`, so a binding of it is a second name for the receiver"
        );
    }
    assert_eq!(
        export("ProcessBuilder", "start").returned_argument,
        None,
        "`start()` mints a `Process`: its result names no argument"
    );
}

/// Schema-drift canary (partial guard for the `generic_body:
/// Option<HirFunction>` hole). `stdlib_meta.bin` is positional bincode, so
/// **any** change to the serialised shape of a metadata export type — or
/// to `HirFunction`/`HirType`, embedded wholesale via `generic_body` —
/// silently changes the on-disk byte layout, and `decode_checked` cannot
/// catch it unless `CURRENT_SCHEMA_VERSION` is bumped in the same change.
/// This test pins a `size_of` snapshot of each serialised-shape type,
/// keyed to the schema version: adding/removing/retyping a field changes a
/// size and reddens this test, forcing the author to bump both the schema
/// version and the snapshot below. It is a **partial** guard (a same-size
/// field reorder/retype slips through); the complete fix is to stop
/// embedding `HirFunction` wholesale.
#[test]
fn stdlib_metadata_shape_is_pinned_to_schema_version() {
    use axle_hir_exports::{
        HirClassExport, HirFieldExport, HirFunctionExport, HirModuleExport, HirTraitExport,
        HirTraitMethodExport, HirTypeExport, HirTypeExportKind, StdlibMetadata,
        CURRENT_SCHEMA_VERSION,
    };

    // Bump this in lock-step with `CURRENT_SCHEMA_VERSION`. What each version
    // changed, why the bytes move and what the mis-decode would have cost is
    // one entry per bump in
    // `crates/0-base/axle_hir_exports/METADATA_VERSIONS.md` —
    // **read it before bumping, and add an entry when you do.** Note that the
    // size snapshot below is a *conservative proxy*: it cannot tell a skipped
    // field from a carried one, and a variant inserted into an enum moves no
    // size at all. The version is the gate; this is the canary.
    const PINNED_SCHEMA_VERSION: u32 = 111;
    assert_eq!(
        CURRENT_SCHEMA_VERSION, PINNED_SCHEMA_VERSION,
        "CURRENT_SCHEMA_VERSION changed; re-pin the size snapshot below and this constant",
    );

    // (type name, size_of) — a change to any entry means the serialised
    // shape drifted; update the number AND bump the schema version.
    let sizes: &[(&str, usize)] = &[
        ("StdlibMetadata", size_of::<StdlibMetadata>()),
        ("HirModuleExport", size_of::<HirModuleExport>()),
        ("HirTypeExport", size_of::<HirTypeExport>()),
        ("HirTypeExportKind", size_of::<HirTypeExportKind>()),
        ("HirClassExport", size_of::<HirClassExport>()),
        ("HirTraitExport", size_of::<HirTraitExport>()),
        ("HirTraitMethodExport", size_of::<HirTraitMethodExport>()),
        ("HirFieldExport", size_of::<HirFieldExport>()),
        ("HirFunctionExport", size_of::<HirFunctionExport>()),
        // Embedded wholesale via `HirFunctionExport::generic_body` and
        // `HirTraitMethodExport::default_body` — the evolving-HIR types this
        // canary most needs to watch. The body nodes are pinned on their own:
        // `HirFunction` holds them behind a `Vec` / `Box`, so a field added to
        // a statement or an expression moves the blob without moving
        // `HirFunction`'s size.
        //
        // Which way this proxy runs: `size_of` an enum is its **largest**
        // variant, so a field added to that variant reddens here and one added
        // to any smaller variant does not — while the encoding changed either
        // way. It catches growth, not every schema break, and a new
        // serialisable field still needs its own `#[serde(default)]` on its
        // own account: `stdlib_metadata()` panics on a blob missing one.
        ("HirFunction", size_of::<axle_hir::program::HirFunction>()),
        // Reached through a `Vec` on three statement payloads, so a field added
        // to it moves the blob without moving `HirStmt`.
        (
            "HirBoundsPrecheck",
            size_of::<axle_hir::stmt::HirBoundsPrecheck>(),
        ),
        // Reached through `HirFunction::locals`, so a field added to it moves
        // every following local of every carried body without moving any pinned
        // struct — the shape a size canary is least able to see on its own.
        ("HirLocal", size_of::<axle_hir::program::HirLocal>()),
        ("HirType", size_of::<axle_hir_core::ty::HirType>()),
        ("HirBlock", size_of::<axle_hir::stmt::HirBlock>()),
        ("HirStmt", size_of::<axle_hir::stmt::HirStmt>()),
        ("HirExpr", size_of::<axle_hir::expr::HirExpr>()),
    ];
    const EXPECTED: &[(&str, usize)] = &[
        ("StdlibMetadata", 280),
        ("HirModuleExport", 120),
        ("HirTypeExport", 112),
        ("HirTypeExportKind", 64),
        ("HirClassExport", 392),
        ("HirTraitExport", 96),
        ("HirTraitMethodExport", 960),
        ("HirFieldExport", 72),
        ("HirFunctionExport", 1088),
        ("HirFunction", 736),
        ("HirBoundsPrecheck", 432),
        ("HirLocal", 128),
        ("HirType", 48),
        ("HirBlock", 48),
        ("HirStmt", 624),
        ("HirExpr", 176),
    ];
    // A size move is not always a format move: a `#[serde(skip)]` field widens
    // the struct and writes no bytes. Check which kind you have before bumping
    // the version — an unnecessary bump invalidates every built blob for a
    // change no decoder can see.
    //
    // `HirFunction`'s `#[serde(skip)]` fields `escapes`, `writes_when_called`,
    // `result_window`, `entry_buffer_counts` and `returned_array_cleanup` are
    // that case: each widens the struct (and every export carrying it by value)
    // and encodes nothing, so only the snapshot moves.
    // `stdlib_meta_deserializes_with_current_schema` settles it — the built blob
    // still decodes.
    assert_eq!(
        sizes, EXPECTED,
        "stdlib metadata shape drifted — re-pin the EXPECTED snapshot, and bump \
         CURRENT_SCHEMA_VERSION too unless every moved field is `#[serde(skip)]`",
    );

    // The encoded length of a default value moves where `size_of` does not: a
    // one-byte field absorbed by padding leaves the size alone and still adds a
    // byte to every record the blob carries. Pinned for the two records a
    // stdlib body repeats most — a function and a call's effect summary.
    let config = bincode::config::standard();
    let encoded_len = |bytes: Result<Vec<u8>, bincode::error::EncodeError>| {
        bytes.expect("a default record encodes").len()
    };
    let encoded: &[(&str, usize)] = &[
        (
            "HirFunction",
            encoded_len(bincode::serde::encode_to_vec(
                axle_hir::program::HirFunction::default(),
                config,
            )),
        ),
        (
            "CallEffect",
            encoded_len(bincode::serde::encode_to_vec(
                axle_hir::expr::CallEffect::default(),
                config,
            )),
        ),
    ];
    const EXPECTED_ENCODED: &[(&str, usize)] = &[("HirFunction", 73), ("CallEffect", 4)];
    assert_eq!(
        encoded, EXPECTED_ENCODED,
        "the encoded shape of a default record moved — re-pin EXPECTED_ENCODED and \
         bump CURRENT_SCHEMA_VERSION",
    );
}

#[test]
fn stdlib_exports_are_unique() {
    let exports = collect_axle_native_exports();
    let mut seen = HashSet::new();
    let mut duplicates = Vec::new();
    for (path, name) in &exports {
        let stem = path.file_stem().unwrap().to_string_lossy();
        let key = naming::qualify(&stem, name);
        if !seen.insert(key.clone()) {
            duplicates.push(key);
        }
    }
    assert!(
        duplicates.is_empty(),
        "`#[axle_native]` exports must be unique per file — duplicates: {:?}",
        duplicates,
    );
}
