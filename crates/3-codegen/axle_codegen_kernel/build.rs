//! Compiles the C++ shim over LLD's library entry point and puts LLD's own
//! archives on this crate's link line.
//!
//! The compiler links LLD rather than spawning it, so `lld-link.exe` no longer
//! has to be on a user's `PATH`. That costs one C++ translation unit — the
//! smallest thing that can hold `lld::lldMain`, whose signature is C++ and
//! cannot cross an `extern "C"` boundary as it stands.
//!
//! Two settings are matched to LLVM's own build rather than chosen:
//!
//! * the C runtime. The LLVM 21 Windows release is built `/MT`, which is why
//!   `.cargo/config.toml` forces `+crt-static` for the whole target. A shim
//!   compiled `/MD` beside `/MT` archives is two heaps in one process, and a
//!   string allocated by one and freed by the other is a corruption nothing
//!   reports.
//! * the C++ standard. LLVM 21's headers require C++17.
//!
//! A missing archive fails here, loudly, naming what carries it — the
//! alternative is a page of unresolved C++ symbols at the final link, which
//! names the mangled `lld::lldMain` and not the thing to install.

use std::path::{Path, PathBuf};

/// The environment variable `llvm-sys` already reads to find LLVM; this crate
/// reads the same one so the shim and the rest of the compiler can never be
/// built against two different LLVM trees.
const PREFIX_ENV: &str = "LLVM_SYS_211_PREFIX";

/// Where a static libxml2 lives, for the platforms whose LLVM release does not
/// bundle one. See [`require_libxml2`].
const LIBXML2_ENV: &str = "AXLE_LIBXML2_LIB_DIR";

/// LLD's own archives. `lldCommon` carries the driver-independent half —
/// diagnostics, memory, the `lldMain` entry itself — and `lldCOFF` the Windows
/// linker. A second flavour is one more entry here and one more `LLD_HAS_DRIVER`
/// in the shim.
const LLD_LIBS: &[&str] = &["lldCOFF", "lldCommon"];

/// LLVM archives LLD needs that `llvm-sys` does not already put on the line.
///
/// `llvm-sys` links what *inkwell* asks for, which is IR construction and the
/// two code generators. The COFF linker additionally reads and writes PDBs and
/// parses `link.exe`-shaped options — libraries no IR builder ever names.
const LLVM_EXTRA_LIBS: &[&str] = &["LLVMWindowsDriver", "LLVMDebugInfoPDB", "LLVMDebugInfoMSF"];

fn main() {
    println!("cargo:rerun-if-changed=lld_shim.cpp");
    println!("cargo:rerun-if-env-changed={PREFIX_ENV}");
    println!("cargo:rerun-if-env-changed={LIBXML2_ENV}");

    let prefix = PathBuf::from(std::env::var(PREFIX_ENV).unwrap_or_else(|_| {
        panic!(
            "{PREFIX_ENV} is not set. It points at an LLVM 21 install root, and \
             this crate needs its headers and LLD's archives — the same variable \
             llvm-sys reads. See docs/src/getting-started/build.md."
        )
    }));
    let lib_dir = prefix.join("lib");
    require_lld_archives(&lib_dir);

    let mut shim = cc::Build::new();
    shim.cpp(true)
        .std("c++17")
        .file("lld_shim.cpp")
        .include(prefix.join("include"))
        // `cc` is told the target's own crt-static feature, so this follows
        // `.cargo/config.toml` rather than restating it and being able to
        // disagree with it.
        .static_crt(
            std::env::var("CARGO_CFG_TARGET_FEATURE")
                .unwrap_or_default()
                .split(',')
                .any(|f| f == "crt-static"),
        );
    // The shim's `catch (...)` is the boundary that keeps a C++ exception out
    // of Rust, and it needs an exception model to mean that. `cl.exe` compiles
    // the handler without unwind semantics and only warns (C4530); `clang-cl`,
    // which the cross build drives, refuses `try` outright. `/EHsc` is the
    // model both accept, and the one under which `catch (...)` catches C++
    // throws and not SEH faults. Its `c` half additionally assumes an
    // `extern "C"` function never throws, which costs nothing here — every
    // symbol the `try` reaches (`lld::lldMain`, `llvm::nulls`, the report
    // stream) has C++ linkage. The flag is keyed on the compiler `cc`
    // resolved rather than on the target: a GNU-style driver enables C++
    // exceptions by default and would read `/EHsc` as an input file.
    if shim.get_compiler().is_like_msvc() {
        shim.flag("/EHsc");
    }
    shim.compile("axle_lld_shim");

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    for lib in LLD_LIBS.iter().chain(LLVM_EXTRA_LIBS) {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    for lib in system_libs(&target_os) {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
    link_libxml2(&target_os);
}

/// Put libxml2 on the line, because linking LLD is what makes it necessary.
///
/// `lldCOFF` names `WindowsManifestMerger` — the machinery behind `lld-link
/// /manifest` — whose implementation `llvm-sys` already carries and which is
/// built against libxml2. Nothing referenced it before, so its absence never
/// showed: `SETUP-WINDOWS.md` has the reader create a **zero-member**
/// `libxml2s.lib`, which satisfies `llvm-config --system-libs`' existence check
/// and defines nothing. Referencing the merger turns that stub from harmless
/// into sixteen undefined `xml*` symbols.
///
/// Only the Windows release has that gap. Elsewhere libxml2 is a system
/// library the LLVM packages depend on, and `llvm-config --system-libs` already
/// puts it on the line through `llvm-sys` — so there is nothing to add and
/// nothing to ask for.
///
/// The path is named through a variable rather than searched for: a build that
/// silently found some other libxml2 would answer a manifest question with a
/// different library's parser.
///
/// # What is checked, and why it is the archive and not the variable
///
/// `.cargo/config.toml` sets [`LIBXML2_ENV`] for every build in this
/// repository, so "is the variable set" is a question that always answers yes
/// and a guard asking it can never fire. What varies between machines is
/// whether the archive is *at* the path the variable names — vcpkg installed
/// somewhere else, or not installed at all.
///
/// Left as a variable test, the build emits a link-search for a directory that
/// does not exist and rustc reports `could not find native static library
/// 'libxml2', perhaps an -L flag is missing?` — a message that names neither
/// the variable, nor the path it tried, nor the step that produces the file.
/// The refusal below names all three, which is the whole reason a build script
/// checks this at all rather than leaving it to the linker.
fn link_libxml2(target_os: &str) {
    if target_os != "windows" {
        return;
    }
    let dir = std::env::var(LIBXML2_ENV).unwrap_or_default();
    let archive = Path::new(&dir).join(LIBXML2_ARCHIVE);
    if !archive.is_file() {
        panic!(
            "Linking LLD pulls LLVM's manifest merger, which is built against \
             libxml2, and the Windows LLVM release ships none — only the \
             zero-member `libxml2s.lib` stub, which defines nothing.\n\n\
             {LIBXML2_ENV} = {dir:?}\n\
             looked for  = {archive}\n\n\
             Install one — `vcpkg install libxml2:x64-windows-static` — and \
             point {LIBXML2_ENV} at its `lib` directory. \
             `.cargo/config.toml` sets it for this repository; see \
             SETUP-WINDOWS.md §3.",
            dir = dir,
            archive = archive.display(),
        );
    }
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-lib=static=libxml2");
    // A *static* libxml2 carries none of its own dependencies: whoever links it
    // must name them too. Which ones exist depends on the features it was built
    // with, so each is linked only when it is actually there — naming an absent
    // one fails the link over a library nothing needed.
    for companion in LIBXML2_COMPANIONS {
        if Path::new(&dir).join(format!("{companion}.lib")).is_file() {
            println!("cargo:rustc-link-lib=static={companion}");
        }
    }
}

/// The file [`link_libxml2`] requires at [`LIBXML2_ENV`], under the name vcpkg
/// gives it. It is the archive `cargo:rustc-link-lib=static=libxml2` resolves
/// to on MSVC, so checking for this name is checking for the thing the linker
/// will look for and not for a proxy.
const LIBXML2_ARCHIVE: &str = "libxml2.lib";

/// The archives a static libxml2 leans on, under the names vcpkg gives them:
/// character-set conversion and the zlib it reads compressed input through.
const LIBXML2_COMPANIONS: &[&str] = &["iconv", "charset", "zs"];

/// The OS libraries LLD reaches for, beyond what the compiler already links.
///
/// `bcrypt` carries `BCryptGenRandom`, which LLD uses to seed the build id it
/// stamps into a PE image. Nothing else in the compiler names it, so it is not
/// already on the line.
fn system_libs(target_os: &str) -> &'static [&'static str] {
    if target_os == "windows" {
        &["bcrypt"]
    } else {
        &[]
    }
}

/// Fail with what carries the archive rather than with a mangled C++ symbol.
///
/// The archives are named differently on the platforms LLVM ships for, so both
/// spellings are accepted and only their absence is an error.
fn require_lld_archives(lib_dir: &Path) {
    for lib in LLD_LIBS {
        let msvc = lib_dir.join(format!("{lib}.lib"));
        let unix = lib_dir.join(format!("lib{lib}.a"));
        if msvc.is_file() || unix.is_file() {
            continue;
        }
        panic!(
            "neither {} nor {} exists. LLD's development archives are a separate \
             package from LLVM's: `liblld-21-dev` on Debian/Ubuntu, and part of \
             the clang+llvm tarball on Windows and macOS.",
            msvc.display(),
            unix.display()
        );
    }
}
