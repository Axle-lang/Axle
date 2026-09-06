//! Library naming — stem names + env-var overrides for the
//! precompiled Axle staticlibs (`libaxle_stdlib.a` /
//! `libaxle_runtime.a` on Unix, `axle_stdlib.lib` /
//! `axle_runtime.lib` on Windows). Centralised here so codegen,
//! build scripts, and tests share one source of truth instead of
//! each carrying their own `"axle_stdlib"` literal.
//! Stem name (no `lib` prefix, no extension) for the Axle
//! stdlib staticlib. Combined with target-specific suffixes
//! (`libaxle_stdlib.a` on Unix, `axle_stdlib.lib` on Windows)
//! at link time.

pub const STDLIB_STEM: &str = "axle_stdlib";

/// Stem name for the Axle runtime staticlib (arena, refcount,
/// mutex, exception, FFI surface — see `crates/4-runtime/axle_runtime`).
pub const RUNTIME_STEM: &str = "axle_runtime";

/// Stem name for the TLS staticlib (`crates/5-stdlib/axle_tls`), which
/// backs `https://`.
///
/// A third archive rather than objects inside the stdlib's, because the
/// linker includes objects and not functions: passed on the line but
/// referenced by nothing, it costs a program that speaks only `http://`
/// exactly zero bytes.
pub const TLS_STEM: &str = "axle_tls";

/// Stem name for the IO reactor staticlib (`crates/4-runtime/axle_reactor`),
/// which holds the operating system's event queue.
///
/// A fourth archive rather than objects inside the runtime's, and for a
/// sharper reason than the TLS one: the event queue is `polling`, `polling`
/// reaches `std`, and a crate the runtime *depends on* puts `std` in the
/// object every compiled program links — with it the panic hook, the DWARF
/// backtrace reader and the symbol demangler a stripped binary can never use.
/// Reached across a C boundary instead, it is invisible to the runtime's
/// dependency graph, which is what lets that graph name no `std` at all.
pub const REACTOR_STEM: &str = "axle_reactor";

/// Env-var override pointing at a full path to a custom
/// `libaxle_stdlib.a` / `axle_stdlib.lib`. Read by
/// `axle_codegen::binary::lib_lookup` ahead of the relocatable
/// search so a developer can swap in a locally-built copy.
pub const STDLIB_PATH_ENV: &str = "AXLE_STDLIB";

/// Env-var override for the runtime staticlib. Same role as
/// [`STDLIB_PATH_ENV`].
pub const RUNTIME_PATH_ENV: &str = "AXLE_RUNTIME";

/// Env-var override for the TLS staticlib. Same role as
/// [`STDLIB_PATH_ENV`].
pub const TLS_PATH_ENV: &str = "AXLE_TLS";

/// Env-var override for the reactor staticlib. Same role as
/// [`STDLIB_PATH_ENV`].
pub const REACTOR_PATH_ENV: &str = "AXLE_REACTOR";

/// Env-var override for the directory holding the staticlibs.
/// Used as a fallback when no per-archive override is set; the resolver
/// appends the platform-specific filename.
pub const LIB_DIR_ENV: &str = "AXLE_LIB_DIR";

/// Sub-directory under `<temp_dir>` for scratch object files
/// and linker-stage helpers. PID-suffixed by the caller so
/// concurrent `axle` invocations don't fight.
pub const BUILD_SCRATCH_BASE: &str = "axle_build";
