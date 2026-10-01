//! An `extern "C" from "…"` block in the crate that *is* the program reaches
//! the link line — on both entry points that spend it.
//!
//! The block has two halves, and the corpus only ever exercised one. That the
//! parser records the library is `axle_parser`'s own test, and that the
//! declarations run is `extern_symbol_defaults_to_the_name.axle` — both true
//! while the driver dropped the library on the floor, and it had two ways to:
//! the CLI's `compile_emit_unit` (every `axle build`, file or project) and the
//! in-process `compile_to_binary_with_opts` the compile-and-run corpus links
//! through. A fix applied at one of the two is covered by nothing that would
//! notice its absence at the other.
//!
//! The sample that names a real library carries no `EXPECTED_EXIT` for the
//! good reason that no library name resolves on all three platforms, so it
//! stops at codegen and links nothing: the half that was broken is the half no
//! sample could reach.
//!
//! A library that does not exist is what makes this portable. Every linker
//! names the library it could not open and command line, so the CLI test
//! asserts on that name — and no platform has to have the library for either
//! test to hold.

use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use axle_cli::pipeline::{compile_to_binary_with_opts, PipelineOptions};

use crate::support::workspace_root;

/// A name no toolchain has a library for, so the link cannot succeed by
/// accident.
const ABSENT_LIBRARY: &str = "axle_no_such_library";

/// The program under test: one symbol declared in a library nothing resolves,
/// and a `main` that never calls it.
///
/// The symbol staying uncalled is what makes the assertion sharp — with no
/// reference to relocate, a link line that dropped the `-l` produces a program
/// that links cleanly.
fn source() -> String {
    format!(
        "extern \"C\" from \"{ABSENT_LIBRARY}\" {{\n    \
         fn axle_no_such_symbol(v : i32) : i32;\n}}\n\n\
         fn main() : i32 {{\n    return 0;\n}}\n"
    )
}

/// A scratch tree holding the same program written twice: a single `.axle`
/// file, and a one-crate project that wraps it.
struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let base = workspace_root()
            .join("target")
            .join(format!("it_root_extern_lib_{tag}_{}", process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("app").join("src")).expect("src dir");
        fs::write(
            base.join("app").join("axle.toml"),
            "[package]\nname = \"app\"\n",
        )
        .expect("manifest");
        fs::write(base.join("app").join("src").join("main.axle"), source()).expect("project main");
        Fixture { base }
    }

    fn app(&self) -> PathBuf {
        self.base.join("app")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// The CLI entry point — `axle build <project>`, which the driver routes
/// through `compile_emit_unit` rather than the binary-only path.
///
/// A build that succeeded would mean the library was never asked for. A build
/// that failed without naming it would mean the same thing through the symbol:
/// the undefined-symbol report is what a linker prints when nothing carried
/// the `-l`.
#[test]
fn test_extern_block_library_reaches_the_link_line_for_a_one_crate_project() {
    let fixture = Fixture::new("project");
    let output = Command::new(env!("CARGO_BIN_EXE_axle"))
        .arg("build")
        .arg(fixture.app())
        .arg("-o")
        .arg(fixture.base.join("out"))
        .output()
        .expect("run axle build");

    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        !output.status.success(),
        "the link must fail: no linker has {ABSENT_LIBRARY}\nstderr: {stderr}"
    );
    assert!(
        stderr.contains(ABSENT_LIBRARY),
        "the linker must name the library the source asked for; an \
         undefined-symbol report instead means the block's answer never \
         reached the command line\nstderr: {stderr}"
    );
}

/// The other entry point — `compile_to_binary_with_opts`, the in-process
/// driver the compile-and-run corpus links every sample through, which spends
/// the program's answer in its own function.
///
/// The failure itself is the assertion here, because the linker's message goes
/// to the shared process stderr rather than through the returned `Result`. It
/// is the sharp half of the same claim: the declared symbol is never called,
/// so a build that dropped the library links a program nothing references and
/// answers `Ok(())`; only a link line carrying the `-l` reaches the linker's
/// "no such library" and comes back `Err`.
#[test]
fn test_extern_block_library_reaches_the_link_line_through_the_in_process_driver() {
    let fixture = Fixture::new("driver");
    let out = fixture.base.join("out_driver");
    let result = compile_to_binary_with_opts(
        &source(),
        "root_extern_lib.axle",
        &out.to_string_lossy(),
        PipelineOptions::default(),
    );
    assert!(
        result.is_err(),
        "the build must fail: the linker was asked for {ABSENT_LIBRARY}, which \
         no toolchain has. A successful build means the block's answer never \
         reached the command line."
    );
}
