//! A trait's default method body reaches an implementer in another crate.
//!
//! The in-crate graft is covered by the corpus; what a one-file sample cannot
//! reach is the crate boundary, where the trait's declaration is gone by the
//! time the implementer is lowered. Without the default applied, the
//! implementer's dispatch row is short and a call through a trait-typed receiver
//! reaches no implementation: the build links and the program aborts when the
//! call runs, so the test builds a two-crate project and runs the binary.

use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use crate::support::workspace_root;

/// The default `flex` returns this, so the exit code shows which body ran.
const DEFAULT_FLEX: i32 = 5;
/// What the dependency's own implementer measures.
const LIBRARY_MEASURE: i32 = 1;
/// What the application's class measures.
const CLASS_MEASURE: i32 = 7;
/// What the application's struct measures.
const STRUCT_MEASURE: i32 = 6;

/// The dependency: a trait with one required and one defaulted method, an
/// implementer of its own, and a function that calls both through the trait.
const LIBRARY: &str = "\
pub trait Widget {
    fn measure(self) : i32;

    fn flex(self) : i32 {
        return 5;
    }
}

pub class Box : Widget {
    pub fn measure(self) : i32 {
        return 1;
    }
}

pub fn total(w : Widget) : i32 {
    return w.measure() + w.flex();
}
";

/// A scratch tree holding a `dep` library and the `app` that depends on it.
struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(tag: &str, main: &str) -> Self {
        let base = workspace_root()
            .join("target")
            .join(format!("it_ws_trait_default_{tag}_{}", process::id()));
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
        fs::write(base.join("app").join("src").join("main.axle"), main).expect("bin source");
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

/// A class of the application omits `flex`: its row carries the dependency's
/// default, so both calls through `Widget` answer.
#[test]
fn test_dependent_class_inherits_a_default_of_a_dependency_trait() {
    let fixture = Fixture::new(
        "class",
        "use dep::{Widget, Box, total};

class Mine : Widget {
    pub fn measure(self) : i32 {
        return 7;
    }
}

fn main() : i32 {
    let a = new Box();
    let m = new Mine();
    return total(a) + total(m);
}
",
    );
    let expected = (LIBRARY_MEASURE + DEFAULT_FLEX) + (CLASS_MEASURE + DEFAULT_FLEX);
    assert_eq!(fixture.build_and_run(), expected);
}

/// The same omission on a struct: the value-type graft reads the same source.
#[test]
fn test_dependent_struct_inherits_a_default_of_a_dependency_trait() {
    let fixture = Fixture::new(
        "struct",
        "use dep::{Widget, total};

struct Bot : Widget {
    v : i32;

    fn measure(self) : i32 {
        return self.v;
    }
}

fn main() : i32 {
    let b : Bot = Bot { v: 6 };
    return total(b);
}
",
    );
    assert_eq!(fixture.build_and_run(), STRUCT_MEASURE + DEFAULT_FLEX);
}
