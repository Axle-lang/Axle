//! Put the LLVM sanitizer runtime on the linker's search path.
//!
//! `cargo fuzz` links with `-Zsanitizer=address`, and on Windows-MSVC the
//! sanitizer-coverage section symbols (`__start___sancov_cntrs` and friends)
//! come from `clang_rt.asan_*`, which ships inside the LLVM installation rather
//! than with MSVC. Without that directory the link fails with LNK1104 on the
//! thunk, and dropping the sanitizer instead (`-s none`) fails differently —
//! sancov is still instrumented in, so the same symbols go unresolved.
//!
//! The directory is derived from `LLVM_SYS_211_PREFIX`, which the project
//! already requires for `inkwell`, so this needs no prerequisite of its own.
//! A missing or differently-laid-out install is left alone: the link then
//! reports the symbols it cannot find, which is a better message than anything
//! this script could invent.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-env-changed=LLVM_SYS_211_PREFIX");
    let Ok(prefix) = env::var("LLVM_SYS_211_PREFIX") else {
        return;
    };
    let lib = PathBuf::from(&prefix).join("lib").join("clang");
    let Ok(versions) = fs::read_dir(&lib) else {
        return;
    };
    // One directory per clang major version; take whichever is installed.
    for entry in versions.flatten() {
        let dir = entry.path().join("lib").join("windows");
        if dir.is_dir() {
            println!("cargo:rustc-link-search=native={}", dir.display());
        }
    }
}
