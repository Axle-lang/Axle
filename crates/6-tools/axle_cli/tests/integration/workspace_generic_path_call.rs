//! A generic function called through a crate path reaches its instance.
//!
//! A bare call `ident(42)` is monomorphised per call site; one written
//! `dep::ident(42)` is resolved by the path, and both must then share the same
//! tail. A path call that skipped the monomorphisation targeted the abstract
//! template, whose `T` the call site cannot accept, and sema refused the
//! program. A one-file sample cannot reach the crate boundary, so the test
//! builds a two-crate project and runs the binary.

use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use crate::support::workspace_root;

/// The value handed through the generic function, read back as the exit code.
const ROUND_TRIP: i32 = 42;

/// The dependency: one generic function and nothing else.
const LIBRARY: &str = "\
pub fn ident<T>(v : T) : T {
    return v;
}
";

/// The application: the call goes through the dependency's path.
const APPLICATION: &str = "\
fn main() : i32 {
    let n : i32 = dep::ident(42);
    return n;
}
";

/// A scratch tree holding a `dep` library and the `app` that depends on it.
struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let base = workspace_root()
            .join("target")
            .join(format!("it_ws_generic_path_call_{}", process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("dep").join("src")).expect("lib src dir");
        fs::create_dir_all(base.join("app").join("src")).expect("bin src dir");
        fs::write(
            base.join("dep").join("axle.toml"),
            "[package]\nname = \"dep\"\nkind = \"lib\"\n",
        )
        .expect("lib manifest");
        fs::write(
            base.join("app").join("axle.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
        )
        .expect("bin manifest");
        fs::write(base.join("dep").join("src").join("lib.axle"), LIBRARY).expect("lib source");
        fs::write(base.join("app").join("src").join("main.axle"), APPLICATION).expect("bin source");
        Fixture { base }
    }

    fn exe(&self) -> PathBuf {
        self.base
            .join(if cfg!(windows) { "out.exe" } else { "out" })
    }

    /// Build the project, run it, and return its exit code.
    fn build_and_run(&self) -> i32 {
        let built = Command::new(env!("CARGO_BIN_EXE_axle"))
            .arg("build")
            .arg(self.base.join("app"))
            .arg("-o")
            .arg(self.exe())
            .output()
            .expect("run axle build");
        assert!(
            built.status.success(),
            "axle build failed\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&built.stdout),
            String::from_utf8_lossy(&built.stderr)
        );
        Command::new(self.exe())
            .status()
            .expect("run the built program")
            .code()
            .expect("the program exits with a code rather than a signal")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn test_generic_function_called_through_a_crate_path_reaches_its_instance() {
    assert_eq!(Fixture::new().build_and_run(), ROUND_TRIP);
}
