//! Compiles the C++ shims — over LLD's library entry point, over LLVM's
//! linker by need and over LLVM's feature table — and puts LLD's own archives on this crate's link line.
//!
//! The compiler links LLD rather than spawning it, so `lld-link.exe` need not
//! be on a user's `PATH`. That costs one C++ translation unit — the
//! smallest thing that can hold `lld::lldMain`, whose signature is C++ and
//! cannot cross an `extern "C"` boundary as it stands. `link_shim.cpp` is the
//! second, for the same reason: `Linker::LinkOnlyNeeded` and lazy bitcode
//! loading have no C API. `feature_shim.cpp` is the third: the features a
//! backend defines sit in a table that LLVM's C API never exposes.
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
//!
//! No libxml2 is linked, on any platform, and nobody installs one. The shim
//! defines LLVM's manifest merger the way LLVM does when built without it; the
//! one file the Windows LLVM release still asks for by name is written here.
//!
//! The target is read through `Target::of_cargo_build_env`, the door the
//! runtime and stdlib build scripts use, and an unset variable stops the build:
//! answering it with "not Windows" would drop `bcrypt` and the libxml2 stub and
//! move the failure to an unresolved symbol at the final link.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use axle_common::target::{Platform, Target};

/// The environment variable `llvm-sys` already reads to find LLVM; this crate
/// reads the same one so the shim and the rest of the compiler can never be
/// built against two different LLVM trees.
const PREFIX_ENV: &str = "LLVM_SYS_211_PREFIX";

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
    println!("cargo:rerun-if-changed=link_shim.cpp");
    println!("cargo:rerun-if-changed=feature_shim.cpp");
    println!("cargo:rerun-if-env-changed={PREFIX_ENV}");

    let prefix = PathBuf::from(env::var(PREFIX_ENV).unwrap_or_else(|_| {
        panic!(
            "{PREFIX_ENV} is not set. It points at an LLVM 21 install root, and \
             this crate needs its headers and LLD's archives — the same variable \
             llvm-sys reads. See docs/public/getting-started/build.md."
        )
    }));
    let lib_dir = prefix.join("lib");
    require_lld_archives(&lib_dir);

    let mut shim = cc::Build::new();
    shim.cpp(true)
        .std("c++17")
        .file("lld_shim.cpp")
        .file("link_shim.cpp")
        .file("feature_shim.cpp")
        .include(prefix.join("include"))
        // `cc` is told the target's own crt-static feature, so this follows
        // `.cargo/config.toml` rather than restating it and being able to
        // disagree with it.
        .static_crt(
            env::var("CARGO_CFG_TARGET_FEATURE")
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
    let target = Target::of_cargo_build_env()
        .unwrap_or_else(|error| panic!("cannot name the build target: {error}"));
    for lib in system_libs(target.os) {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
    if target.os == Platform::Windows {
        provide_libxml2s_stub();
    }
}

/// The library the Windows LLVM release names and does not ship.
///
/// That release was built with libxml2, so `llvm-config --system-libs` reports
/// `libxml2s.lib` and `llvm-sys` puts it on every link line — but the archive
/// is not in the tarball, and the link then stops at `could not open
/// 'libxml2s.lib'`. Nothing on the line needs a symbol from it: the one LLVM
/// component built against libxml2, the manifest merger, is defined by the
/// shim instead (see `lld_shim.cpp`). What the linker needs is a file by that
/// name, so one is written here — a zero-member archive, eight bytes — rather
/// than left for each machine to create by hand.
fn provide_libxml2s_stub() {
    let out_dir =
        PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR for every build script"));
    let stub = out_dir.join(LIBXML2S_STUB);
    fs::write(&stub, EMPTY_AR_ARCHIVE)
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", stub.display()));
    println!("cargo:rustc-link-search=native={}", out_dir.display());
}

/// The file name `llvm-config --system-libs` asks the link for.
const LIBXML2S_STUB: &str = "libxml2s.lib";

/// An `ar` archive with no member — the magic line and nothing after it. The
/// linker accepts it and resolves nothing from it.
const EMPTY_AR_ARCHIVE: &[u8] = b"!<arch>\n";

/// The OS libraries LLD reaches for, beyond what the compiler already links.
///
/// `bcrypt` carries `BCryptGenRandom`, which LLD uses to seed the build id it
/// stamps into a PE image. Nothing else in the compiler names it, so it is not
/// already on the line.
fn system_libs(os: Platform) -> &'static [&'static str] {
    match os {
        Platform::Windows => &["bcrypt"],
        Platform::MacOs | Platform::Linux => &[],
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
