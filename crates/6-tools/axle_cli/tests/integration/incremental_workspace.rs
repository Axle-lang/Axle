//! `axle build --incremental` on the **multi-crate** path, driven through the
//! real `axle` executable.
//!
//! The single-crate half of this cache has unit coverage over its key; the
//! workspace half has a failure mode the key alone cannot show. A cache that
//! never hits is a wasted flag and nothing goes red; a cache that hits after a
//! real change hands back a binary that is wrong and looks fresh, and nothing
//! goes red either. Only running the compiler twice separates them, so every
//! test here is a pair of real builds: one establishes the stamp, the second
//! either must skip or must not.
//!
//! "Did not re-emit" is asserted on the artefact's mtime rather than on the
//! printed line alone — the line is what the driver claims, the mtime is what
//! the linker did.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::SystemTime;

use crate::support::workspace_root;

/// The line the driver prints when the stamp answered.
const CACHED_LINE: &str = "Up to date (cached)";

/// A two-crate workspace on disk: a `lib` the root `bin` depends on.
///
/// The dependency edge is the point — a single-crate project takes the other
/// branch of the driver entirely, so a fixture without it would test the path
/// that was already wired.
struct Fixture {
    base: PathBuf,
}

impl Fixture {
    /// Create `<target>/it_incr_<tag>_<pid>/{mathx,app}` with a dependency edge.
    fn new(tag: &str) -> Self {
        let base =
            workspace_root()
                .join("target")
                .join(format!("it_incr_{}_{}", tag, process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("mathx").join("src")).expect("lib src dir");
        fs::create_dir_all(base.join("app").join("src")).expect("bin src dir");
        fs::write(
            base.join("mathx").join("axle.toml"),
            "[package]\nname = \"mathx\"\nkind = \"lib\"\n",
        )
        .expect("lib manifest");
        fs::write(
            base.join("app").join("axle.toml"),
            "[package]\nname = \"app\"\n\n[dependencies]\nmathx = { path = \"../mathx\" }\n",
        )
        .expect("bin manifest");
        let fixture = Fixture { base };
        fixture.write_lib("pub fn triple(x : i32) : i32 { return x * 3; }\n");
        fixture.write_main("use mathx::triple;\nfn main() : i32 { return triple(7); }\n");
        fixture
    }

    fn app(&self) -> PathBuf {
        self.base.join("app")
    }

    /// The artefact, kept out of the crate directories so the linker can
    /// always open it for writing.
    fn exe(&self) -> PathBuf {
        self.base
            .join(if cfg!(windows) { "out.exe" } else { "out" })
    }

    fn write_lib(&self, body: &str) {
        fs::write(self.base.join("mathx").join("src").join("lib.axle"), body).expect("write lib");
    }

    fn write_main(&self, body: &str) {
        fs::write(self.base.join("app").join("src").join("main.axle"), body).expect("write main");
    }

    /// Run `axle build <app> --incremental -o <exe>` plus `extra`.
    fn build(&self, extra: &[&str]) -> Build {
        self.build_to(&self.exe(), extra)
    }

    /// [`Self::build`] against a named artefact path.
    fn build_to(&self, out: &Path, extra: &[&str]) -> Build {
        let output = Command::new(env!("CARGO_BIN_EXE_axle"))
            .arg("build")
            .arg(self.app())
            .arg("--incremental")
            .arg("-o")
            .arg(out)
            .args(extra)
            .output()
            .expect("run axle build");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            output.status.success(),
            "axle build failed\nstdout: {stdout}\nstderr: {stderr}"
        );
        Build {
            cached: stdout.contains(CACHED_LINE),
            stdout,
            emitted_at: mtime(out),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// What one build reported, and when the artefact was last written.
struct Build {
    stdout: String,
    cached: bool,
    emitted_at: Option<SystemTime>,
}

fn mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The nominal path: nothing moved, so the second build reports the stamp and
/// leaves the artefact exactly as the first one wrote it.
#[test]
fn test_incremental_workspace_second_build_hits_the_cache_and_does_not_re_emit() {
    let f = Fixture::new("hit");
    let first = f.build(&[]);
    assert!(!first.cached, "nothing is stamped yet: {}", first.stdout);
    assert!(first.emitted_at.is_some(), "the first build must emit");

    let second = f.build(&[]);
    assert!(
        second.cached,
        "an unchanged workspace must skip: {}",
        second.stdout
    );
    assert_eq!(
        first.emitted_at, second.emitted_at,
        "a cache hit must not touch the artefact"
    );

    // The skipped build still leaves a runnable program behind — a skip that
    // deleted or truncated the artefact would satisfy every assertion above.
    let run = Command::new(f.exe()).output().expect("run the artefact");
    assert_eq!(run.status.code(), Some(21), "triple(7)");
}

/// The failure this cache may not have: an edit in a **dependency** crate,
/// which the root crate's own source does not mention.
#[test]
fn test_incremental_workspace_misses_after_a_dependency_source_edit() {
    let f = Fixture::new("depedit");
    let first = f.build(&[]);
    assert!(!first.cached, "{}", first.stdout);

    f.write_lib("pub fn triple(x : i32) : i32 { return x * 4; }\n");
    let second = f.build(&[]);
    assert!(
        !second.cached,
        "a dependency edit must invalidate the stamp: {}",
        second.stdout
    );

    // The rebuild is asserted on behaviour, not on the printed line: a miss
    // that rebuilt the previous program would print the same words.
    let run = Command::new(f.exe()).output().expect("run the artefact");
    assert_eq!(run.status.code(), Some(28), "the edited triple(7)");
}

#[test]
fn test_incremental_workspace_misses_after_a_root_source_edit() {
    let f = Fixture::new("rootedit");
    let first = f.build(&[]);
    assert!(!first.cached, "{}", first.stdout);

    f.write_main("use mathx::triple;\nfn main() : i32 { return triple(11); }\n");
    let second = f.build(&[]);
    assert!(
        !second.cached,
        "a root-crate edit must invalidate the stamp: {}",
        second.stdout
    );
    let run = Command::new(f.exe()).output().expect("run the artefact");
    assert_eq!(run.status.code(), Some(33), "the edited triple(11)");
}

#[test]
fn test_incremental_workspace_misses_after_an_opt_level_change() {
    let f = Fixture::new("optlevel");
    let first = f.build(&[]);
    assert!(!first.cached, "{}", first.stdout);

    let second = f.build(&["-O", "3"]);
    assert!(
        !second.cached,
        "a different optimisation level is a different artefact: {}",
        second.stdout
    );
    assert_ne!(
        first.emitted_at, second.emitted_at,
        "the miss must have re-emitted"
    );
}

/// A different artefact path is a different build. Two mechanisms hold this —
/// the output path is folded into the key, and the stamp lives beside the
/// artefact it describes — and the test states the property both protect, not
/// either one of them.
#[test]
fn test_incremental_workspace_misses_after_an_output_path_change() {
    let f = Fixture::new("outpath");
    let first = f.build(&[]);
    assert!(!first.cached, "{}", first.stdout);

    let other = f
        .base
        .join(if cfg!(windows) { "other.exe" } else { "other" });
    let second = f.build_to(&other, &[]);
    assert!(
        !second.cached,
        "an artefact that was never built cannot be up to date: {}",
        second.stdout
    );
    assert!(mtime(&other).is_some(), "the new path must be emitted");

    // And the original path is still stamped: the second build must not have
    // moved the first one's answer.
    let back = f.build(&[]);
    assert!(
        back.cached,
        "the first artefact's stamp survives a build elsewhere: {}",
        back.stdout
    );
}

/// `kernel32` / `m` are named because they exist on their platform: the point
/// is that the *link line* moved, and a library the linker cannot open would
/// fail the build before the cache decision could be read.
#[test]
fn test_incremental_workspace_misses_after_a_link_library_is_added() {
    let f = Fixture::new("linklib");
    let first = f.build(&[]);
    assert!(!first.cached, "{}", first.stdout);

    let lib = if cfg!(windows) { "kernel32" } else { "m" };
    let second = f.build(&["--link-lib", lib]);
    assert!(
        !second.cached,
        "a new link library is a different link line: {}",
        second.stdout
    );
    assert_ne!(
        first.emitted_at, second.emitted_at,
        "the miss must have re-emitted"
    );

    // Dropping the library again must miss too — the key names the link line,
    // not a monotonically growing set of things ever passed.
    let third = f.build(&[]);
    assert!(
        !third.cached,
        "removing the library is also a change: {}",
        third.stdout
    );
}

/// The cache is opt-in. Without the flag the driver must not consult a stamp,
/// even one a previous `--incremental` build left beside the artefact.
#[test]
fn test_workspace_build_without_the_flag_never_reports_a_cache_hit() {
    let f = Fixture::new("optin");
    let first = f.build(&[]);
    assert!(!first.cached, "{}", first.stdout);

    let plain = Command::new(env!("CARGO_BIN_EXE_axle"))
        .arg("build")
        .arg(f.app())
        .arg("-o")
        .arg(f.exe())
        .output()
        .expect("run axle build");
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(plain.status.success(), "{stdout}");
    assert!(
        !stdout.contains(CACHED_LINE),
        "a build with no --incremental must always emit: {stdout}"
    );
}

/// `axle run` builds fresh on purpose: a stale-looking binary is never
/// *executed* off a cache hit. Asserted here because the invariant lives in one
/// argument at one call site, which is exactly the kind of thing a refactor
/// flips without noticing.
#[test]
fn test_run_on_a_workspace_never_reports_a_cache_hit() {
    let f = Fixture::new("runfresh");
    let first = f.build(&[]);
    assert!(!first.cached, "{}", first.stdout);

    for _ in 0..2 {
        let out = Command::new(env!("CARGO_BIN_EXE_axle"))
            .arg("run")
            .arg(f.app())
            .output()
            .expect("run axle run");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(21), "triple(7): {stdout}");
        assert!(
            !stdout.contains(CACHED_LINE),
            "`run` must build fresh every time: {stdout}"
        );
    }
}
