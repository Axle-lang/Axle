//! The stdlib must export at least 50 `__axle_stdlib_*` FFI symbols.
//! Current inventory: 79 (system=3, io=23, net=18, concurrent=35).
//!
//! This test parses `native/*.rs` with `syn` and counts
//! `#[axle_native]` annotations. The coupling to actual export
//! symbols is guaranteed by two mechanisms:
//!
//! - The `#[axle_native]` proc-macro expands to a
//!   `#[no_mangle] pub extern "C"` shim whose name is the mangled
//!   `__axle_stdlib_*` form (verified by
//!   `axle_stdlib_macros/tests/expansion.rs`).
//! - `build.rs` asserts every `native fn` in the `.axle` sibling
//!   has a matching Rust `#[axle_native]` export with the right
//!   mangled name, and fails the build otherwise.

use std::fs;
use std::path::PathBuf;

const MIN_EXPECTED: usize = 50;

/// Walk `native/**/*.rs` recursively and return all function
/// idents whose attribute list contains an `#[axle_native]` entry.
/// The recursive walk lets `native/<group>/<stem>.rs` siblings
/// surface alongside the legacy flat-layout files.
fn collect_axle_native_exports() -> Vec<(PathBuf, String)> {
    let native_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("native");
    let mut out = Vec::new();
    walk(&native_dir, &mut out);
    out
}

fn walk(dir: &std::path::Path, out: &mut Vec<(PathBuf, String)>) {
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
        // Post-call check the codegen emits around any native fn
        // declared `throws X`. Resides in axle_runtime/src/exception.rs.
        "axle_has_exception",
        "axle_take_exception",
        "axle_current_exception_class_id",
        // `axle_native_throw(class_name, message)` — emitted by the
        // codegen's `lower_throw` for stdlib exception classes so
        // the runtime registry resolves the class id at runtime
        // (cross-module class identity).
        "axle_native_throw",
        // Runtime guard helper referenced by `malloc<T>(count)` when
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
        // Filesystem shims behind the pure-Axle `Path`
        // (`std/io/path`). Bound once by `@link_name` in
        // `axle/ffi/runtime.axle`; defined in
        // `axle_runtime::fs_shims` and resolved against
        // `libaxle_runtime.a` at user-program link time.
        "axle_rt_path_kind",
        "axle_rt_path_mtime_ms",
        "axle_rt_mkdir",
        "axle_rt_mkdirs",
        "axle_rt_remove_recursive",
        "axle_rt_getcwd",
        "axle_rt_exe_path",
        // Tier-dispatching array-buffer free. A dynamic `T[]` field/local may
        // hold either a libc or an mmap'd huge buffer, so the array-field
        // destructor recovers the byte size from the `[capacity|length]`
        // header and routes through `__axle_runtime_huge_free(base, n)`
        // (munmap when huge, `libc::free` otherwise). Every stdlib class with
        // an owned array field now references it. Defined in
        // `axle_runtime::memory`.
        "__axle_runtime_huge_free",
    ];
    // libm symbols introduced by the `@link_name("...")` bindings in
    // `axle/ffi/libm.axle` (consumed by `axle/numeric/math.axle`
    // through a cross-module `use`). They resolve to libm at
    // user-program link time — same model as `RUNTIME_EXTERNS` above,
    // but the surface lives in the libm binding module rather than the
    // runtime/codegen pair.
    const LIBM_EXTERNS: &[&str] = &[
        "pow", "sqrt", "cbrt", "exp", "log", "log2", "log10", "hypot", "sin", "cos", "tan", "asin",
        "acos", "atan", "atan2", "sinh", "cosh", "tanh", "floor", "ceil", "trunc", "round", "fabs",
        "fmod",
    ];
    // libc memory / C-string symbols introduced by `@link_name("...")`
    // bindings in pure-Axle stdlib classes (the `StringBuilder` byte
    // buffer in `axle/text/text.axle`: realloc grows the storage,
    // memcpy/memmove do the bulk copies, strlen reads a `string`
    // argument's byte length). `malloc` / `free` already sit in
    // `RUNTIME_EXTERNS`. Resolved against libc at user-program link
    // time — same model as `LIBM_EXTERNS`.
    //
    // `calloc` is not a hand-written binding: `merge_bitcodes`'s `-Os`
    // pass pipeline (`instcombine`) recognises a `malloc(n)` immediately
    // followed by a full-object zero-init (a constructor whose
    // `ctor_inits_all` is `false`, so codegen emits a pre-ctor
    // `memset(self, 0)`) and folds the pair into one `calloc(1, n)` —
    // libc guarantees `calloc` is exactly malloc-then-zero, so the fold
    // is semantics-preserving. `malloc`/`free` already resolve against
    // libc at link time, so no new library dependency is introduced.
    const LIBC_EXTERNS: &[&str] = &["realloc", "memcpy", "memmove", "strlen", "calloc"];
    // ISO C `<stdio.h>` symbols introduced by the pure-Axle `std/io`
    // classes (`axle/io/io.axle`): universal file I/O over `fopen` &
    // friends (binary mode → byte-exact, libc maps the mode string to
    // each OS's native open flags). Same link-time-resolved model.
    const LIBC_STDIO_EXTERNS: &[&str] = &[
        "fopen", "fclose", "fflush", "fread", "fwrite", "fputs", "fgetc", "ungetc", "fputc",
        "fseek", "ftell", "feof", "remove", "rename",
    ];
    let bad: Vec<&String> = fns
        .iter()
        .filter(|n| {
            !n.starts_with("__axle_stdlib_")
                && !n.starts_with("llvm.")
                && !RUNTIME_EXTERNS.contains(&n.as_str())
                && !LIBM_EXTERNS.contains(&n.as_str())
                && !LIBC_EXTERNS.contains(&n.as_str())
                && !LIBC_STDIO_EXTERNS.contains(&n.as_str())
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
    use axle_hir::stdlib_metadata::{StdlibMetadata, CURRENT_SCHEMA_VERSION};

    let bytes = axle_stdlib::STDLIB_METADATA;
    let meta =
        StdlibMetadata::decode(bytes).expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    assert_eq!(meta.schema_version, CURRENT_SCHEMA_VERSION);
    let paths: Vec<&str> = meta.modules.iter().map(|m| m.path.as_str()).collect();
    for required in ["std/system", "std/io", "std/net", "std/concurrent"] {
        assert!(
            paths.contains(&required),
            "embedded metadata missing expected module `{}` — found {:?}",
            required,
            paths,
        );
    }
}

/// The `@checked` marker written in `lang.axle` reaches the embedded blob.
///
/// Nothing else notices if it does not. `is_checked` gates only the lenient
/// stdlib path, so a verdict that silently became `false` everywhere makes the
/// compiler *more* permissive: the stdlib build still succeeds, every sample
/// still passes, and the checked-exception contract is simply gone. This is the
/// one place the wiring — annotation → `build.rs` → `stdlib_meta.bin` — is
/// asserted, and it is asserted as a difference: a root that declares the marker
/// against a sibling that does not.
#[test]
fn checked_exception_roots_carry_their_marker_into_the_metadata() {
    use axle_hir::stdlib_metadata::StdlibMetadata;

    let meta = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
        .expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    let verdict = |want: &str| -> bool {
        meta.modules
            .iter()
            .flat_map(|m| m.hir.classes.iter())
            .find(|c| c.name == want)
            .unwrap_or_else(|| panic!("`{want}` is missing from the embedded metadata"))
            .is_checked
    };
    assert!(
        verdict("IOException"),
        "`IOException` declares `@checked` in lang.axle; the marker must travel"
    );
    assert!(
        !verdict("RuntimeException"),
        "`RuntimeException` declares no marker — a blanket `true` would pass the assertion above"
    );
    // A subclass never restates it: it is checked through its base chain, and a
    // build that stamped it here would be inferring rather than reading.
    assert!(
        !verdict("FileNotFoundException"),
        "only roots carry the marker; a subclass inherits the verdict"
    );
}

/// The reserved `Closeable` contract is declared in the runtime source exactly
/// as the compiler spells it.
///
/// `axle_hir::naming::{CLOSEABLE_TRAIT_NAME, CLOSEABLE_RELEASE_METHOD}` are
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
    use axle_hir::naming::{CLOSEABLE_RELEASE_METHOD, CLOSEABLE_TRAIT_NAME};
    use axle_hir::stdlib_metadata::StdlibMetadata;

    let meta = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA)
        .expect("RUNTIME_METADATA must deserialize as StdlibMetadata");
    let declared = meta
        .modules
        .iter()
        .flat_map(|m| m.hir.traits.iter())
        .find(|t| t.name == CLOSEABLE_TRAIT_NAME)
        .unwrap_or_else(|| {
            panic!(
                "the runtime must declare the reserved `{CLOSEABLE_TRAIT_NAME}` trait;                  it declares {:?}",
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
        "`{CLOSEABLE_TRAIT_NAME}` must declare the reserved `{CLOSEABLE_RELEASE_METHOD}`;          it declares {names:?}"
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
    use axle_hir::stdlib_metadata::{
        HirClassExport, HirFieldExport, HirFunctionExport, HirModuleExport, HirTraitExport,
        HirTraitMethodExport, HirTypeExport, HirTypeExportKind, StdlibMetadata,
        CURRENT_SCHEMA_VERSION,
    };

    // Bump this in lock-step with `CURRENT_SCHEMA_VERSION` whenever the
    // sizes below change — a mismatch here means the on-disk layout moved.
    // v19: `ParamRcConvention` added to `HirParameter` (borrows/consumes).
    // v20: `visibility` added to `HirFieldExport` and `HirFunctionExport` —
    //      the field- and method-privacy facts the relational engine's class
    //      invariants rest on, so a stdlib container's `cap`/`mask` are as
    //      private to user code as they are inside their own module.
    // v21: `accessor` added to `HirFunction` — the container-accessor shape
    //      (bounded read / bounded write / length accessor) recognised once and
    //      stamped, so a stdlib container's `get`/`set`/`size` carry what they
    //      are rather than being re-derived from their bodies each compile.
    // v22: `nonneg_locals` added to `HirFunction` — the proven-non-negative
    //      local set, stamped once by `index_signedness` instead of rebuilt by
    //      each of its three consumers. `#[serde(skip)]`, so the wire format is
    //      unchanged; the sizes below still move, because this canary watches
    //      `size_of` as a conservative proxy for serialised drift.
    // v23: `len_source` added to `HirIndexExpr`, `HirLValue::Index`,
    //      `HirArrayLen` and `HirBoundsPrecheck` — where an indexed receiver's
    //      element count comes from, so codegen picks the guard's length and
    //      the GEP source type from one stamped field instead of re-deriving
    //      either. All four are serialised positionally, so a v22 blob must be
    //      rejected rather than read short.
    // v24: `trip_count` added to `HirLoopMeta` — the bound sema proved on a
    //      loop's iteration count, so codegen's back-edge `!prof` weight
    //      follows a proven fact instead of one fixed ratio for every loop.
    //      Serialised positionally on all four loop payloads, so a v23 blob
    //      must be rejected rather than read short. The sizes below do not
    //      move: loop statements sit behind `HirBlock`'s `Vec<HirStmt>`, so
    //      the new field is heap-indirected out of every measured type.
    // v25: `returns_fresh_alloc` on `HirFunction` becomes `Stamped<bool>` — the
    //      fact now carries the pass that proved it and why, because it is what
    //      grants LLVM `noalias` on a returned pointer and a wrong one is a
    //      miscompile with no diagnostic. Serialised positionally and one byte
    //      wider than the bare `bool`, so a v24 blob must be rejected rather
    //      than read shifted. The node-level facts landing in the same change
    //      (`DivFacts`, `CallSiteFacts`) are `#[serde(skip)]` and boxed, so
    //      they move neither the wire format nor the sizes below.
    // v26: `self_abi` added to `HirFunction` — how the `self` receiver crosses
    //      the ABI, declared by the pass that gives a function a receiver
    //      instead of recovered downstream from the spelling of its name. One
    //      byte serialised positionally between `params` and `return_type`, so
    //      a v25 blob must be rejected rather than read one position out: the
    //      field decides whether the LLVM signature carries the receiver at
    //      all. The sizes below do not move — `HirFunction`'s field sizes
    //      already summed to seven bytes under its 8-byte-aligned 464, so the
    //      new byte lands in that tail padding. The unwind-edge carriers
    //      landing in the same change sit on `HirExpr` payloads reached through
    //      `HirBlock`'s `Vec<HirStmt>`, and `ClassFacts` sits on `HirTypeDef`,
    //      which is not serialised at all; neither is measured here.
    // v27: `is_exception` added to `HirClassExport` — which of the two type
    //      circuits the declaration belongs to. `HirTypeDef` is not
    //      serialised, so the variant chosen at the declaration could not
    //      reach the user-compilation side, which re-derived throwability
    //      from a hardcoded list of class names. One byte appended to a class
    //      entry, so every export after it in a module shifts and a v26 blob
    //      must be rejected rather than read one position out. The
    //      mis-decode this closes is a layout one: the circuit decides
    //      whether the RTTI tag sits leading or trailing, i.e. whether
    //      `message` is physical field 0 — and the throw path reads it with a
    //      bare load. `HirClassExport` grows from 288 to 296: its twelve
    //      24-byte fields left no tail padding for the new byte.
    // v28: `returns_borrowed_field` added to `HirFunctionExport` — whether the
    //      method's body hands back a field of its own receiver. The consumer
    //      sees stdlib and runtime methods bodiless, so it classified a `string`
    //      result by signature alone (`is_native` + returns `String` ⇒ a shim's
    //      fresh buffer). That reading frees `Exception::getMessage`'s result,
    //      which is the exception's own `message` field — a glibc abort. One byte
    //      appended to a function entry, so every export after it in a module
    //      shifts and a v27 blob must be rejected rather than read one position
    //      out. The size below does not move: the new byte lands in
    //      `HirFunctionExport`'s existing tail padding — which is exactly why the
    //      snapshot cannot be the only gate and the version is pinned separately.
    // v29: `narrowing_fit` added to `HirCastExpr` — whether a narrowing cast's
    //      operand provably fits the narrower width, so codegen can emit the
    //      truncation as `trunc nsw` and LLVM can fold the `sext (trunc x)` round
    //      trip a narrow API forces on its callers. `#[serde(default)]`, so a v28
    //      blob would decode — but the field sits inside `HirExprKind`, whose
    //      layout is positional, so it would be read one position out. The sizes
    //      below do not move: the new byte lands in existing tail padding, which
    //      is again why the version is pinned separately from the snapshot.
    // v30: that same `narrowing_fit` widened from a bare enum to a
    //      `Stamped<NarrowingFit>` — the value plus which pass proved it and
    //      under which premise. Two passes now write it from premises that
    //      cannot see each other: `range` proves the operand's *interval* fits
    //      the target and rewrites its verdict every round, while `relational`
    //      and `length_narrowing` prove a *width* bound on a value the interval
    //      domain sends to ⊤ because it came out of memory. Without the
    //      provenance the interval round would clear the width witness on its
    //      own ignorance. Two bytes appended inside the positionally-encoded
    //      `HirExprKind`, so a v29 blob is read one position out from that point
    //      on — the same failure v29 rejected v28 for.
    // v31: `upsert_role` added to `HirFunction` — the part a method declared it
    //      plays in its container's lookup-then-update, from `@upsert("…")`.
    //      `hir_passes::upsert_idiom` reads roles, never method names, so the
    //      declaration is the only thing that reaches it — and a generic stdlib
    //      container ships its methods as `generic_body`, a whole serialised
    //      `HirFunction`. `#[serde(default)]`, so a v30 blob would decode, but
    //      `HirFunction` is positional like everything else here and would be
    //      read one field out from that point on. Rejecting it is the cheaper
    //      failure, for the same reason every version above was bumped.
    // v32: `is_checked` added to `HirClassExport` — whether the exception
    //      declared `@checked`, the marker that replaced the compiler's
    //      built-in list of nine checked-exception *names*. The list was
    //      unreachable from any `.axle` source and a rename would have emptied
    //      it silently; the verdict now travels from the declaration, like
    //      `is_exception` beside it. One byte appended inside a positionally
    //      encoded class entry, so a v31 blob is read one position out from
    //      that field on and is rejected instead.
    const PINNED_SCHEMA_VERSION: u32 = 32;
    assert_eq!(
        CURRENT_SCHEMA_VERSION, PINNED_SCHEMA_VERSION,
        "CURRENT_SCHEMA_VERSION changed; re-pin the size snapshot below and this constant",
    );

    // (type name, size_of) — a change to any entry means the serialised
    // shape drifted; update the number AND bump the schema version.
    let sizes: &[(&str, usize)] = &[
        ("StdlibMetadata", std::mem::size_of::<StdlibMetadata>()),
        ("HirModuleExport", std::mem::size_of::<HirModuleExport>()),
        ("HirTypeExport", std::mem::size_of::<HirTypeExport>()),
        (
            "HirTypeExportKind",
            std::mem::size_of::<HirTypeExportKind>(),
        ),
        ("HirClassExport", std::mem::size_of::<HirClassExport>()),
        ("HirTraitExport", std::mem::size_of::<HirTraitExport>()),
        (
            "HirTraitMethodExport",
            std::mem::size_of::<HirTraitMethodExport>(),
        ),
        ("HirFieldExport", std::mem::size_of::<HirFieldExport>()),
        (
            "HirFunctionExport",
            std::mem::size_of::<HirFunctionExport>(),
        ),
        // Embedded wholesale via `HirFunctionExport::generic_body` — the
        // evolving-HIR types this canary most needs to watch.
        ("HirFunction", std::mem::size_of::<axle_hir::HirFunction>()),
        ("HirType", std::mem::size_of::<axle_hir::HirType>()),
    ];
    const EXPECTED: &[(&str, usize)] = &[
        ("StdlibMetadata", 280),
        ("HirModuleExport", 96),
        ("HirTypeExport", 112),
        ("HirTypeExportKind", 64),
        ("HirClassExport", 296),
        ("HirTraitExport", 72),
        ("HirTraitMethodExport", 648),
        ("HirFieldExport", 72),
        ("HirFunctionExport", 752),
        ("HirFunction", 464),
        ("HirType", 40),
    ];
    assert_eq!(
        sizes, EXPECTED,
        "stdlib metadata serialised shape drifted — bump CURRENT_SCHEMA_VERSION \
         and re-pin the EXPECTED snapshot",
    );
}

#[test]
fn stdlib_exports_are_unique() {
    let exports = collect_axle_native_exports();
    let mut seen = std::collections::HashSet::new();
    let mut duplicates = Vec::new();
    for (path, name) in &exports {
        let stem = path.file_stem().unwrap().to_string_lossy();
        let key = axle_hir::naming::qualify(&stem, name);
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
