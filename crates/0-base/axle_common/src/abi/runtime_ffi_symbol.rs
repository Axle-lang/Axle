//! The runtime's `axle_rt_*` entries and libc stream shims, and the numeric
//! codes they answer with.
//!
//! The stdlib binds these by literal `@link(symbol = …)` in
//! the runtime modules of `axle_stdlib/axle/ffi/`, `axle/io/io.axle` and the runtime's own
//! `console.axle`; the runtime defines them as `#[no_mangle]` functions whose
//! names Rust cannot take from a constant. This module is the one spelling the
//! runtime's contract tests pin both halves against, so a rename on either side
//! turns a test red instead of a link line.

/// The 15 `axle_rt_*` entries, one constant per C symbol.
pub mod entry {
    /// `axle_rt_path_kind(path) -> i32`.
    pub const PATH_KIND: &str = "axle_rt_path_kind";
    /// `axle_rt_path_mtime_ms(path) -> i64`.
    pub const PATH_MTIME_MS: &str = "axle_rt_path_mtime_ms";
    /// `axle_rt_chdir(path) -> i32`.
    pub const CHDIR: &str = "axle_rt_chdir";
    /// `axle_rt_mkdir(path) -> i32`.
    pub const MKDIR: &str = "axle_rt_mkdir";
    /// `axle_rt_mkdirs(path) -> i32`.
    pub const MKDIRS: &str = "axle_rt_mkdirs";
    /// `axle_rt_remove_recursive(path) -> i32`.
    pub const REMOVE_RECURSIVE: &str = "axle_rt_remove_recursive";
    /// `axle_rt_getcwd(buf, cap) -> i64`.
    pub const GETCWD: &str = "axle_rt_getcwd";
    /// `axle_rt_exe_path(buf, cap) -> i64`.
    pub const EXE_PATH: &str = "axle_rt_exe_path";
    /// `axle_rt_file_open(path, mode) -> FILE*`.
    pub const FILE_OPEN: &str = "axle_rt_file_open";
    /// `axle_rt_env_get(name, buf, cap) -> i64`.
    pub const ENV_GET: &str = "axle_rt_env_get";
    /// `axle_rt_env_is_set(name) -> i32`.
    pub const ENV_IS_SET: &str = "axle_rt_env_is_set";
    /// `axle_rt_env_set(name, value) -> i32`.
    pub const ENV_SET: &str = "axle_rt_env_set";
    /// `axle_rt_env_unset(name) -> i32`.
    pub const ENV_UNSET: &str = "axle_rt_env_unset";
    /// `axle_rt_arg_count() -> i32`.
    pub const ARG_COUNT: &str = "axle_rt_arg_count";
    /// `axle_rt_arg_at(index, buf, cap) -> i64`.
    pub const ARG_AT: &str = "axle_rt_arg_at";

    /// Every `axle_rt_*` entry, for the contract tests that compare a source
    /// file's definitions or bindings against the set.
    pub const ALL: [&str; 15] = [
        PATH_KIND,
        PATH_MTIME_MS,
        CHDIR,
        MKDIR,
        MKDIRS,
        REMOVE_RECURSIVE,
        GETCWD,
        EXE_PATH,
        FILE_OPEN,
        ENV_GET,
        ENV_IS_SET,
        ENV_SET,
        ENV_UNSET,
        ARG_COUNT,
        ARG_AT,
    ];
}

/// The portable `FILE*` accessors: POSIX exposes `stdout` as a data symbol and
/// the MSVC CRT as `__acrt_iob_func`, so the runtime answers both with a call.
pub mod libc_stream {
    /// `axle_libc_stdout() -> FILE*`.
    pub const STDOUT: &str = "axle_libc_stdout";
    /// `axle_libc_stderr() -> FILE*`.
    pub const STDERR: &str = "axle_libc_stderr";
    /// `axle_libc_stdin() -> FILE*`.
    pub const STDIN: &str = "axle_libc_stdin";

    /// Every stream accessor.
    pub const ALL: [&str; 3] = [STDOUT, STDERR, STDIN];
}

/// Numeric codes that cross the runtime/stdlib boundary. The `.axle` half
/// spells each as a `pub const` in the matching `std/ffi/` module (`path`, `file`, `env`, `args`); a runtime test reads that
/// file and asserts the two agree.
pub mod code {
    /// `axle_rt_env_get`: no such variable, or one this runtime cannot render.
    pub const ENV_UNSET: i64 = -1;
    /// `axle_rt_env_get`: the value is longer than the caller's buffer.
    pub const ENV_DOES_NOT_FIT: i64 = -4;
    /// `axle_rt_env_set` / `axle_rt_env_unset`: the write landed.
    pub const ENV_WRITE_OK: i32 = 0;
    /// A thread exists, so a write could race a reader.
    pub const ENV_WRITE_REFUSED_THREADS: i32 = 1;
    /// The name or value is not something the platform can carry.
    pub const ENV_WRITE_REFUSED_MALFORMED: i32 = 2;

    /// `axle_rt_arg_at`: no argument at that index.
    pub const ARG_OUT_OF_RANGE: i64 = -1;
    /// `axle_rt_arg_at`: the argument is longer than the caller's buffer.
    pub const ARG_DOES_NOT_FIT: i64 = -4;

    /// A path query: the platform refused, or the request was malformed.
    pub const PATH_UNAVAILABLE: i64 = -1;
    /// A path query: the path is not representable as UTF-8.
    pub const PATH_NOT_UTF8: i64 = -2;
    /// A path query: longer than a runtime path buffer.
    pub const PATH_TOO_LONG: i64 = -3;
    /// A path query: longer than the buffer the caller supplied.
    pub const PATH_DOES_NOT_FIT: i64 = -4;

    /// `axle_rt_path_kind`: nothing there, or the query failed.
    pub const PATH_IS_ABSENT: i32 = 0;
    /// `axle_rt_path_kind`: a regular file.
    pub const PATH_IS_FILE: i32 = 1;
    /// `axle_rt_path_kind`: a directory.
    pub const PATH_IS_DIRECTORY: i32 = 2;

    /// `axle_rt_file_open`: `"rb"`.
    pub const OPEN_READ: i32 = 0;
    /// `axle_rt_file_open`: `"wb"`.
    pub const OPEN_WRITE: i32 = 1;
    /// `axle_rt_file_open`: `"ab"`.
    pub const OPEN_APPEND: i32 = 2;
    /// `axle_rt_file_open`: `"r+b"`.
    pub const OPEN_UPDATE: i32 = 3;
    /// `axle_rt_file_open`: `"w+b"`.
    pub const OPEN_RECREATE: i32 = 4;
}
