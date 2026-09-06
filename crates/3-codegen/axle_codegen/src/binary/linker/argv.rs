//! The link command line, as a value.
//!
//! Both platforms assemble their arguments here and hand back a `Vec<OsString>`;
//! nothing in this module runs anything. That split is what lets the two
//! consumers differ — Unix spawns a `cc` driver with these arguments, Windows
//! passes the same vector to LLD in this process — without the *content* of the
//! line depending on which one is asking.
//!
//! It is also what keeps the line testable. The argument order carries
//! invariants no type can hold: `--as-needed` governs only what follows it, and
//! the four Axle archives must appear stdlib → runtime → reactor → tls or the
//! wrong `__rust_alloc` shim wins. A test can read a vector; it cannot read a
//! spawned process.
//!
//! Entry: the resolved inputs and the caller's `LinkConfig`. Exit: a complete
//! argument vector **without** the program name — the caller supplies that,
//! because on Unix it is the cc driver and on Windows it is LLD's own flavour.

use std::ffi::OsString;
use std::path::Path;

use inkwell::targets::RelocMode;

use super::flags::{
    elf_strip_flag, ENV_AXLE_DEBUG_INFO, LINKER_AS_NEEDED, LINKER_BUILD_ID_NONE,
    LINKER_DEAD_STRIP_MACOS, LINKER_DEBUG_PDB_WINDOWS, LINKER_EXCLUDE_LIBS_ALL, LINKER_GC_SECTIONS,
    LINKER_ICF_SAFE, LINKER_LIB_ADVAPI32, LINKER_LIB_BCRYPT, LINKER_LIB_KERNEL32,
    LINKER_LIB_MSVCRT, LINKER_LIB_NTDLL, LINKER_LIB_UCRT, LINKER_LIB_USER32, LINKER_LIB_USERENV,
    LINKER_LIB_VCRUNTIME, LINKER_LIB_WS2_32, LINKER_LTO_O2, LINKER_NOEXECSTACK, LINKER_NO_PIE,
    LINKER_NO_STATIC_CRT, LINKER_OPT_REF_ICF, LINKER_STRIP_MACOS, LINKER_SUBSYSTEM_CONSOLE,
};
use super::{LinkConfig, LinkInputs};
use crate::target::TargetSpec;

/// The `lld-link` command line for a Windows image.
pub(super) fn windows(inputs: &LinkInputs<'_>, link: &LinkConfig) -> Vec<OsString> {
    let mut argv: Vec<OsString> = Vec::new();
    push_inputs(&mut argv, inputs);
    argv.push(format!("/out:{}", inputs.output.display()).into());
    argv.push(LINKER_SUBSYSTEM_CONSOLE.into());
    argv.extend(LINKER_NO_STATIC_CRT.iter().map(OsString::from));
    // Dead-section elimination + identical-COFF-section folding, the
    // lld-link counterpart of the Unix `--gc-sections` + `--icf` pair.
    argv.push(LINKER_OPT_REF_ICF.into());

    // When the sentinel is set, ask lld-link to emit a sidecar `.pdb`
    // populated from the COFF public-symbol table. blondie's PDB
    // consumer then resolves sampled stack addresses to function names.
    // The PDB is a side file, so we only opt-in when the caller asked.
    if std::env::var_os(ENV_AXLE_DEBUG_INFO).is_some() {
        argv.push(LINKER_DEBUG_PDB_WINDOWS.into());
    }

    // Pulled in by Rust std and the runtime's OS bindings.
    for lib in [
        LINKER_LIB_KERNEL32,
        LINKER_LIB_NTDLL,
        LINKER_LIB_USER32,
        LINKER_LIB_WS2_32,
        LINKER_LIB_ADVAPI32,
        LINKER_LIB_USERENV,
        LINKER_LIB_UCRT,
        LINKER_LIB_MSVCRT,
        LINKER_LIB_VCRUNTIME,
        LINKER_LIB_BCRYPT,
    ] {
        argv.push(lib.into());
    }

    windows_user_libs(&mut argv, link);
    argv
}

/// The cc-driver command line for a Unix executable.
///
/// **Platform assumptions**: a glibc-style runtime environment — the cc driver
/// injects the `_start` entry point via `crt1.o`, and `pthread / dl / m / rt /
/// util` are available as shared libraries. Targets that diverge (musl-static,
/// no-libc embedded, alternative crts) need a wrapper substituting their own
/// startup files; Axle does not yet ship per-target crt selection.
pub(super) fn unix(
    target: &TargetSpec,
    inputs: &LinkInputs<'_>,
    reloc: RelocMode,
    extra_search_dir: Option<&Path>,
    link: &LinkConfig,
) -> Vec<OsString> {
    let mut argv: Vec<OsString> = Vec::new();
    if let Some(dir) = extra_search_dir {
        argv.push(format!("-B{}", dir.display()).into());
    }
    argv.push("-fuse-ld=lld".into());
    // Dead-code stripping: ld64 (Mach-O) rejects the GNU-ld spellings, so each
    // platform gets its own flag pair.
    if target.is_macos() {
        argv.push(LINKER_DEAD_STRIP_MACOS.into());
        argv.push(LINKER_STRIP_MACOS.into());
    } else {
        elf_flags(&mut argv, reloc);
    }
    push_inputs(&mut argv, inputs);
    argv.push("-o".into());
    argv.push(inputs.output.into());
    // pthread / dl / m / rt / util are usually pulled in transitively by libc
    // on glibc, but Rust std references them directly — keep them explicit so
    // musl / static glibc setups also work, with the caveat that musl may not
    // ship `-lrt` / `-lutil` as separate libraries (their symbols are folded
    // into libc itself). Until we add per-target lib lists, musl users may need
    // to wrap with `clang -static-libgcc` and skip this codepath.
    for lib in ["-lpthread", "-ldl", "-lm", "-lrt", "-lutil"] {
        argv.push(lib.into());
    }

    unix_user_libs(&mut argv, link);
    argv
}

/// The ELF-only half of the Unix line, split out because the Mach-O branch
/// shares none of it and the caller reads better as two named halves.
fn elf_flags(argv: &mut Vec<OsString>, reloc: RelocMode) {
    // A static-reloc final executable is position-*dependent*: ask the driver
    // for a non-PIE image so the absolute relocations that machine emitted
    // match the link. Emitted for ELF only; a PIC build (the default, and every
    // relocatable artefact) omits it and links a PIE. `--pie` forces `reloc`
    // back to `PIC` upstream.
    if matches!(reloc, RelocMode::Static) {
        argv.push(LINKER_NO_PIE.into());
    }
    // Drop the build-id note so the linked image is byte-reproducible, the
    // linker-stage complement of the generic target CPU.
    argv.push(LINKER_BUILD_ID_NONE.into());
    // `--as-needed` before any `-l`: it only governs libraries that follow it
    // on the link line, so placing it ahead of the object files drops
    // `DT_NEEDED` entries for the staticlibs and system `-l` libs whose symbols
    // the binary never references.
    argv.push(LINKER_AS_NEEDED.into());
    argv.push(LINKER_NOEXECSTACK.into());
    // Keep the C staticlibs' symbols out of the dynamic symbol table.
    argv.push(LINKER_EXCLUDE_LIBS_ALL.into());
    argv.push(LINKER_GC_SECTIONS.into());
    // Strip everything by default (`--strip-all`); keep `.symtab`
    // (`--strip-debug`) only when a profile run set `AXLE_DEBUG_INFO`.
    argv.push(elf_strip_flag(std::env::var_os(ENV_AXLE_DEBUG_INFO).is_some()).into());
    // RELR relative relocations (`-z pack-relative-relocs`) are deliberately not
    // emitted: they need a glibc ≥ 2.36 loader on the target, below Axle's
    // supported floor.
    //
    // Identical Code Folding + link-time merge complement the pass-level
    // `mergefunc` (rationale on the `flags::` consts).
    argv.push(LINKER_ICF_SAFE.into());
    argv.push(LINKER_LTO_O2.into());
}

/// The objects and the four Axle archives, in the one order that links.
///
/// Written once for both platforms rather than twice: the ordering rationale is
/// on [`LinkInputs::axle_tls`], and two copies of it are two places for a
/// refactor to reorder one and not the other.
fn push_inputs(argv: &mut Vec<OsString>, inputs: &LinkInputs<'_>) {
    argv.extend(inputs.objects.iter().map(OsString::from));
    argv.push(inputs.axle_stdlib.into());
    argv.push(inputs.axle_runtime.into());
    // Both after the runtime — see `LinkInputs::axle_tls`.
    argv.push(inputs.axle_reactor.into());
    argv.push(inputs.axle_tls.into());
}

/// `/LIBPATH:` for each search directory and `/DEFAULTLIB:` for each user
/// library. A name already ending in `.lib` is passed verbatim, otherwise
/// `.lib` is appended.
fn windows_user_libs(argv: &mut Vec<OsString>, link: &LinkConfig) {
    for dir in &link.paths {
        argv.push(format!("/LIBPATH:{dir}").into());
    }
    for lib in &link.libs {
        if lib.ends_with(".lib") {
            argv.push(format!("/DEFAULTLIB:{lib}").into());
        } else {
            argv.push(format!("/DEFAULTLIB:{lib}.lib").into());
        }
    }
}

/// `-L` for each search directory and `-l` for each user library.
fn unix_user_libs(argv: &mut Vec<OsString>, link: &LinkConfig) {
    for dir in &link.paths {
        argv.push(format!("-L{dir}").into());
    }
    for lib in &link.libs {
        argv.push(format!("-l{lib}").into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{Arch, Platform};
    use std::path::PathBuf;

    /// The argument vector as one string, which is what every assertion below
    /// reads. Substring and offset checks over the joined line are how an
    /// *ordering* invariant is asserted at all — the vector's element
    /// boundaries carry none of them.
    fn render(argv: &[OsString]) -> String {
        argv.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn linux_x86_64() -> TargetSpec {
        TargetSpec::new(Platform::Linux, Arch::X86_64)
    }

    /// Unix inputs over fixed paths, so the flag-emission branches (`-no-pie`,
    /// `--build-id=none`) can be asserted without linking anything.
    fn render_unix(target: &TargetSpec, reloc: RelocMode, link: &LinkConfig) -> String {
        let obj = vec![PathBuf::from("/tmp/module.o")];
        let out = PathBuf::from("/tmp/prog");
        let inputs = LinkInputs {
            objects: &obj,
            output: &out,
            axle_stdlib: "libaxle_stdlib.a",
            axle_runtime: "libaxle_runtime.a",
            axle_reactor: "libaxle_reactor.a",
            axle_tls: "libaxle_tls.a",
        };
        render(&unix(target, &inputs, reloc, None, link))
    }

    /// The Windows counterpart, over the `.lib` spellings that platform uses.
    fn render_windows(link: &LinkConfig) -> String {
        let obj = vec![PathBuf::from("C:/tmp/module.obj")];
        let out = PathBuf::from("C:/tmp/prog.exe");
        let inputs = LinkInputs {
            objects: &obj,
            output: &out,
            axle_stdlib: "libaxle_stdlib.lib",
            axle_runtime: "libaxle_runtime.lib",
            axle_reactor: "libaxle_reactor.lib",
            axle_tls: "libaxle_tls.lib",
        };
        render(&windows(&inputs, link))
    }

    /// The four Axle archives reach the linker in one order, and it is the only
    /// correct one.
    ///
    /// Each is a Rust `staticlib`, so each defines `__rust_alloc` and the
    /// `__rdl_alloc` family behind it. The linker satisfies the reference from
    /// the **first** archive on the line that defines it and never pulls the
    /// others' copy: `axle_stdlib` and `axle_runtime` route theirs to the
    /// runtime's allocator, `axle_tls` — built without it — routes to std's
    /// default. Ahead of the other two it therefore reinstalls the system
    /// allocator for the whole process, with no diagnostic and a program that
    /// runs.
    ///
    /// The order is stated in a comment beside `push_inputs`; a comment is not
    /// a gate, and this is what a refactor that reorders them has to survive.
    /// Asserted on both platform renderers, because the two assemble their
    /// lines independently and a fix applied to one is not applied to the other.
    fn assert_archive_order(rendered: &str, what: &str) {
        let at = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("{what}: {needle} missing from: {rendered}"))
        };
        let objects = at("module.o");
        let stdlib = at("axle_stdlib");
        let runtime = at("axle_runtime");
        let tls = at("axle_tls");
        assert!(
            objects < stdlib,
            "{what}: the user objects must precede the archives"
        );
        assert!(
            stdlib < runtime && runtime < tls,
            "{what}: axle_tls must come last, or its __rust_alloc shim reinstalls the system allocator: {rendered}"
        );
    }

    #[test]
    fn test_unix_argv_puts_axle_tls_last() {
        assert_archive_order(
            &render_unix(&linux_x86_64(), RelocMode::PIC, &LinkConfig::default()),
            "unix",
        );
    }

    #[test]
    fn test_windows_argv_puts_axle_tls_last() {
        assert_archive_order(&render_windows(&LinkConfig::default()), "windows");
    }

    /// Windows form: a bare name gains a `.lib` suffix, a name that already
    /// ends in `.lib` passes verbatim, and a search dir becomes `/LIBPATH:`.
    #[test]
    fn test_windows_argv_suffixes_a_bare_user_lib_name_only() {
        let cfg = LinkConfig {
            libs: vec!["Foo".to_string(), "Bar.lib".to_string()],
            paths: vec!["C:/libs".to_string()],
        };
        let rendered = render_windows(&cfg);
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
    fn test_unix_argv_emits_dash_l_and_dash_capital_l_for_user_libs() {
        let cfg = LinkConfig {
            libs: vec!["foo".to_string()],
            paths: vec!["/opt/lib".to_string()],
        };
        let rendered = render_unix(&linux_x86_64(), RelocMode::PIC, &cfg);
        assert!(
            rendered.contains("-lfoo"),
            "a lib must become -lfoo; got: {rendered}"
        );
        assert!(
            rendered.contains("-L/opt/lib"),
            "a search dir must become -L/opt/lib; got: {rendered}"
        );
    }

    /// A static-reloc final ELF executable must carry `-no-pie` so the linker
    /// emits a position-dependent image matching the absolute relocations.
    #[test]
    fn test_unix_argv_static_reloc_emits_no_pie() {
        let rendered = render_unix(&linux_x86_64(), RelocMode::Static, &LinkConfig::default());
        assert!(
            rendered.contains("-no-pie"),
            "a Static ELF link must pass -no-pie; got: {rendered}"
        );
    }

    /// The default PIC build (relocatable objects, PIE executables) must never
    /// carry `-no-pie`.
    #[test]
    fn test_unix_argv_pic_reloc_omits_no_pie() {
        let rendered = render_unix(&linux_x86_64(), RelocMode::PIC, &LinkConfig::default());
        assert!(
            !rendered.contains("-no-pie"),
            "a PIC ELF link must not pass -no-pie; got: {rendered}"
        );
    }

    /// Every ELF link carries `--build-id=none` for reproducibility.
    #[test]
    fn test_unix_argv_elf_emits_build_id_none() {
        let rendered = render_unix(&linux_x86_64(), RelocMode::PIC, &LinkConfig::default());
        assert!(
            rendered.contains("--build-id=none"),
            "an ELF link must pass --build-id=none; got: {rendered}"
        );
    }

    /// macOS (ld64) never takes the ELF flags — even under a Static reloc it
    /// gets neither `-no-pie` (a GNU-ld spelling ld64 rejects) nor the GNU
    /// `--build-id=none`.
    #[test]
    fn test_unix_argv_macos_omits_elf_flags() {
        let target = TargetSpec::new(Platform::MacOs, Arch::X86_64);
        let rendered = render_unix(&target, RelocMode::Static, &LinkConfig::default());
        assert!(
            !rendered.contains("-no-pie"),
            "macOS must never pass -no-pie; got: {rendered}"
        );
        assert!(
            !rendered.contains("--build-id=none"),
            "macOS must never pass the GNU --build-id=none; got: {rendered}"
        );
    }

    /// `--as-needed` only governs libraries that follow it, so it must be
    /// emitted before every `-l<lib>` (system and user) on the link line —
    /// otherwise it drops nothing and the flag is inert.
    #[test]
    fn test_unix_argv_places_as_needed_before_every_dash_l() {
        let link = LinkConfig {
            libs: vec!["SDL2".to_string()],
            paths: vec![],
        };
        let rendered = render_unix(&linux_x86_64(), RelocMode::PIC, &link);
        let as_needed = rendered
            .find("--as-needed")
            .expect("--as-needed must be present on the ELF link line");
        let sys_lib = rendered
            .find("-lpthread")
            .expect("system -l libs must be present");
        let user_lib = rendered
            .find("-lSDL2")
            .expect("user -l libs must be present");
        assert!(
            as_needed < sys_lib && as_needed < user_lib,
            "--as-needed must precede every -l entry; got: {rendered}"
        );
        assert!(
            rendered.contains("-Wl,-z,noexecstack"),
            "noexecstack hardening flag must be present; got: {rendered}"
        );
        assert!(
            rendered.contains("--exclude-libs,ALL"),
            "exclude-libs,ALL must be present; got: {rendered}"
        );
    }

    /// The Windows line must emit `/OPT:REF,ICF` explicitly so dead sections
    /// are dropped and identical COFF sections folded.
    #[test]
    fn test_windows_argv_emits_opt_ref_icf() {
        let rendered = render_windows(&LinkConfig::default());
        assert!(
            rendered.contains("/OPT:REF,ICF"),
            "/OPT:REF,ICF must be present on the lld-link line; got: {rendered}"
        );
    }

    /// The static CRT is refused by name on every Windows line. The archives
    /// are compiled `+crt-static` and each of their objects asks for it; two
    /// CRTs in one image is two heaps, and a block allocated through one and
    /// freed through the other is a corruption nothing reports.
    #[test]
    fn test_windows_argv_refuses_the_static_crt() {
        let rendered = render_windows(&LinkConfig::default());
        for lib in ["libcmt.lib", "libucrt.lib", "libvcruntime.lib"] {
            assert!(
                rendered.contains(&format!("/NODEFAULTLIB:{lib}")),
                "{lib} must be refused by name; got: {rendered}"
            );
        }
    }

    /// And no `/ENTRY` is named, so the image is entered through the CRT's own
    /// startup — which is what runs `atexit` and flushes buffered output.
    #[test]
    fn test_windows_argv_names_no_entry_point() {
        let rendered = render_windows(&LinkConfig::default());
        assert!(
            !rendered.contains("/ENTRY"),
            "naming an entry point skips the CRT's startup and its teardown; got: {rendered}"
        );
    }
}
