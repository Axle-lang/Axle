//! Layer: L4 — Handlers.
//!
//! The one reader of an `opt` argument, shared by every tool that compiles to
//! machine IR (`axle_llvm`, `axle_verify`, `axle_run`, `axle_build`) and by each
//! `axle_matrix` configuration.
//!
//! `OptLevel::from_u8` saturates a typo upward for the command line; a tool that
//! answered about `O3` while the caller asked for `"2"` or `7` would give a wrong
//! answer shaped like a real one, so a value outside `0..=3` is refused here.
//!
//! Entry: `opt_level(holder)`. Exit: `Ok` only for an absent, null or in-range
//! integer; every other shape is a sentence naming the value.

use serde_json::Value;

use axle_codegen::OptLevel;

/// The highest `-O` number the tools accept, and the bound the tool schema declares.
pub(crate) const HIGHEST_OPT: u64 = 3;

/// The `opt` member of `holder`: absent (or null) is `-O0`, anything else must be
/// an integer within `0..=HIGHEST_OPT`.
pub(crate) fn opt_level(holder: &Value) -> Result<OptLevel, String> {
    let number = match holder.get("opt") {
        None | Some(Value::Null) => return Ok(OptLevel::O0),
        Some(value) => value.as_u64().ok_or_else(|| {
            format!("`opt` must be an integer from 0 to {HIGHEST_OPT}, got {value}")
        })?,
    };
    match number {
        0 => Ok(OptLevel::O0),
        1 => Ok(OptLevel::O1),
        2 => Ok(OptLevel::O2),
        HIGHEST_OPT => Ok(OptLevel::O3),
        _ => Err(format!(
            "`opt` must be an integer from 0 to {HIGHEST_OPT}, got {number}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const WRAPPING_TO_O0: u64 = 256;
    const ABOVE_HIGHEST: u64 = 7;

    #[test]
    fn test_opt_level_absent_and_null_default_to_o0() {
        assert_eq!(opt_level(&json!({})), Ok(OptLevel::O0));
        assert_eq!(opt_level(&json!({"opt": null})), Ok(OptLevel::O0));
    }

    #[test]
    fn test_opt_level_reads_each_level_of_the_ladder() {
        assert_eq!(opt_level(&json!({"opt": 1})), Ok(OptLevel::O1));
        assert_eq!(opt_level(&json!({"opt": 2})), Ok(OptLevel::O2));
        assert_eq!(opt_level(&json!({"opt": 3})), Ok(OptLevel::O3));
    }

    #[test]
    fn test_opt_level_refuses_a_value_above_the_ladder() {
        for opt in [ABOVE_HIGHEST, WRAPPING_TO_O0] {
            let err = opt_level(&json!({ "opt": opt })).expect_err("above the ladder");
            assert!(err.contains(&opt.to_string()), "{err}");
        }
    }

    #[test]
    fn test_opt_level_refuses_a_value_that_is_not_a_non_negative_integer() {
        for opt in [json!("2"), json!(2.0), json!(-1), json!(true), json!([2])] {
            let err = opt_level(&json!({ "opt": opt })).expect_err("wrong shape");
            assert!(err.contains("`opt`"), "{err}");
        }
    }
}
