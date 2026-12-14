//! Layer: L4 — Handlers.
//!
//! The target axes of a request: `target_cpu` and `target_features`, the two
//! flags `axle build` takes with the same names.
//!
//! Sema and codegen must read the same target. Sema plans lane widths and the
//! fusing licence against [`SimdCapabilities`], and the functions it plans for
//! carry the instruction set codegen gives them; a request that named a target
//! to one and not the other would measure a program no build produces. So a
//! [`Target`] is resolved once per request, handed to sema as its capabilities
//! and to codegen as its compiler, and travels in the [`super::Unit`] between.
//!
//! Entry: [`Target::of_args`]. Exit: [`Target::compiler`], [`Target::simd_capabilities`].

use serde_json::Value;

use axle_common::SimdCapabilities;

use axle_codegen::{Compiler, NativeTuning, OptLevel};

/// The `--target-cpu` value meaning "the machine compiling": host tuning, not a
/// CPU name LLVM would have to know.
const NATIVE_TARGET_CPU: &str = "native";

/// Joins the CPU and the feature list in a [`Target::label`]: a feature name
/// carries no sign requirement, so concatenation would fuse it into the CPU name.
const CPU_FEATURES_SEPARATOR: &str = "/";

/// A CPU and a feature string, each absent meaning the build default — the
/// portable baseline an `axle build` with no target flag resolves to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    /// `--target-cpu`: an LLVM CPU name, or `native`.
    pub cpu: Option<String>,
    /// `--target-features`: LLVM's `+avx2,-fma` list.
    pub features: Option<String>,
}

impl Target {
    /// Read `target_cpu` / `target_features` from a request. A value of another
    /// type is refused: reading `"target_cpu": 3` as absent would answer for the
    /// baseline while the caller believes the question named a CPU.
    pub fn of_args(args: &Value) -> Result<Target, String> {
        Ok(Target {
            cpu: Self::text(args, "target_cpu")?,
            features: Self::text(args, "target_features")?,
        })
    }

    fn text(args: &Value, key: &str) -> Result<Option<String>, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => Ok(Some(value.clone())),
            Some(other) => Err(format!("`{key}` must be a string, got {other}")),
        }
    }

    /// The compiler that carries only this target: the one place the CPU axis
    /// is decided, so the capabilities sema plans against and the compiler that
    /// emits cannot name different targets.
    fn base(&self, name: &str) -> Compiler {
        match self.cpu.as_deref() {
            Some(NATIVE_TARGET_CPU) => Compiler::new(name)
                .with_native_tuning(NativeTuning::Host)
                .with_target_cpu_attrs(None, self.features.clone()),
            _ => Compiler::new(name)
                .with_native_tuning(NativeTuning::Portable)
                .with_target_cpu_attrs(self.cpu.clone(), self.features.clone()),
        }
    }

    /// The SIMD capabilities of the code this target emits.
    pub fn simd_capabilities(&self) -> SimdCapabilities {
        self.base("simd_capabilities").simd_capabilities()
    }

    /// A codegen compiler for this target at `opt`, carrying the stdlib and
    /// runtime the CLI links.
    pub fn compiler(&self, name: &str, opt: OptLevel) -> Compiler {
        super::with_runtime(self.base(name).with_opt_level(opt))
    }

    /// A short label for a matrix cell, empty for the baseline.
    pub fn label(&self) -> String {
        match (&self.cpu, &self.features) {
            (None, None) => String::new(),
            (Some(cpu), None) => cpu.clone(),
            (None, Some(features)) => features.clone(),
            (Some(cpu), Some(features)) => format!("{cpu}{CPU_FEATURES_SEPARATOR}{features}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn test_target_of_args_defaults_to_the_baseline() {
        assert_eq!(Target::of_args(&json!({})), Ok(Target::default()));
    }

    #[test]
    fn test_target_of_args_reads_both_axes() {
        let target =
            Target::of_args(&json!({"target_cpu": "x86-64-v3", "target_features": "+fma"}))
                .expect("two strings are a target");
        assert_eq!(target.cpu.as_deref(), Some("x86-64-v3"));
        assert_eq!(target.features.as_deref(), Some("+fma"));
    }

    /// A mistyped axis is refused, never read as the baseline.
    #[test]
    fn test_target_of_args_refuses_a_non_string() {
        assert!(Target::of_args(&json!({"target_cpu": 3})).is_err());
    }

    /// An unsigned feature name must stay readable beside the CPU.
    #[test]
    fn test_target_label_separates_cpu_from_features() {
        let target = Target {
            cpu: Some("x86-64-v3".to_string()),
            features: Some("avx2".to_string()),
        };
        assert_eq!(target.label(), "x86-64-v3/avx2");
    }

    /// The axis is real: a CPU with FMA and one without answer differently, or
    /// the matrix would compare a build against itself.
    #[test]
    fn test_target_simd_capabilities_follow_the_cpu() {
        let baseline = Target::default().simd_capabilities();
        let v3 = Target {
            cpu: Some("x86-64-v3".to_string()),
            features: None,
        }
        .simd_capabilities();
        assert!(!baseline.has_fma, "the portable baseline has no FMA");
        assert!(v3.has_fma, "x86-64-v3 has FMA");
    }
}
