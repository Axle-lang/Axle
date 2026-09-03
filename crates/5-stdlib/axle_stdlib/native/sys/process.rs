//! `std/sys/process` — process state and lifecycle FFI exports.
//!
//! Exposes argv / cwd / env / pid / lifecycle through the same
//! prelude-free-function ABI used by `std/sys`. FFI symbols
//! follow `__axle_stdlib_process_<name>`.
//!
//! ## Argv caching
//!
//! `std::env::args()` walks the OS argument vector on every call,
//! and `argAt(i)` would do that walk per index — quadratic over
//! the user's CLI loop. We snapshot once into a `OnceLock<Vec<String>>`
//! so subsequent calls are O(1) lookups. The cost: argv mutations
//! that happen *after* program start are not reflected — but POSIX
//! doesn't define a way to mutate argv anyway, so the cache is
//! observationally indistinguishable from the live call.
//!
//! ## Env mutation contract
//!
//! `setEnv` / `unsetEnv` go through `std::env::set_var` /
//! `std::env::remove_var`. These are technically `unsafe` on
//! POSIX from Rust 1.83+ when the program has spawned threads,
//! because `getenv` is not thread-safe across mutations on glibc.
//! Axle programs that mutate env *should* do so before spawning
//! workers — the runtime doesn't enforce it but documents it
//! here.
//!
//! ## Throwing-native return convention
//!
//! A throwing native raises by stashing into the thread-local exception
//! slot (`AxleException::raise` → `axle_native_throw`); codegen's
//! post-call poll routes that to the caller's `catch`. The shim returns
//! its declared value **directly** — a string return is an `AxleString`
//! (empty on the error path), exactly like a non-throwing one. The
//! trailing `_err : *mut AxleException` is a codegen-omitted placeholder
//! the call site never passes. A `void`-throwing shim (`chdir`) returns
//! `bool` only as a vestige; codegen ignores the return and reads the
//! slot, so the value is discarded either way.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{raise, AxleException, AxleString};
use axle_runtime::thread::threads_spawned;
use axle_stdlib_macros::axle_native;
use std::sync::OnceLock;

// ─── Argv cache ────────────────────────────────────────────

fn cached_args() -> &'static [String] {
    static CACHE: OnceLock<Vec<String>> = OnceLock::new();
    CACHE.get_or_init(|| std::env::args().collect())
}

// ─── Working directory ────────────────────────────────────

/// Absolute path to the current working directory.
///
/// On error (rare — the cwd was deleted out from under the
/// process), returns an empty string rather than panicking.
/// Surfacing the IO error via `throws` would force every call
/// site to wrap a try/catch around a primitive that almost never
/// fails in practice.
#[axle_native]
fn __axle_stdlib_process_cwd() -> AxleString {
    let path = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    AxleString::from_rust(path)
}

/// Change the working directory. Throws `IOException` on
/// permission denied / non-existent path.
#[axle_native]
fn __axle_stdlib_process_chdir(path: AxleString, _err: *mut AxleException) -> bool {
    match std::env::set_current_dir(path.as_str()) {
        Ok(()) => false,
        Err(e) => {
            // `_err` is unused — codegen omits the out-param.
            // Propagation flows through `AxleException::io_exception`
            // → `axle_native_throw`.
            AxleException::io_exception(&format!("chdir({}) failed: {}", path.as_str(), e));
            true
        }
    }
}

// ─── Command-line arguments ──────────────────────────────

#[axle_native]
fn __axle_stdlib_process_argc() -> i32 {
    cached_args().len().min(i32::MAX as usize) as i32
}

/// `argv[index]` with bounds check. Throws
/// `IndexOutOfBoundsException` when `index < 0 || index >= argc`.
#[axle_native]
fn __axle_stdlib_process_argAt(index: i32, _err: *mut AxleException) -> AxleString {
    let args = cached_args();
    if index < 0 || (index as usize) >= args.len() {
        // `_err` is the codegen-omitted placeholder. Propagation flows
        // through `AxleException::raise` → `axle_native_throw`; codegen's
        // post-call poll surfaces it. The empty string is never observed
        // by a sema-clean caller (the throw short-circuits the use).
        AxleException::raise(
            exception_class_name::INDEX_OUT_OF_BOUNDS,
            &format!("argAt({}) out of bounds — argc is {}", index, args.len()),
        );
        return AxleString::empty();
    }
    AxleString::from_rust(args[index as usize].clone())
}

#[axle_native]
fn __axle_stdlib_process_programName() -> AxleString {
    let args = cached_args();
    let name = args.first().cloned().unwrap_or_default();
    AxleString::from_rust(name)
}

// ─── Environment variables ──────────────────────────────

/// Looks up `key`. Returns the empty string when the variable
/// is unset — pair with `hasEnv` for the unambiguous check.
#[axle_native]
fn __axle_stdlib_process_getEnv(key: AxleString) -> AxleString {
    let value = std::env::var(key.as_str()).unwrap_or_default();
    AxleString::from_rust(value)
}

#[axle_native]
fn __axle_stdlib_process_hasEnv(key: AxleString) -> bool {
    std::env::var(key.as_str()).is_ok()
}

#[axle_native]
fn __axle_stdlib_process_setEnv(key: AxleString, value: AxleString) {
    if threads_spawned() {
        raise(
            exception_class_name::ILLEGAL_STATE,
            "Process.setEnv: must be called before spawning threads (POSIX getenv is not thread-safe)",
        );
        return;
    }
    // SAFETY: no threads have been spawned (checked above), so this
    // call is single-threaded and safe under glibc's contract.
    unsafe {
        std::env::set_var(key.as_str(), value.as_str());
    }
}

#[axle_native]
fn __axle_stdlib_process_unsetEnv(key: AxleString) {
    if threads_spawned() {
        raise(
            exception_class_name::ILLEGAL_STATE,
            "Process.unsetEnv: must be called before spawning threads (POSIX getenv is not thread-safe)",
        );
        return;
    }
    // SAFETY: no threads have been spawned (checked above).
    unsafe {
        std::env::remove_var(key.as_str());
    }
}

/// Lookup with a default when the variable is unset OR empty.
/// `getEnv("X") == ""` is ambiguous (unset vs set-empty); this
/// helper picks the fallback in both cases, matching the conventional
/// `System.getenv` + ternary idiom.
#[axle_native]
fn __axle_stdlib_process_envOrDefault(key: AxleString, fallback: AxleString) -> AxleString {
    match std::env::var(key.as_str()) {
        Ok(v) if !v.is_empty() => AxleString::from_rust(v),
        _ => AxleString::from_rust(fallback.as_str().to_string()),
    }
}

// ─── Process identity ────────────────────────────────────

#[axle_native]
fn __axle_stdlib_process_pid() -> i64 {
    std::process::id() as i64
}

#[axle_native]
fn __axle_stdlib_process_parentPid() -> i64 {
    // No portable parent-pid in std. Use libc on Unix and
    // GetCurrentProcessId-walking on Windows when needed.
    // Expose 0 as "unknown" — refining this needs a
    // platform-specific cfg block.
    #[cfg(unix)]
    {
        // SAFETY: getppid() is always safe.
        unsafe { libc_getppid() as i64 }
    }
    #[cfg(not(unix))]
    {
        0
    }
}

#[cfg(unix)]
extern "C" {
    #[link_name = "getppid"]
    fn libc_getppid() -> i32;
}

// ─── Lifecycle ───────────────────────────────────────────
//
// Termination itself (`exit`) is `__axle_stdlib_sys_exit` in
// `native/sys/sys.rs`; this module owns only the one lifecycle
// primitive specific to a live child/self process: an abnormal
// (`SIGABRT`) stop.

#[axle_native]
fn __axle_stdlib_process_abort() {
    std::process::abort();
}

// ─── ProcessBuilder + Process — spawn child processes ──────
//
// `ProcessBuilder` accumulates command + argv + env + cwd
// before spawning. The builder is mutable in place; the chain
// methods return the same handle so `pb.addArg(a).addArg(b)`
// works. `start()` consumes the buffered config and returns a
// fresh `Process` handle bound to the spawned child.

use crate::native::handles;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// Registry handle wrapping the mutable builder state behind a mutex
/// so builder methods can be called from the handle-table's `with_mut`.
pub struct ProcessBuilderHandle(pub Mutex<ProcessBuilderState>);

/// Mutable `ProcessBuilder` state — the command, accumulated args, optional
/// working directory, environment overrides and stdio-inheritance flag.
pub struct ProcessBuilderState {
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<(String, String)>,
    inherit_io: bool,
}

/// Registry handle for a live child process: the `Child` (taken on `waitFor`)
/// and the captured output accumulated by the reader thread.
pub struct ProcessHandle(pub Mutex<Option<Child>>, pub Mutex<ProcessOutput>);

/// Captured output of a finished child process — stdout bytes, stderr bytes
/// and the exit code (`None` while the process is still running).
#[derive(Default)]
pub struct ProcessOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_new(command: AxleString) -> i64 {
    handles::register(ProcessBuilderHandle(Mutex::new(ProcessBuilderState {
        command: command.as_str().to_string(),
        args: Vec::new(),
        cwd: None,
        env: Vec::new(),
        inherit_io: false,
    })))
}

fn pb_apply<F: FnOnce(&mut ProcessBuilderState)>(handle: i64, f: F) {
    let _ = handles::with::<ProcessBuilderHandle, ()>(handle, |pb| {
        if let Ok(mut state) = pb.0.lock() {
            f(&mut state);
        }
    });
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_addArg(handle: i64, arg: AxleString) -> i64 {
    pb_apply(handle, |s| s.args.push(arg.as_str().to_string()));
    handle
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_setDirectory(handle: i64, dir: AxleString) -> i64 {
    pb_apply(handle, |s| s.cwd = Some(dir.as_str().to_string()));
    handle
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_setEnv(
    handle: i64,
    key: AxleString,
    value: AxleString,
) -> i64 {
    pb_apply(handle, |s| {
        s.env
            .push((key.as_str().to_string(), value.as_str().to_string()))
    });
    handle
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_inheritIO(handle: i64) -> i64 {
    pb_apply(handle, |s| s.inherit_io = true);
    handle
}

#[axle_native]
fn __axle_stdlib_process_ProcessBuilder_start(handle: i64, _err: *mut AxleException) -> i64 {
    let state = handles::with::<ProcessBuilderHandle, Option<ProcessBuilderState>>(handle, |pb| {
        pb.0.lock().ok().map(|s| ProcessBuilderState {
            command: s.command.clone(),
            args: s.args.clone(),
            cwd: s.cwd.clone(),
            env: s.env.clone(),
            inherit_io: s.inherit_io,
        })
    });
    let Some(Some(state)) = state else {
        AxleException::raise(
            exception_class_name::IO_EXCEPTION,
            "ProcessBuilder.start(): invalid ProcessBuilder handle",
        );
        return 0;
    };
    let mut cmd = Command::new(&state.command);
    cmd.args(&state.args);
    if let Some(cwd) = &state.cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in &state.env {
        cmd.env(k, v);
    }
    if state.inherit_io {
        cmd.stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .stdin(Stdio::inherit());
    } else {
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null());
    }
    match cmd.spawn() {
        Ok(child) => handles::register(ProcessHandle(
            Mutex::new(Some(child)),
            Mutex::new(ProcessOutput::default()),
        )),
        Err(e) => {
            AxleException::raise(
                exception_class_name::IO_EXCEPTION,
                &format!(
                    "ProcessBuilder.start(): failed to spawn '{}': {}",
                    state.command, e
                ),
            );
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_process_Process_new() -> i64 {
    // Sentinel; real Processes come from ProcessBuilder.start().
    0
}

fn read_output(child: &mut Child, out: &mut ProcessOutput) {
    use std::io::Read;
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_end(&mut out.stdout);
    }
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_end(&mut out.stderr);
    }
}

#[axle_native]
fn __axle_stdlib_process_Process_waitFor(handle: i64) -> i32 {
    handles::with_or_default::<ProcessHandle, i32>(handle, -1, |p| {
        let mut child_guard = match p.0.lock() {
            Ok(g) => g,
            Err(_) => return -1,
        };
        let Some(child) = child_guard.as_mut() else {
            return p.1.lock().ok().and_then(|o| o.exit_code).unwrap_or(-1);
        };
        // Drain pipes BEFORE waiting so the child doesn't block
        // on a full pipe buffer.
        if let Ok(mut out) = p.1.lock() {
            read_output(child, &mut out);
        }
        let status = child.wait();
        let code = status.ok().and_then(|s| s.code()).unwrap_or(-1);
        if let Ok(mut out) = p.1.lock() {
            out.exit_code = Some(code);
        }
        *child_guard = None;
        code
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_exitValue(handle: i64) -> i32 {
    handles::with_or_default::<ProcessHandle, i32>(handle, -1, |p| {
        p.1.lock().ok().and_then(|o| o.exit_code).unwrap_or(-1)
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_isAlive(handle: i64) -> bool {
    handles::with_or_default::<ProcessHandle, bool>(handle, false, |p| {
        let mut guard = match p.0.lock() {
            Ok(g) => g,
            Err(_) => return false,
        };
        match guard.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_destroy(handle: i64) {
    let _ = handles::with::<ProcessHandle, ()>(handle, |p| {
        if let Ok(mut guard) = p.0.lock() {
            if let Some(c) = guard.as_mut() {
                let _ = c.kill();
            }
        }
    });
}

#[axle_native]
fn __axle_stdlib_process_Process_pid(handle: i64) -> i64 {
    handles::with_or_default::<ProcessHandle, i64>(handle, -1, |p| {
        p.0.lock()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.id() as i64))
            .unwrap_or(-1)
    })
}

#[axle_native]
fn __axle_stdlib_process_Process_getStdout(handle: i64) -> AxleString {
    let out = handles::with::<ProcessHandle, String>(handle, |p| {
        p.1.lock()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_process_Process_getStderr(handle: i64) -> AxleString {
    let out = handles::with::<ProcessHandle, String>(handle, |p| {
        p.1.lock()
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .unwrap_or_default()
    })
    .unwrap_or_default();
    AxleString::from_rust(out)
}

#[axle_native]
fn __axle_stdlib_process_Process_close(handle: i64, _err: *mut AxleException) {
    // `close()` is the Closeable contract: kill the child if it
    // is still running, then drop the registry slot. Mirrors
    // `destroy()` but releases the handle.
    let _ = handles::with::<ProcessHandle, ()>(handle, |p| {
        if let Ok(mut guard) = p.0.lock() {
            if let Some(c) = guard.as_mut() {
                let _ = c.kill();
            }
        }
    });
}

#[axle_native]
fn __axle_stdlib_process_Process___release(handle: i64) {
    handles::release::<ProcessHandle>(handle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn test_argc_at_least_one() {
        // The test harness always has argv[0] (the test binary).
        let n = __axle_stdlib_process_argc();
        assert!(n >= 1, "argc was {}", n);
    }

    #[test]
    fn test_env_or_default_returns_fallback_when_absent() {
        let k = AxleString::from_rust("__AXLE_NO_SUCH_VAR_99".to_string());
        let f = AxleString::from_rust("fallback".to_string());
        let v = super::__axle_stdlib_process_envOrDefault(k, f);
        assert_eq!(v.as_str(), "fallback");
    }

    #[test]
    fn test_cached_args_is_stable_across_calls() {
        let a: Vec<String> = cached_args().to_vec();
        let b: Vec<String> = cached_args().to_vec();
        assert_eq!(a, b);
    }

    #[test]
    fn test_cwd_is_non_empty() {
        let s = __axle_stdlib_process_cwd();
        assert!(!s.as_str().is_empty(), "cwd returned an empty string");
    }

    #[test]
    fn test_pid_is_positive() {
        assert!(__axle_stdlib_process_pid() > 0);
    }

    #[test]
    fn test_env_round_trip() {
        let key = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        let value = AxleString::from_rust("hello".to_string());
        // Initially absent.
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        assert!(!__axle_stdlib_process_hasEnv(key_view));
        // Set + read back.
        __axle_stdlib_process_setEnv(key, value);
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        let v = __axle_stdlib_process_getEnv(key_view);
        assert_eq!(v.as_str(), "hello");
        // Unset.
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        __axle_stdlib_process_unsetEnv(key_view);
        let key_view = AxleString::from_rust("__AXLE_TEST_VAR_42".to_string());
        assert!(!__axle_stdlib_process_hasEnv(key_view));
    }

    /// `ProcessBuilder.start()` must return `0` (and raise `IOException`)
    /// when the binary does not exist. The old code returned `0` silently
    /// (no exception), so the caller saw a "success" handle that pointed
    /// nowhere.
    ///
    /// In the test context `AxleException::raise` writes to a thread-local;
    /// we cannot catch the Axle-level exception from Rust, but we CAN verify
    /// that the return value is `0` (not a valid handle) when spawn fails.
    #[test]
    fn test_process_builder_start_missing_binary_returns_zero_sentinel() {
        let cmd = AxleString::from_rust("__no_such_binary_xyz_axle_test__".to_string());
        let pb_handle = __axle_stdlib_process_ProcessBuilder_new(cmd);
        assert!(pb_handle != 0, "ProcessBuilder handle must be non-zero");

        let proc_handle = __axle_stdlib_process_ProcessBuilder_start(pb_handle, ptr::null_mut());
        // Spawn must fail (binary does not exist). The FFI shim must return
        // the 0 sentinel (and raise IOException via AxleException::raise).
        assert_eq!(
            proc_handle, 0,
            "start() on a missing binary must return 0, not a live handle"
        );
        handles::release::<ProcessBuilderHandle>(pb_handle);
    }

    /// Happy path: a real binary (`true` on Unix, `cmd /c exit 0` on Windows)
    /// spawns successfully and returns a non-zero handle.
    #[test]
    fn test_process_builder_start_real_binary_returns_valid_handle() {
        #[cfg(unix)]
        let cmd_str = "true";
        #[cfg(windows)]
        let cmd_str = "cmd";

        let cmd = AxleString::from_rust(cmd_str.to_string());
        let pb_handle = __axle_stdlib_process_ProcessBuilder_new(cmd);
        assert!(pb_handle != 0);

        #[cfg(windows)]
        {
            let arg = AxleString::from_rust("/c".to_string());
            __axle_stdlib_process_ProcessBuilder_addArg(pb_handle, arg);
            let arg2 = AxleString::from_rust("exit 0".to_string());
            __axle_stdlib_process_ProcessBuilder_addArg(pb_handle, arg2);
        }

        let proc_handle = __axle_stdlib_process_ProcessBuilder_start(pb_handle, ptr::null_mut());
        assert!(
            proc_handle != 0,
            "start() on a real binary must return a valid handle"
        );
        // Reap so no zombie is left.
        __axle_stdlib_process_Process_waitFor(proc_handle);
        handles::release::<ProcessBuilderHandle>(pb_handle);
        handles::release::<ProcessHandle>(proc_handle);
    }
}
