//! The `configs` / `sources` arguments of `axle_matrix`, parsed.
//!
//! Split from the grid itself because this is the tool's input boundary: it is
//! where a caller's text becomes a typed configuration, and where a request the
//! compiler cannot answer is refused before anything is compiled.

use std::fs;

use serde_json::Value;

use axle_codegen::OptLevel;
use axle_sema::Transform;

use crate::compile::Target;
use crate::opt_arg;

/// One configuration: an optimisation level, a target and the transforms to run
/// without.
#[derive(Debug)]
pub(super) struct Config {
    pub(super) label: String,
    pub(super) opt: OptLevel,
    pub(super) target: Target,
    pub(super) without: Vec<Transform>,
}

/// Read the `configs` argument, defaulting to a single `-O0` run.
pub(super) fn configs(args: &Value) -> Result<Vec<Config>, String> {
    let list = match args.get("configs") {
        None | Some(Value::Null) => {
            return Ok(vec![Config {
                label: "O0".to_string(),
                opt: OptLevel::O0,
                target: Target::default(),
                without: Vec::new(),
            }])
        }
        Some(Value::Array(list)) if list.is_empty() => {
            return Err("`configs` must hold at least one configuration".to_string())
        }
        Some(Value::Array(list)) => list,
        Some(other) => return Err(format!("`configs` must be an array, got {other}")),
    };
    let mut out = Vec::new();
    for (index, c) in list.iter().enumerate() {
        if !c.is_object() {
            return Err(format!(
                "`configs[{index}]` must be an object such as {{\"opt\": 2}}, got {c}"
            ));
        }
        let opt = opt_arg::opt_level(c)?;
        // The one string boundary. An unknown name would silently leave the
        // pipeline whole and the cell would report "no difference" — a wrong
        // answer shaped exactly like a real one — so it is rejected here.
        let mut without: Vec<Transform> = Vec::new();
        for name in c
            .get("without")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .unwrap_or_default()
        {
            match Transform::from_label(name) {
                // No "without" build exists to compare against: the program is
                // not correct without a mandatory pass. Rejected beside the typo
                // case so the answer is a sentence, not a diagnostic on a cell.
                Some(t) if t.is_mandatory() => {
                    return Err(format!(
                        "`{name}` cannot be disabled: it is tier `Lower`, so mandatory work reads what it produces"
                    ))
                }
                Some(t) => without.push(t),
                None => return Err(format!("unknown transform `{name}`")),
            }
        }
        let target = Target::of_args(c)?;
        let at = match target.label().as_str() {
            "" => String::new(),
            label => format!("@{label}"),
        };
        let auto = if without.is_empty() {
            format!("{}{at}", opt_label(opt))
        } else {
            format!(
                "{}{at}-without-{}",
                opt_label(opt),
                without
                    .iter()
                    .map(|t| t.label())
                    .collect::<Vec<_>>()
                    .join("+")
            )
        };
        out.push(Config {
            label: c
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or(auto),
            opt,
            target,
            without,
        });
    }
    Ok(out)
}

/// The label stem of a level, read off the parsed level so it cannot name a
/// level other than the one compiled.
fn opt_label(opt: OptLevel) -> &'static str {
    match opt {
        OptLevel::O0 => "O0",
        OptLevel::O1 => "O1",
        OptLevel::O2 => "O2",
        OptLevel::O3 => "O3",
        OptLevel::Os => "Os",
        OptLevel::Oz => "Oz",
    }
}

#[cfg(test)]
#[path = "matrix_args_opt_tests.rs"]
mod opt_tests;

/// What a matrix source compiles from.
#[derive(Debug)]
pub(super) enum SourceText {
    /// A snippet or a single file, read here.
    Single(String),
    /// A directory holding `axle.toml`, resolved at each cell.
    Project(String),
}

/// The named sources, as `(label, what to compile)`.
pub(super) fn sources(args: &Value) -> Result<Vec<(String, SourceText)>, String> {
    let Some(list) = args.get("sources").and_then(Value::as_array) else {
        return Err("`sources` must be a non-empty array".to_string());
    };
    let mut out = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let label = s
            .get("label")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("s{i}"));
        let text = match (
            s.get("inline").and_then(Value::as_str),
            s.get("file").and_then(Value::as_str),
            s.get("project").and_then(Value::as_str),
        ) {
            (Some(t), _, _) => SourceText::Single(t.to_string()),
            (None, Some(f), _) => SourceText::Single(
                fs::read_to_string(f).map_err(|e| format!("cannot read `{f}`: {e}"))?,
            ),
            (None, None, Some(dir)) => SourceText::Project(dir.to_string()),
            _ => {
                return Err(format!(
                    "source `{label}` has none of `inline`, `file` or `project`"
                ))
            }
        };
        out.push((label, text));
    }
    if out.is_empty() {
        return Err("`sources` must be a non-empty array".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A mandatory transform is refused at the input boundary, so the caller reads
    /// a sentence instead of an internal diagnostic on a cell.
    #[test]
    fn test_configs_rejects_a_mandatory_transform() {
        let args = json!({"configs": [{"opt": 0, "without": ["escape_promote"]}]});
        let err = configs(&args).expect_err("a mandatory transform must be refused");
        assert!(
            err.contains("escape_promote") && err.contains("Lower"),
            "the refusal must name the transform and its tier: {err}"
        );
    }

    /// And an optional one is still accepted, or the guard closed the door on the
    /// comparison the tool exists for.
    #[test]
    fn test_configs_accepts_an_optional_transform() {
        let args = json!({"configs": [{"opt": 0, "without": ["licm"]}]});
        let out = configs(&args).expect("`licm` is optional, so it must be accepted");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].without, vec![Transform::Licm]);
    }

    #[test]
    fn test_configs_carry_the_target_axis() {
        let args = json!({"configs": [{"opt": 2, "target_cpu": "x86-64-v3"}, {"opt": 2}]});
        let out = configs(&args).expect("a CPU name is a target");
        assert_eq!(out[0].target.cpu.as_deref(), Some("x86-64-v3"));
        assert_eq!(out[0].label, "O2@x86-64-v3");
        assert_eq!(out[1].label, "O2");
    }

    #[test]
    fn test_configs_reject_a_mistyped_target() {
        let args = json!({"configs": [{"target_cpu": 3}]});
        assert!(configs(&args).is_err());
    }

    /// A configuration that is not an object names its index, so the caller can
    /// find it in a long list.
    #[test]
    fn test_configs_rejects_a_non_object_entry_naming_its_index() {
        for entry in [json!(2), json!("O2"), json!([2])] {
            let args = json!({"configs": [{"opt": 1}, entry]});
            let err = configs(&args).expect_err("a non-object entry is refused");
            assert!(err.contains("configs[1]"), "{err}");
        }
    }

    /// An empty list is its own mistake, not a grid whose every cell failed.
    #[test]
    fn test_configs_rejects_an_empty_list_with_its_own_message() {
        let err = configs(&json!({"configs": []})).expect_err("an empty list is refused");
        assert!(err.contains("at least one configuration"), "{err}");
    }

    #[test]
    fn test_configs_rejects_a_non_array_value() {
        assert!(configs(&json!({"configs": {"opt": 2}})).is_err());
    }

    /// A typo must not read as "no such effect".
    #[test]
    fn test_configs_rejects_an_unknown_transform() {
        let args = json!({"configs": [{"opt": 0, "without": ["licmm"]}]});
        assert!(configs(&args).is_err());
    }
}
