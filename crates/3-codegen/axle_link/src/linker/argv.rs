//! The link command line, as a value.
//!
//! Both platforms assemble their arguments here as a `Vec<OsString>` and run
//! nothing, so the *content* of the line does not depend on its consumer: Unix
//! spawns a `cc` driver with it, Windows passes it to LLD in this process.
//!
//! It also keeps the line testable. The order carries invariants no type can
//! hold: `--as-needed` governs only what follows it, and the four Axle archives
//! must appear stdlib → runtime → reactor → tls or the wrong `__rust_alloc`
//! shim wins.
//!
//! Entry: the resolved inputs and the caller's `LinkConfig`. Exit: a complete
//! argument vector **without** the program name — the caller supplies that,
//! because on Unix it is the cc driver and on Windows it is LLD's own flavour.

use std::ffi::OsString;
use std::path::Path;

use axle_common::relocation::Reloc;

use super::flags::{
    SymbolRetention, LINKER_AS_NEEDED, LINKER_BUILD_ID_NONE, LINKER_DEAD_STRIP_MACOS,
    LINKER_DEBUG_PDB_WINDOWS, LINKER_DEFAULTLIB, LINKER_EXCLUDE_LIBS_ALL, LINKER_GC_SECTIONS,
    LINKER_ICF_SAFE, LINKER_LIBPATH, LINKER_LTO_O2, LINKER_NOEXECSTACK, LINKER_NO_PIE,
    LINKER_NO_STATIC_CRT, LINKER_OPT_REF_ICF, LINKER_STRIP_MACOS, LINKER_SUBSYSTEM_CONSOLE,
};
use super::{LinkConfig, LinkInputs};
use crate::system_libs::{SystemLibs, WINDOWS_SYSTEM_LIBS};
use axle_common::target::Target;

/// The `lld-link` command line for a Windows image.
pub(super) fn windows(
    inputs: &LinkInputs<'_>,
    link: &LinkConfig,
    system: &SystemLibs,
) -> Vec<OsString> {
    let mut argv: Vec<OsString> = Vec::new();
    push_inputs(&mut argv, inputs);
    argv.push(format!("/out:{}", inputs.output.display()).into());
    argv.push(LINKER_SUBSYSTEM_CONSOLE.into());
    argv.extend(LINKER_NO_STATIC_CRT.iter().map(OsString::from));
    // Dead-section elimination + identical-COFF-section folding, the
    // lld-link counterpart of the Unix `--gc-sections` + `--icf` pair.
    argv.push(LINKER_OPT_REF_ICF.into());

    // The sidecar `.pdb` is how blondie resolves sampled addresses to function
    // names; it is a side file, so only a profile run asks for it.
    if inputs.symbols == SymbolRetention::Keep {
        argv.push(LINKER_DEBUG_PDB_WINDOWS.into());
    }

    for lib in &WINDOWS_SYSTEM_LIBS {
        argv.push(format!("{LINKER_DEFAULTLIB}{}", lib.file).into());
    }

    windows_user_libs(&mut argv, link);
    // After the user's directories: a library the project ships beside itself
    // is found before the system's.
    for dir in &system.dirs {
        argv.push(format!("{LINKER_LIBPATH}{}", dir.display()).into());
    }
    argv
}

/// The cc-driver command line for a Unix executable.
///
/// **Platform assumptions**: a glibc-style runtime — the cc driver injects
/// `_start` via `crt1.o`, and `pthread / dl / m / rt / util` are available as
/// shared libraries. Targets that diverge (musl-static, no-libc embedded,
/// alternative crts) need a wrapper substituting their own startup files;
/// there is no per-target crt selection.
pub(super) fn unix(
    target: &Target,
    inputs: &LinkInputs<'_>,
    reloc: Reloc,
    extra_search_dir: Option<&Path>,
    link: &LinkConfig,
) -> Vec<OsString> {
    let mut argv: Vec<OsString> = Vec::new();
    if let Some(dir) = extra_search_dir {
        argv.push(format!("-B{}", dir.display()).into());
    }
    argv.push("-fuse-ld=lld".into());
    // ld64 (Mach-O) rejects the GNU-ld dead-code-stripping spellings.
    if target.is_macos() {
        argv.push(LINKER_DEAD_STRIP_MACOS.into());
        argv.push(LINKER_STRIP_MACOS.into());
    } else {
        elf_flags(&mut argv, reloc, inputs.symbols);
    }
    push_inputs(&mut argv, inputs);
    argv.push("-o".into());
    argv.push(inputs.output.into());
    // Rust std references these directly though glibc pulls them in
    // transitively; explicit keeps musl / static glibc setups linking (musl
    // folds `-lrt` / `-lutil` into libc and may need `-static-libgcc`).
    for lib in ["-lpthread", "-ldl", "-lm", "-lrt", "-lutil"] {
        argv.push(lib.into());
    }

    unix_user_libs(&mut argv, link);
    argv
}

/// The ELF-only half of the Unix line; the Mach-O branch shares none of it.
fn elf_flags(argv: &mut Vec<OsString>, reloc: Reloc, symbols: SymbolRetention) {
    // A static-reloc executable is position-dependent: the non-PIE image
    // matches its absolute relocations. A PIC build links a PIE, and `--pie`
    // forces `reloc` back to `PIC`.
    if matches!(reloc, Reloc::Static) {
        argv.push(LINKER_NO_PIE.into());
    }
    // Byte-reproducible image, the linker-stage complement of the generic
    // target CPU.
    argv.push(LINKER_BUILD_ID_NONE.into());
    // Before any `-l` and the objects: it governs only what follows, so this
    // drops `DT_NEEDED` entries for every system `-l` lib the binary never
    // references.
    argv.push(LINKER_AS_NEEDED.into());
    argv.push(LINKER_NOEXECSTACK.into());
    // Keep the C staticlibs' symbols out of the dynamic symbol table.
    argv.push(LINKER_EXCLUDE_LIBS_ALL.into());
    argv.push(LINKER_GC_SECTIONS.into());
    argv.push(symbols.elf_strip_flag().into());
    // RELR relocations (`-z pack-relative-relocs`) are not emitted: they need a
    // glibc ≥ 2.36 loader, above the supported floor.
    //
    // ICF and link-time merge complement the pass-level `mergefunc`.
    argv.push(LINKER_ICF_SAFE.into());
    argv.push(LINKER_LTO_O2.into());
}

/// The objects and the four Axle archives, in the one order that links; the
/// rationale is on [`LinkInputs::axle_tls`]. Shared by both platforms so a
/// refactor cannot reorder one and not the other.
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
        argv.push(format!("{LINKER_LIBPATH}{dir}").into());
    }
    for lib in &link.libs {
        if lib.ends_with(".lib") {
            argv.push(format!("{LINKER_DEFAULTLIB}{lib}").into());
        } else {
            argv.push(format!("{LINKER_DEFAULTLIB}{lib}.lib").into());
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
    use std::path::PathBuf;

    use super::*;
    use crate::system_libs::SystemLibSource;
    use axle_common::target::{Arch, Platform};

    /// The argument vector as one string: substring offsets over the joined
    /// line are how an ordering invariant is asserted.
    fn render(argv: &[OsString]) -> String {
        argv.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn linux_x86_64() -> Target {
        Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        }
    }

    /// Unix inputs over fixed paths, so the flag-emission branches (`-no-pie`,
    /// `--build-id=none`) can be asserted without linking anything.
    fn render_unix(target: &Target, reloc: Reloc, link: &LinkConfig) -> String {
        let obj = vec![PathBuf::from("/tmp/module.o")];
        let out = PathBuf::from("/tmp/prog");
        let inputs = LinkInputs {
            objects: &obj,
            output: &out,
            symbols: SymbolRetention::Strip,
            axle_stdlib: "libaxle_stdlib.a",
            axle_runtime: "libaxle_runtime.a",
            axle_reactor: "libaxle_reactor.a",
            axle_tls: "libaxle_tls.a",
        };
        render(&unix(target, &inputs, reloc, None, link))
    }

    /// A link whose system libraries the linker finds by itself.
    fn searched_by_the_linker() -> SystemLibs {
        SystemLibs {
            source: SystemLibSource::Linker,
            dirs: Vec::new(),
        }
    }

    /// A sysroot's directories reach the line as search paths, after the
    /// user's own, and every system library is asked for by name.
    #[test]
    fn test_windows_argv_searches_a_sysroot_after_the_user_directories() {
        let obj = vec![PathBuf::from("C:/tmp/module.obj")];
        let out = PathBuf::from("C:/tmp/prog.exe");
        let inputs = LinkInputs {
            objects: &obj,
            output: &out,
            symbols: SymbolRetention::Strip,
            axle_stdlib: "libaxle_stdlib.lib",
            axle_runtime: "libaxle_runtime.lib",
            axle_reactor: "libaxle_reactor.lib",
            axle_tls: "libaxle_tls.lib",
        };
        let link = LinkConfig {
            libs: Vec::new(),
            paths: vec!["C:/project/libs".to_string()],
        };
        let sysroot = SystemLibs {
            source: SystemLibSource::Managed,
            dirs: vec![PathBuf::from("C:/sysroot/crt/lib/x86_64")],
        };

        let rendered = render(&windows(&inputs, &link, &sysroot));

        let user = rendered
            .find("/LIBPATH:C:/project/libs")
            .expect("the user's directory is on the line");
        let system = rendered
            .find("/LIBPATH:C:/sysroot/crt/lib/x86_64")
            .expect("the sysroot's directory is on the line");
        assert!(user < system, "{rendered}");
        for lib in &WINDOWS_SYSTEM_LIBS {
            assert!(
                rendered.contains(&format!("/DEFAULTLIB:{}", lib.file)),
                "{} is not asked for; got: {rendered}",
                lib.file
            );
        }
    }

    /// The Windows counterpart, over the `.lib` spellings that platform uses.
    fn render_windows(link: &LinkConfig) -> String {
        let obj = vec![PathBuf::from("C:/tmp/module.obj")];
        let out = PathBuf::from("C:/tmp/prog.exe");
        let inputs = LinkInputs {
            objects: &obj,
            output: &out,
            symbols: SymbolRetention::Strip,
            axle_stdlib: "libaxle_stdlib.lib",
            axle_runtime: "libaxle_runtime.lib",
            axle_reactor: "libaxle_reactor.lib",
            axle_tls: "libaxle_tls.lib",
        };
        render(&windows(&inputs, link, &searched_by_the_linker()))
    }

    /// The four Axle archives reach the linker in the one correct order.
    ///
    /// Each is a Rust `staticlib` defining `__rust_alloc` and the `__rdl_alloc`
    /// family, and the linker takes the reference from the **first** archive
    /// that defines it. `axle_stdlib` and `axle_runtime` route theirs to the
    /// runtime's allocator, `axle_tls` and `axle_reactor` route to std's
    /// default; ahead of the runtime they reinstall the system allocator for the
    /// whole process, with no diagnostic. Asserted on both renderers.
    fn assert_archive_order(rendered: &str, what: &str) {
        let at = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("{what}: {needle} missing from: {rendered}"))
        };
        let objects = at("module.o");
        let stdlib = at("axle_stdlib");
        let runtime = at("axle_runtime");
        let reactor = at("axle_reactor");
        let tls = at("axle_tls");
        assert!(
            objects < stdlib,
            "{what}: the user objects must precede the archives"
        );
        assert!(
            stdlib < runtime && runtime < reactor,
            "{what}: axle_reactor must follow axle_runtime, or its __rust_alloc shim reinstalls the system allocator: {rendered}"
        );
        assert!(
            reactor < tls,
            "{what}: axle_tls must come last, or its __rust_alloc shim reinstalls the system allocator: {rendered}"
        );
    }

    #[test]
    fn test_unix_argv_puts_axle_reactor_before_tls_and_tls_last() {
        assert_archive_order(
            &render_unix(&linux_x86_64(), Reloc::Pic, &LinkConfig::default()),
            "unix",
        );
    }

    #[test]
    fn test_windows_argv_puts_axle_reactor_before_tls_and_tls_last() {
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
        let rendered = render_unix(&linux_x86_64(), Reloc::Pic, &cfg);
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
        let rendered = render_unix(&linux_x86_64(), Reloc::Static, &LinkConfig::default());
        assert!(
            rendered.contains("-no-pie"),
            "a Static ELF link must pass -no-pie; got: {rendered}"
        );
    }

    /// The default PIC build (relocatable objects, PIE executables) must never
    /// carry `-no-pie`.
    #[test]
    fn test_unix_argv_pic_reloc_omits_no_pie() {
        let rendered = render_unix(&linux_x86_64(), Reloc::Pic, &LinkConfig::default());
        assert!(
            !rendered.contains("-no-pie"),
            "a PIC ELF link must not pass -no-pie; got: {rendered}"
        );
    }

    /// Every ELF link carries `--build-id=none` for reproducibility.
    #[test]
    fn test_unix_argv_elf_emits_build_id_none() {
        let rendered = render_unix(&linux_x86_64(), Reloc::Pic, &LinkConfig::default());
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
        let target = Target {
            os: Platform::MacOs,
            arch: Arch::X86_64,
        };
        let rendered = render_unix(&target, Reloc::Static, &LinkConfig::default());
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
        let rendered = render_unix(&linux_x86_64(), Reloc::Pic, &link);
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
