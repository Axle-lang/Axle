//! `[profile]` and the pinned compiler version, driven through the real
//! `axle` executable.
//!
//! The profile's promise is that a plain build follows `[profile.dev]`, a
//! `--release` build follows `[profile.release]`, and an explicit `-O`
//! beats both. A profile table that is silently ignored looks exactly like
//! one that works — the build goes green either way — so each test
//! observes the *level* through the emitted LLVM, not through a banner.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use crate::support::workspace_root;

/// A one-file project on disk, with its manifest rewritten per test.
struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let base =
            workspace_root()
                .join("target")
                .join(format!("it_prof_{}_{}", tag, process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("src")).expect("src dir");
        fs::write(base.join("axle.toml"), "[package]\nname = \"profed\"\n").expect("manifest");
        fs::write(
            base.join("src").join("main.axle"),
            "fn main() : i32 { return 6 * 7; }\n",
        )
        .expect("main");
        Fixture { base }
    }

    fn write_main(&self, body: &str) {
        fs::write(self.base.join("src").join("main.axle"), body).expect("main");
    }

    fn write_manifest(&self, body: &str) {
        fs::write(self.base.join("axle.toml"), body).expect("manifest");
    }

    /// Build the project emitting LLVM, and return the IR text.
    fn build_llvm(&self, extra: &[&str]) -> Result<String, String> {
        let out = self.base.join("out.ll");
        let output = Command::new(env!("CARGO_BIN_EXE_axle"))
            .arg("build")
            .arg(&self.base)
            .arg("--emit=llvm")
            .arg("-o")
            .arg(&out)
            .args(extra)
            .output()
            .expect("run axle build");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !output.status.success() {
            return Err(stderr + &stdout);
        }
        fs::read_to_string(&out).map_err(|e| format!("read {}: {e}", out.display()))
    }

    /// Build the project (binary) and return stderr — for the failure
    /// cases, whose value is the message.
    fn build_expect_failure(&self, extra: &[&str]) -> String {
        self.command_expect_failure("build", extra)
    }

    /// Build one file (not the project) emitting LLVM, and return the IR
    /// text. `tag` names the output so several builds in one test do not
    /// overwrite each other.
    fn build_file(&self, src: &Path, tag: &str, extra: &[&str]) -> Result<String, String> {
        let out = self.base.join(format!("{tag}.ll"));
        let output = Command::new(env!("CARGO_BIN_EXE_axle"))
            .arg("build")
            .arg(src)
            .arg("--emit=llvm")
            .arg("-o")
            .arg(&out)
            .args(extra)
            .output()
            .expect("run axle build");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !output.status.success() {
            return Err(stderr + &stdout);
        }
        fs::read_to_string(&out).map_err(|e| format!("read {}: {e}", out.display()))
    }

    /// Run `axle <cmd> <project>` and return stderr, asserting the
    /// non-zero exit — for the failure cases, whose value is the message.
    fn command_expect_failure(&self, cmd: &str, extra: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_axle"))
            .arg(cmd)
            .arg(&self.base)
            .args(extra)
            .output()
            .expect("run axle command");
        assert!(
            !output.status.success(),
            "{cmd} must fail for this manifest"
        );
        String::from_utf8_lossy(&output.stderr).into_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn test_profile_modes_govern_and_an_explicit_level_wins() {
    let fx = Fixture::new("modes");
    fx.write_manifest(
        "[package]\nname = \"profed\"\n\n[profile.dev]\nopt-level = 0\n\n[profile.release]\nopt-level = 3\n",
    );
    let dev = fx.build_llvm(&[]).expect("plain build");
    let rel = fx.build_llvm(&["--release"]).expect("release build");
    assert_ne!(
        dev, rel,
        "the two profiles must compile at different levels"
    );

    let overridden = fx
        .build_llvm(&["--release", "-O", "0"])
        .expect("release build with explicit level");
    assert_eq!(
        overridden, dev,
        "an explicit -O must beat [profile.release]"
    );
}

/// The CPU a profile names reaches the function attributes, the command line
/// beats it, and a mode that names none keeps the portable baseline. A key that
/// is read and dropped would build green, so the attribute is what is observed.
#[test]
fn test_profile_target_cpu_governs_and_the_flag_wins() {
    let fx = Fixture::new("cpu");
    fx.write_manifest(
        "[package]
name = \"profed\"

[profile.release]
target-cpu = \"skylake\"
",
    );
    let tuned = fx.build_llvm(&["--release"]).expect("release build");
    assert!(
        tuned.contains("\"target-cpu\"=\"skylake\""),
        "[profile.release] target-cpu must reach the function attributes"
    );
    let plain = fx.build_llvm(&[]).expect("plain build");
    assert!(
        !plain.contains("\"target-cpu\"=\"skylake\""),
        "a mode with no target-cpu must not borrow another mode's"
    );
    let flagged = fx
        .build_llvm(&["--release", "--target-cpu", "haswell"])
        .expect("release build with a flag");
    assert!(
        flagged.contains("\"target-cpu\"=\"haswell\"")
            && !flagged.contains("\"target-cpu\"=\"skylake\""),
        "--target-cpu must beat the profile"
    );
}

#[test]
fn test_profile_without_sections_keeps_the_documented_defaults() {
    let fx = Fixture::new("defaults");
    let with_table = fx
        .build_llvm(&[])
        .expect("build with an absent [profile] table");
    let again = fx.build_llvm(&["--release"]).expect("release build");
    assert_ne!(
        with_table, again,
        "release must differ from the plain build even with no profile table"
    );
}

#[test]
fn test_malformed_profile_key_fails_the_build_by_name() {
    let fx = Fixture::new("typo");
    fx.write_manifest("[package]\nname = \"profed\"\n\n[profile.dev]\nopt_level = 3\n");
    let err = fx.build_expect_failure(&[]);
    assert!(
        err.contains("`opt_level`"),
        "the error must name the offending key, got: {err}"
    );
}

#[test]
fn test_version_pin_too_new_is_refused_with_both_versions() {
    let fx = Fixture::new("pin_bad");
    fx.write_manifest("[package]\nname = \"profed\"\naxle = \">=9.99\"\n");
    let err = fx.build_expect_failure(&[]);
    assert!(
        err.contains("project requires axle >=9.99"),
        "the error must name the requirement, got: {err}"
    );
    assert!(
        err.contains("this is axle"),
        "the error must name the running version, got: {err}"
    );
}

#[test]
fn test_version_pin_satisfied_builds() {
    let fx = Fixture::new("pin_ok");
    fx.write_manifest("[package]\nname = \"profed\"\naxle = \">=0.18\"\n");
    fx.build_llvm(&[]).expect("a satisfied pin builds");
}

#[test]
fn test_version_pin_is_refused_by_check_too() {
    // A check is a compile stopped at sema: the pin a build refuses before
    // parsing refuses here too, in the same words.
    let fx = Fixture::new("pin_check");
    fx.write_manifest("[package]\nname = \"profed\"\naxle = \">=9.99\"\n");
    let err = fx.command_expect_failure("check", &[]);
    assert!(
        err.contains("project requires axle >=9.99"),
        "the error must name the requirement, got: {err}"
    );
}

#[test]
fn test_release_build_of_a_single_file_uses_the_release_level() {
    // `--release` is a build mode, not a project-only flag: a single file
    // has no `[profile]` table, so the flag itself must reach the level a
    // `[profile.release] opt-level = 3` project build compiles at.
    let fx = Fixture::new("file_release");
    let src = fx.base.join("standalone.axle");
    fs::write(&src, "fn main() : i32 { return 6 * 7; }\n").expect("standalone source");
    let plain = fx.build_file(&src, "plain", &[]).expect("plain file build");
    let release = fx
        .build_file(&src, "release", &["--release"])
        .expect("release file build");
    let explicit = fx
        .build_file(&src, "o3", &["-O", "3"])
        .expect("file build at -O 3");
    assert_eq!(
        release, explicit,
        "--release on a file must compile at the release level"
    );
    assert_ne!(
        plain, release,
        "the release mode must change the emitted IR"
    );
}

/// A loop asking for sixteen lanes: more than the baseline x86-64 machine
/// executes, within what AVX-512F does.
const WIDE_LOOP: &str = "fn main() : i32 {
    let mut sum : i32 = 0;
    @vectorize(width: 16)
    for (i of 0..64) {
        sum = sum + i;
    }
    return sum % 2;
}
";

/// `axle check` answers for the program `axle build` compiles: the profile's
/// `target-features` widen the lanes sema accepts, so a check that ignored them
/// would refuse what the build accepts.
#[cfg(target_arch = "x86_64")]
#[test]
fn test_check_follows_the_profile_the_build_follows() {
    let fx = Fixture::new("check_follows_profile");
    fx.write_main(WIDE_LOOP);
    fx.write_manifest(
        "[package]
name = \"profed\"

[profile.dev]
target-features = \"+avx512f\"
",
    );
    fx.build_llvm(&[])
        .unwrap_or_else(|e| panic!("the build accepts it: {e}"));
    let checked = Command::new(env!("CARGO_BIN_EXE_axle"))
        .arg("check")
        .arg(&fx.base)
        .output()
        .expect("run axle check");
    assert!(
        checked.status.success(),
        "{}{}",
        String::from_utf8_lossy(&checked.stdout),
        String::from_utf8_lossy(&checked.stderr)
    );
}
