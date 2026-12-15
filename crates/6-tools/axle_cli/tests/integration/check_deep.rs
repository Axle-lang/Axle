//! `axle check --deep` through the real executable: the flag is wired, a program that
//! checks and lowers passes, and a program sema refuses fails in both modes. What `--deep`
//! adds over a plain check, a refusal only codegen raises, is held where it can be built
//! on purpose: `pipeline::deep_check`'s unit tests hand the lowering a HIR sema would never
//! produce.

use std::process::{Command, Output};

use crate::cli_build::check_source;

/// A program that lexes, parses, passes sema and lowers.
const VALID: &str = "fn main() : i32 { return 0; }\n";

/// A program sema refuses.
const REFUSED: &str = "fn main() : i32 { return missing; }\n";

fn check(source: &str, deep: bool, name: &str) -> Output {
    let flags: &[&str] = match deep {
        true => &["--deep"],
        false => &[],
    };
    check_source(source, flags, name)
}

#[test]
fn test_check_deep_accepts_a_program_that_lowers() {
    let out = check(VALID, true, "valid_deep");
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn test_check_deep_still_reports_a_sema_refusal() {
    let out = check(REFUSED, true, "refused_deep");
    assert!(!out.status.success(), "{out:?}");
    let plain = check(REFUSED, false, "refused_plain");
    assert!(!plain.status.success(), "{plain:?}");
}

/// The flag is part of the surface a user reads.
#[test]
fn test_check_help_names_the_deep_flag() {
    let out = Command::new(env!("CARGO_BIN_EXE_axle"))
        .args(["check", "--help"])
        .output()
        .expect("run axle check --help");
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("--deep"), "{help}");
}
