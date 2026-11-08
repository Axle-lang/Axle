//! `axle profile --features` profiles the program those features build.
//!
//! The flag must change what is built, not only what is printed: a report that
//! names `features: a, b` over a program built without them describes a program
//! that is not the one the author asked about, and says nothing. A profile is a
//! measurement of one build, so the build it measures must be the build the flags
//! describe.
//!
//! The witness is the call tree, which names the functions the run actually
//! reached. The project has two ports, one of them narrower by a feature, each
//! with a differently named hot function: the tree must name the one the flags
//! selected **and** not the other, because a merge that took both files, or the
//! wrong one, would pass a one-sided assertion.

use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use crate::support::workspace_root;

/// The function each port defines, distinct so the tree says which port was built.
const PLAIN_FUNCTION: &str = "plainBackendWork";
const FANCY_FUNCTION: &str = "fancyBackendWork";

/// A project whose `main` calls `called`, the hot function one of the two ports
/// defines. A port that does not define it fails to compile, which is also what a
/// build of the wrong port looks like.
fn project(tag: &str, called: &str) -> PathBuf {
    let base = workspace_root()
        .join("target")
        .join(format!("it_profile_features_{tag}_{}", process::id()));
    let _ = fs::remove_dir_all(&base);
    for dir in ["plain", "fancy"] {
        fs::create_dir_all(base.join("src").join("platform").join(dir)).expect("port directory");
    }
    fs::write(
        base.join("axle.toml"),
        "[package]\n\
         name = \"featured\"\n\
         version = \"0.1.0\"\n\
         \n\
         [features]\n\
         fancy = false\n\
         \n\
         [port.plain]\n\
         when = { os = [\"windows\", \"linux\", \"macos\"] }\n\
         dirs = [\"plain\"]\n\
         \n\
         [port.fancy]\n\
         when = { os = [\"windows\", \"linux\", \"macos\"], feature = \"fancy\" }\n\
         dirs = [\"fancy\"]\n",
    )
    .expect("manifest");
    for (dir, function) in [("plain", PLAIN_FUNCTION), ("fancy", FANCY_FUNCTION)] {
        fs::write(
            base.join("src")
                .join("platform")
                .join(dir)
                .join("backend.axle"),
            format!(
                "class Backend {{\n\
                 \x20   pub static fn work(k : i32) : i64 {{\n\
                 \x20       let mut t : i64 = 0;\n\
                 \x20       for (i of 0..k) {{ t = t + ((i * 3) as i64) % 7; }}\n\
                 \x20       return t;\n\
                 \x20   }}\n\
                 \x20   pub static fn {function}(k : i32) : i64 {{ return Backend::work(k); }}\n\
                 }}\n"
            ),
        )
        .expect("backend module");
    }
    fs::write(
        base.join("src").join("main.axle"),
        format!(
            "use crate::platform::backend::Backend;\n\
             fn main() : i32 {{\n\
             \x20   let mut n : i64 = 0;\n\
             \x20   for (r of 0..40) {{ n = n + Backend::{function}(120000); }}\n\
             \x20   return (n % 3) as i32;\n\
             }}\n",
            function = called
        ),
    )
    .expect("main.axle");
    base
}

/// The tree `axle profile` prints for the project, with `features` on.
fn profile(base: &PathBuf, features: &[&str]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_axle"));
    command
        .arg("profile")
        .arg("--timeout")
        .arg("120")
        .args(["-O", "1"]);
    if !features.is_empty() {
        command.arg("--features").arg(features.join(","));
    }
    let out = command
        .current_dir(base)
        .output()
        .expect("run axle profile");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");
    stdout
}

#[test]
fn test_profile_with_a_feature_on_builds_the_port_that_feature_selects() {
    let base = project("on", FANCY_FUNCTION);
    let tree = profile(&base, &["fancy"]);
    assert!(
        tree.contains(FANCY_FUNCTION),
        "the feature's port must be the program that was profiled\n{tree}"
    );
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_profile_without_the_feature_builds_the_plain_port() {
    let base = project("off", PLAIN_FUNCTION);
    let tree = profile(&base, &[]);
    assert!(
        tree.contains(PLAIN_FUNCTION),
        "without the feature the plain port must be profiled\n{tree}"
    );
    assert!(
        !tree.contains(FANCY_FUNCTION),
        "and the feature's port must not appear in it\n{tree}"
    );
    let _ = fs::remove_dir_all(&base);
}
