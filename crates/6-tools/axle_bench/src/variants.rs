//! What a benchmark measures: one variant per `(program, opt level)` — the
//! Axle input under the compiler being benched, under a `--baseline` compiler,
//! and each comparison language's own source.
//!
//! A comparison source is the one named explicitly (`--cpp-source`,
//! `--rust-source`) or, failing that, the sibling of the Axle input with the
//! language's extension — so comparison sources can live wherever the user
//! keeps them rather than beside every `.axle` file.
//!
//! A comparison that cannot run here — its compiler absent, its source missing
//! — is dropped with a warning before anything is built: the comparison is
//! best-effort, the Axle measurement is not.

use std::path::{Path, PathBuf};

use crate::consts::{
    BENCH_BIN_OPT_SEP, BENCH_BIN_SUFFIX_UNIX, BENCH_BIN_SUFFIX_WIN, BIN_CLANG, BIN_RUSTC,
    LANG_BASELINE,
};
use crate::error::msg;
use crate::lang::{
    build_axle_build_command, build_cpp_command, build_rust_command, probe_compiler, Lang,
};

/// Whether a variant's failure ends the benchmark or only drops the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stake {
    /// The Axle input itself: a failure is the benchmark's failure.
    Required,
    /// A comparison: a failure drops the variant with a warning.
    BestEffort,
}

/// One measured variant.
#[derive(Debug, Clone)]
pub(crate) struct Variant {
    /// The label in the report's language column.
    pub(crate) label: String,
    pub(crate) opt_level: u8,
    pub(crate) stake: Stake,
    /// The argv that builds the variant's binary.
    pub(crate) compile_cmd: Vec<String>,
    /// Where the build writes the binary each run executes.
    pub(crate) bin: PathBuf,
}

/// The inputs [`plan`] turns into variants.
pub(crate) struct PlanInputs<'a> {
    pub(crate) input: &'a Path,
    pub(crate) axle_bin: &'a Path,
    pub(crate) baseline: Option<&'a Path>,
    pub(crate) opt_levels: &'a [u8],
    /// Comparison languages, each with the source to use — `None` means the
    /// sibling of `input`.
    pub(crate) comparisons: &'a [(Lang, Option<PathBuf>)],
    /// Where the binaries are written.
    pub(crate) scratch: &'a Path,
    /// The `--target-cpu` every Axle build is given; `None` keeps the baseline.
    pub(crate) target_cpu: Option<&'a str>,
}

/// How a comparison language's toolchain turns a source into a binary at
/// an optimisation level: the argv to run.
type CompileCommand = fn(&Path, &Path, u8) -> Vec<String>;

/// The variants to measure, in report order: Axle at each level, the
/// baseline compiler at each level, then each comparison language at each
/// level — plus the warnings for the comparisons dropped up front.
pub(crate) fn plan(inputs: &PlanInputs<'_>) -> (Vec<Variant>, Vec<String>) {
    let mut variants = Vec::new();
    let mut warnings = Vec::new();
    for &opt in inputs.opt_levels {
        variants.push(axle_variant(
            inputs,
            inputs.axle_bin,
            Lang::Axle.as_str(),
            opt,
        ));
    }
    if let Some(baseline) = inputs.baseline {
        for &opt in inputs.opt_levels {
            variants.push(axle_variant(inputs, baseline, LANG_BASELINE, opt));
        }
    }
    for (lang, explicit) in inputs.comparisons {
        let (compiler, build): (_, CompileCommand) = match lang {
            Lang::Cpp => (BIN_CLANG, build_cpp_command),
            Lang::Rust => (BIN_RUSTC, build_rust_command),
            Lang::Axle => continue,
        };
        if probe_compiler(compiler).is_none() {
            warnings.push(msg::variant_compiler_missing(compiler));
            continue;
        }
        let source = explicit
            .clone()
            .unwrap_or_else(|| sibling_source(inputs.input, lang.source_extension()));
        if !source.exists() {
            warnings.push(msg::variant_source_missing(
                lang.as_str(),
                &source.display().to_string(),
            ));
            continue;
        }
        for &opt in inputs.opt_levels {
            let bin = bin_path_for(inputs.scratch, lang.as_str(), opt);
            let compile_cmd = build(&source, &bin, opt);
            variants.push(Variant {
                label: lang.as_str().to_string(),
                opt_level: opt,
                stake: Stake::BestEffort,
                compile_cmd,
                bin,
            });
        }
    }
    (variants, warnings)
}

fn axle_variant(inputs: &PlanInputs<'_>, compiler: &Path, label: &str, opt: u8) -> Variant {
    let bin = bin_path_for(inputs.scratch, label, opt);
    Variant {
        label: label.to_string(),
        opt_level: opt,
        stake: Stake::Required,
        compile_cmd: build_axle_build_command(compiler, inputs.input, &bin, opt, inputs.target_cpu),
        bin,
    }
}

/// The scratch binary of a variant: `<label><sep><opt><suffix>`, e.g.
/// `axle_O3_bench.exe`.
fn bin_path_for(scratch: &Path, label: &str, opt_level: u8) -> PathBuf {
    let suffix = if cfg!(windows) {
        BENCH_BIN_SUFFIX_WIN
    } else {
        BENCH_BIN_SUFFIX_UNIX
    };
    scratch.join(format!("{label}{BENCH_BIN_OPT_SEP}{opt_level}{suffix}"))
}

fn sibling_source(input: &Path, ext: &str) -> PathBuf {
    let mut p = input.to_path_buf();
    p.set_extension(ext);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs<'a>(
        comparisons: &'a [(Lang, Option<PathBuf>)],
        baseline: Option<&'a Path>,
    ) -> PlanInputs<'a> {
        PlanInputs {
            input: Path::new("dir/prog.axle"),
            axle_bin: Path::new("axle"),
            baseline,
            opt_levels: &[2, 3],
            comparisons,
            scratch: Path::new("scratch"),
            target_cpu: None,
        }
    }

    #[test]
    fn test_plan_gives_every_axle_build_the_target_cpu_and_no_other_language() {
        let comparisons = [(Lang::Cpp, None)];
        let mut planned = inputs(&comparisons, Some(Path::new("old/axle")));
        planned.target_cpu = Some("native");
        let (variants, _) = plan(&planned);
        for variant in &variants {
            let forwarded = variant.compile_cmd.iter().any(|a| a == "--target-cpu");
            let is_axle = variant.label == Lang::Axle.as_str() || variant.label == LANG_BASELINE;
            assert!(
                !is_axle || forwarded,
                "{} must be built for the target CPU: {:?}",
                variant.label,
                variant.compile_cmd
            );
            assert!(
                is_axle || !forwarded,
                "{} is built for the host by its own flags: {:?}",
                variant.label,
                variant.compile_cmd
            );
        }
    }

    #[test]
    fn test_sibling_source_swaps_extension() {
        let p = Path::new("/tmp/foo.axle");
        assert_eq!(sibling_source(p, "cpp"), PathBuf::from("/tmp/foo.cpp"));
    }

    #[test]
    fn test_plan_puts_axle_then_baseline_at_every_level() {
        let (variants, warnings) = plan(&inputs(&[], Some(Path::new("old/axle"))));
        let shape: Vec<(&str, u8)> = variants
            .iter()
            .map(|v| (v.label.as_str(), v.opt_level))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("axle", 2),
                ("axle", 3),
                (LANG_BASELINE, 2),
                (LANG_BASELINE, 3)
            ]
        );
        assert!(warnings.is_empty());
        assert_eq!(
            variants[2].compile_cmd[0], "old/axle",
            "the baseline compiler builds it"
        );
        assert_ne!(
            variants[0].bin, variants[2].bin,
            "each variant has its own binary"
        );
        assert!(variants.iter().all(|v| v.stake == Stake::Required));
    }

    #[test]
    fn test_plan_drops_a_comparison_whose_explicit_source_is_missing() {
        // Whether clang++ is installed decides which warning is given, never
        // whether the comparison survives: either way it cannot run.
        let comparisons = [(Lang::Cpp, Some(PathBuf::from("elsewhere/missing.cpp")))];
        let (variants, warnings) = plan(&inputs(&comparisons, None));
        assert!(variants.iter().all(|v| v.label == Lang::Axle.as_str()));
        assert_eq!(warnings.len(), 1);
    }
}
