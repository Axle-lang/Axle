//! Stage 2 of binary emission: native object file → executable.
//!
//! Selects the linker by **target** (not host), so cross-compile to a
//! Windows target uses `lld-link.exe` even from a Linux runner.
//!
//! On Unix we drive lld through the C compiler (`cc / gcc / clang`),
//! so the driver injects `crt1.o / crti.o / crtn.o`, the dynamic
//! linker, and the system library search paths. lld stays the actual
//! linker via `-fuse-ld=lld` (short name — gcc rejects absolute paths
//! there). When PATH only has a versioned `ld.lld-NN`, we drop an
//! unversioned `ld.lld` symlink in the scratch tempdir and pass
//! `-B<scratch>` so the driver finds it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::binary::lib_lookup::{find_axle_runtime, find_axle_stdlib};
use crate::error::{emit_err, CodegenError};
use crate::target::TargetSpec;

/// External libraries to link beyond the always-present runtime/system
/// set, plus the directories to search for them. Populated from
/// `Compiler::with_link_lib` / `with_lib_path` (which the CLI fills from
/// `--link-lib` / `--lib-path` and the project manifest's `[link]`
/// table). Empty by default, so an ordinary build is unchanged.
#[derive(Clone, Debug, Default)]
pub struct LinkConfig {
    /// Library names without platform decoration: `SDL2` becomes
    /// `/DEFAULTLIB:SDL2.lib` on Windows and `-lSDL2` on Unix.
    pub libs: Vec<String>,
    /// Directories searched for those libraries (`/LIBPATH:` / `-L`).
    pub paths: Vec<String>,
}

// ── Windows linker (lld-link, MSVC link.exe shape) ───────────────────

const LINKER_WINDOWS_CMD: &str = "lld-link.exe";

const LINKER_ENTRY_POINT_WINDOWS: &str = "/ENTRY:main";
const LINKER_SUBSYSTEM_CONSOLE: &str = "/SUBSYSTEM:console";
const LINKER_LIB_KERNEL32: &str = "/DEFAULTLIB:kernel32.lib";
const LINKER_LIB_NTDLL: &str = "/DEFAULTLIB:ntdll.lib";
const LINKER_LIB_USER32: &str = "/DEFAULTLIB:user32.lib";
const LINKER_LIB_WS2_32: &str = "/DEFAULTLIB:ws2_32.lib";
const LINKER_LIB_ADVAPI32: &str = "/DEFAULTLIB:advapi32.lib";
const LINKER_LIB_USERENV: &str = "/DEFAULTLIB:userenv.lib";
const LINKER_LIB_UCRT: &str = "/DEFAULTLIB:ucrt.lib";
// `/DEFAULTLIB:libcmt.lib` (static CRT) is mutually exclusive with
// `msvcrt.lib` (dynamic CRT) which we already select — libcmt stays out.
const LINKER_LIB_MSVCRT: &str = "/DEFAULTLIB:msvcrt.lib";
const LINKER_LIB_VCRUNTIME: &str = "/DEFAULTLIB:vcruntime.lib";
// `BCryptGenRandom`, pulled in by `getrandom` (the stdlib RNG / hash
// seed source in `axle_stdlib::native::numeric::random`).
const LINKER_LIB_BCRYPT: &str = "/DEFAULTLIB:bcrypt.lib";

// ── Unix linker (cc -fuse-ld=lld) ────────────────────────────────────

const UNIX_DRIVERS: &[&str] = &["cc", "gcc", "clang"];

/// `ld.lld` candidates, preference order. Distros split the LLD
/// binary across versioned names: `lld-NN` ships only `ld.lld-NN`,
/// the meta `lld` package owns the unversioned alias. LLD is
/// version-independent at the ELF link level (a v14 lld links v18
/// LLVM object files fine), so we accept any version on PATH.
const LD_LLD_CANDIDATES: &[&str] = &[
    "ld.lld",
    "ld.lld-25",
    "ld.lld-24",
    "ld.lld-23",
    "ld.lld-22",
    "ld.lld-21",
    "ld.lld-20",
    "ld.lld-19",
    "ld.lld-18",
    "ld.lld-17",
    "ld.lld-16",
    "ld.lld-15",
    "ld.lld-14",
];
const LD_LLD_UNVERSIONED: &str = "ld.lld";

/// The per-invocation linker inputs shared by both platform paths: the
/// object file, the output executable, and the two Axle staticlibs.
struct LinkInputs<'a> {
    obj_file: &'a Path,
    output: &'a Path,
    axle_stdlib: &'a str,
    axle_runtime: &'a str,
}

/// Link an object file into an executable. Caller owns `scratch_dir`
/// (typically the same dir holding `obj_file`); the linker stage may
/// drop helper symlinks there.
pub(super) fn link_to_executable(
    target: &TargetSpec,
    scratch_dir: &Path,
    obj_file: &Path,
    output: &Path,
    link: &LinkConfig,
) -> Result<(), CodegenError> {
    let axle_stdlib = find_axle_stdlib(target)?;
    let axle_runtime = find_axle_runtime(target)?;
    let inputs = LinkInputs {
        obj_file,
        output,
        axle_stdlib: &axle_stdlib,
        axle_runtime: &axle_runtime,
    };

    let mut cmd = if target.is_windows() {
        let bin = locate_windows_linker()?;
        let mut c = Command::new(bin);
        configure_windows_linker(&mut c, &inputs, link);
        c
    } else {
        let driver = pick_cc_driver()?;
        let alias_dir = ensure_unversioned_lld_alias(scratch_dir)?;
        let mut c = Command::new(driver);
        configure_unix_linker(&mut c, target, &inputs, alias_dir.as_deref(), link);
        c
    };

    // `cmd.output()` blocks until the linker exits; there's no
    // built-in timeout. lld hangs are vanishingly rare in practice
    // (CI runs measured in seconds), and adding a watchdog needs
    // either a new dep (`wait-timeout`) or a thread+pipe pattern
    // that the std doesn't expose cleanly. Re-evaluate if a
    // production deployment hits a hang loop.
    let result = cmd
        .output()
        .map_err(|e| emit_err(crate::error::msg::linker_spawn_failed(e)))?;

    if !result.status.success() {
        // The linker may have written a partial / stale `output` before
        // failing. Remove it best-effort so the invariant "a failed
        // build produces no executable" holds — a build script that
        // (wrongly) tests `[ -x ./prog ]` instead of the exit code must
        // not run a truncated binary. Best-effort: a cleanup-path error
        // has nothing actionable to propagate.
        let _ = fs::remove_file(output);
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(emit_err(crate::error::msg::linker_exit_failed(
            stderr,
            result.status.code(),
        )));
    }

    Ok(())
}

// ── Windows ──────────────────────────────────────────────────────────

/// Locate the MSVC-flavoured linker for Windows targets.
///
/// **Cross-compile note**: a Linux host targeting Windows
/// won't typically have `lld-link.exe` on PATH — distros' `lld`
/// package ships the ELF-flavoured `ld.lld` only. Two escape
/// hatches that work today:
///
///   1. Install an MSVC-flavoured lld via clang's bundle (e.g.
///      `apt install clang-tools-N` on Debian-derived distros)
///      and ensure `lld-link.exe` (or `lld-link` symlink) is in
///      PATH.
///   2. Invoke `clang -target x86_64-pc-windows-msvc -fuse-ld=lld-link`
///      from a wrapper script and skip this codepath entirely —
///      clang will resolve the linker itself.
///
/// When neither is available, the error message points the user at
/// both options.
fn locate_windows_linker() -> Result<PathBuf, CodegenError> {
    find_on_path(&[LINKER_WINDOWS_CMD])
        .ok_or_else(|| emit_err(crate::error::msg::linker_not_found()))
}

/// Append `/DEFAULTLIB:` for each user library and `/LIBPATH:` for each
/// search directory (Windows / lld-link form). A name already ending in
/// `.lib` is passed verbatim, otherwise `.lib` is appended.
fn append_windows_user_libs(cmd: &mut Command, link: &LinkConfig) {
    for dir in &link.paths {
        cmd.arg(format!("/LIBPATH:{}", dir));
    }
    for lib in &link.libs {
        if lib.ends_with(".lib") {
            cmd.arg(format!("/DEFAULTLIB:{}", lib));
        } else {
            cmd.arg(format!("/DEFAULTLIB:{}.lib", lib));
        }
    }
}

/// Append `-L` for each search directory and `-l` for each user library
/// (Unix / cc-driver form).
fn append_unix_user_libs(cmd: &mut Command, link: &LinkConfig) {
    for dir in &link.paths {
        cmd.arg(format!("-L{}", dir));
    }
    for lib in &link.libs {
        cmd.arg(format!("-l{}", lib));
    }
}

fn configure_windows_linker(cmd: &mut Command, inputs: &LinkInputs<'_>, link: &LinkConfig) {
    cmd.arg(inputs.obj_file);
    cmd.arg(inputs.axle_stdlib);
    cmd.arg(inputs.axle_runtime);
    cmd.arg(format!("/out:{}", inputs.output.display()));
    cmd.arg(LINKER_ENTRY_POINT_WINDOWS);
    cmd.arg(LINKER_SUBSYSTEM_CONSOLE);

    // Sentinel honoured by `axle profile`: when set, ask lld-link to
    // emit a sidecar `.pdb` populated from the COFF public-symbol
    // table. blondie's PDB consumer then resolves sampled stack
    // addresses to function names. The PDB is a side file (~hundreds
    // of KB), so we only opt-in when the caller asked for it.
    if std::env::var_os("AXLE_DEBUG_INFO").is_some() {
        cmd.arg("/DEBUG");
    }

    // Pulled in by Rust std + transitive deps (reqwest, tokio, …).
    cmd.arg(LINKER_LIB_KERNEL32);
    cmd.arg(LINKER_LIB_NTDLL);
    cmd.arg(LINKER_LIB_USER32);
    cmd.arg(LINKER_LIB_WS2_32);
    cmd.arg(LINKER_LIB_ADVAPI32);
    cmd.arg(LINKER_LIB_USERENV);
    cmd.arg(LINKER_LIB_UCRT);
    cmd.arg(LINKER_LIB_MSVCRT);
    cmd.arg(LINKER_LIB_VCRUNTIME);
    cmd.arg(LINKER_LIB_BCRYPT);

    // Project / CLI-supplied libraries and search paths.
    append_windows_user_libs(cmd, link);
}

// ── Unix ─────────────────────────────────────────────────────────────

/// Pick a working C compiler driver. cc → gcc → clang in order; the
/// driver supplies CRT objects, dynamic linker, and system libs that
/// would otherwise need a per-distro lookup table.
///
/// Entry point on Unix is `_start` from crt1.o (calls `main`, then
/// `exit()`). Forcing `-e main` would skip CRT init and segfault.
fn pick_cc_driver() -> Result<&'static str, CodegenError> {
    for driver in UNIX_DRIVERS {
        if find_on_path(&[*driver]).is_some() {
            return Ok(*driver);
        }
    }
    Err(emit_err(crate::error::msg::cc_driver_not_found()))
}

/// Make sure an unversioned `ld.lld` is reachable to the C driver.
///
/// gcc's `-fuse-ld=` only accepts the short names `bfd / gold / lld
/// / mold` — absolute paths are rejected as unrecognized options
/// (clang accepts paths, gcc doesn't). We always pass the short
/// `-fuse-ld=lld` and rely on the driver to find a binary literally
/// named `ld.lld`. When PATH only has a versioned `ld.lld-NN` (e.g.
/// from Debian's `lld-18` package, which doesn't own the unversioned
/// alias), we drop a symlink named `ld.lld` into `scratch_dir` and
/// surface the dir so the caller can pass `-B<scratch_dir>` — gcc /
/// clang look in `-B` dirs first when resolving `ld.<flavour>`.
///
/// Returns `Some(scratch_dir)` only when the alias was needed.
fn ensure_unversioned_lld_alias(scratch_dir: &Path) -> Result<Option<PathBuf>, CodegenError> {
    let lld = locate_ld_lld()?;
    if lld.file_name().and_then(|n| n.to_str()) == Some(LD_LLD_UNVERSIONED) {
        return Ok(None);
    }
    let alias = scratch_dir.join(LD_LLD_UNVERSIONED);
    // PID-based scratch dir is per-process so collisions are rare,
    // but a prior crashed run with the same PID could leave a stale
    // symlink — clear it before recreating.
    let _ = fs::remove_file(&alias);
    create_lld_alias(&lld, &alias).map_err(|e| {
        emit_err(crate::error::msg::linker_alias_failed(
            alias.display(),
            lld.display(),
            e,
        ))
    })?;
    Ok(Some(scratch_dir.to_path_buf()))
}

fn locate_ld_lld() -> Result<PathBuf, CodegenError> {
    find_on_path(LD_LLD_CANDIDATES).ok_or_else(|| emit_err(crate::error::msg::ld_lld_not_found()))
}

/// Build the cc-driver invocation that links an Axle object file
/// into a Unix executable.
///
/// **Platform assumptions**: this codepath assumes
/// a glibc-style runtime environment — the cc driver injects the
/// `_start` entry point via `crt1.o` and the libc references
/// `pthread / dl / m / rt / util` are available as shared libs.
/// Targets that diverge from these assumptions (musl-static,
/// no-libc embedded, alternative crts) need a wrapper that
/// substitutes their own startup files; Axle doesn't yet ship
/// per-target crt selection.
fn configure_unix_linker(
    cmd: &mut Command,
    target: &TargetSpec,
    inputs: &LinkInputs<'_>,
    extra_search_dir: Option<&Path>,
    link: &LinkConfig,
) {
    if let Some(dir) = extra_search_dir {
        cmd.arg(format!("-B{}", dir.display()));
    }
    cmd.arg("-fuse-ld=lld");
    // Dead-code stripping: ld64 (Mach-O) rejects the GNU-ld spellings,
    // so each platform gets its own flag pair.
    if target.is_macos() {
        cmd.arg("-Wl,-dead_strip");
        cmd.arg("-Wl,-S");
    } else {
        cmd.arg("-Wl,--gc-sections");
        cmd.arg("-Wl,--strip-debug");
        // Identical Code Folding + link optimisation, complementing the
        // pass-level `mergefunc`: Axle monomorphises generics, so a
        // generic instantiated for several concrete types leaves
        // binary-identical bodies in the linked `.o`s (incl. the C
        // staticlibs) that the pass pipeline never sees together. `safe`
        // (not `all`) only folds functions lld proves are never
        // address-compared, preserving function-pointer identity across
        // instantiations; `-O2` enables lld's own string/section merge.
        cmd.arg("-Wl,--icf=safe");
        cmd.arg("-Wl,-O2");
    }
    cmd.arg(inputs.obj_file);
    cmd.arg(inputs.axle_stdlib);
    cmd.arg(inputs.axle_runtime);
    cmd.arg("-o");
    cmd.arg(inputs.output);
    // pthread / dl / m / rt / util are usually pulled in transitively
    // by libc on glibc, but Rust std references them directly — keep
    // them explicit so musl / static glibc setups also work, with the
    // caveat that musl may not ship `-lrt` / `-lutil` as separate
    // libraries (their symbols are folded into libc itself). Until
    // we add per-target lib lists, musl users may need to wrap with
    // `clang -static-libgcc` and skip this codepath.
    cmd.arg("-lpthread");
    cmd.arg("-ldl");
    cmd.arg("-lm");
    cmd.arg("-lrt");
    cmd.arg("-lutil");

    // Project / CLI-supplied libraries and search paths.
    append_unix_user_libs(cmd, link);
}

#[cfg(unix)]
fn create_lld_alias(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn create_lld_alias(_target: &Path, _link: &Path) -> std::io::Result<()> {
    // Unreachable at runtime: this code path is gated on
    // `target.is_windows() == false`, which never holds on a
    // non-Unix host targeting Unix. Kept for cross-compilation of
    // the compiler itself.
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "ld.lld aliasing is only meaningful on Unix",
    ))
}

// ── Common utility ───────────────────────────────────────────────────

/// Lightweight `which`: walk `$PATH` for the first candidate that
/// resolves to a file. Avoids spawning a process per probe (which
/// `Command::new(...).arg("--version").output()` would do) and keeps
/// linker / driver detection on one consistent code path.
fn find_on_path(candidates: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for name in candidates {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unversioned_ld_lld_is_recognised_by_filename() {
        // The branch that decides whether to alias is `file_name()
        // == "ld.lld"`. Guard against typos / casing drift.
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

    /// `find_on_path` is the linker/driver decision brick. A candidate
    /// that exists nowhere on `$PATH` must resolve to `None` rather than
    /// a bogus path — the error branch that drives `linker_not_found` /
    /// `ld_lld_not_found`.
    #[test]
    fn find_on_path_returns_none_for_absent_candidate() {
        // A name that cannot plausibly exist as a binary on PATH.
        let found = find_on_path(&["axle_definitely_not_a_real_binary_xyz_42"]);
        assert!(
            found.is_none(),
            "an absent candidate must resolve to None, got {found:?}"
        );
    }

    /// Append helpers are the platform-specific lib-flag logic. The
    /// Windows form appends `.lib` to a bare name but passes a name that
    /// already ends in `.lib` verbatim; the Unix form emits `-l` / `-L`.
    /// Asserting the produced `Command` debug rendering keeps the
    /// conditional from silently inverting.
    #[test]
    fn append_windows_user_libs_suffixes_bare_name_only() {
        let cfg = LinkConfig {
            libs: vec!["Foo".to_string(), "Bar.lib".to_string()],
            paths: vec!["C:/libs".to_string()],
        };
        let mut cmd = Command::new("lld-link.exe");
        append_windows_user_libs(&mut cmd, &cfg);
        let rendered = format!("{cmd:?}");
        assert!(
            rendered.contains("/DEFAULTLIB:Foo.lib"),
            "a bare name must gain a .lib suffix; got: {rendered}"
        );
        assert!(
            rendered.contains("/DEFAULTLIB:Bar.lib") && !rendered.contains("Bar.lib.lib"),
            "a .lib name must pass verbatim; got: {rendered}"
        );
        assert!(
            rendered.contains("/LIBPATH:C:/libs"),
            "search dirs must become /LIBPATH:; got: {rendered}"
        );
    }

    /// Unix form: each lib becomes `-lName`, each dir `-LPath`.
    #[test]
    fn append_unix_user_libs_emits_dash_l_and_dash_capital_l() {
        let cfg = LinkConfig {
            libs: vec!["foo".to_string()],
            paths: vec!["/opt/lib".to_string()],
        };
        let mut cmd = Command::new("cc");
        append_unix_user_libs(&mut cmd, &cfg);
        let rendered = format!("{cmd:?}");
        assert!(
            rendered.contains("-lfoo"),
            "a lib must become -lfoo; got: {rendered}"
        );
        assert!(
            rendered.contains("-L/opt/lib"),
            "a search dir must become -L/opt/lib; got: {rendered}"
        );
    }
}
