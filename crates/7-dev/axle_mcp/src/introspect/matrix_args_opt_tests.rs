//! The `opt` axis of a matrix configuration: what is refused, and that the label
//! names the level actually compiled.

use serde_json::{json, Value};

use axle_codegen::OptLevel;

use super::configs;

const WRAPPING_TO_O2: u64 = 258;
const WRAPPING_TO_O0: u64 = 256;
const ABOVE_HIGHEST: u64 = 4;

fn one_opt(opt: Value) -> Result<Vec<super::Config>, String> {
    configs(&json!({"configs": [{"opt": opt}]}))
}

/// A number that wraps under `as u8`, or exceeds the ladder, must not become a
/// neighbouring level.
#[test]
fn test_configs_opt_out_of_range_is_refused() {
    for opt in [WRAPPING_TO_O2, WRAPPING_TO_O0, ABOVE_HIGHEST] {
        let err = one_opt(json!(opt)).expect_err("an opt above the highest level is refused");
        assert!(
            err.contains("`opt`") && err.contains(&opt.to_string()),
            "{err}"
        );
    }
}

/// A value that is not a non-negative integer is refused, never read as `-O0`.
#[test]
fn test_configs_opt_non_integer_is_refused() {
    for opt in [json!("2"), json!(-1), json!(2.0), json!(true)] {
        assert!(one_opt(opt.clone()).is_err(), "`{opt}` must be refused");
    }
}

/// The label stem and the compiled level come from the same parsed value.
#[test]
fn test_configs_opt_label_matches_the_level() {
    let expected = [
        (0, OptLevel::O0, "O0"),
        (1, OptLevel::O1, "O1"),
        (2, OptLevel::O2, "O2"),
        (3, OptLevel::O3, "O3"),
    ];
    for (number, level, label) in expected {
        let out = one_opt(json!(number)).expect("0..=3 are accepted");
        assert_eq!(out[0].opt, level);
        assert_eq!(out[0].label, label);
    }
}

/// An absent `opt` stays `-O0`.
#[test]
fn test_configs_opt_absent_defaults_to_o0() {
    let out = configs(&json!({"configs": [{}]})).expect("an empty config is valid");
    assert_eq!(out[0].opt, OptLevel::O0);
    assert_eq!(out[0].label, "O0");
}
