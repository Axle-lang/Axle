//! `axle run` — build a file or a project to a native binary, run it, and exit
//! with its code, so shell `$?` works as expected. The program inherits this
//! process's environment and stdio streams and receives the trailing `-- args`
//! verbatim.
//!
//! The binary goes through the same link as `axle build`: a program calls into
//! the four runtime archives, which only the linker supplies, so a JIT fed the
//! bare module cannot resolve its first `axle_*` symbol. A file builds into a
//! private temporary directory; a project builds where `axle build` puts it,
//! through `build_project_command`. Both always build fresh — the incremental
//! cache is a `build`-only opt-in, so a stale binary is never run off a cache
//! hit.

use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitStatus};
use std::{env, fs};

use colored::Colorize;

use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_codegen::{NativeLeaves, OptLevel};

use super::{build_command, build_project_command, BuildCache, BuildIntent};

/// What `axle run` accepts that reaches the build.
pub(crate) struct RunOptions {
    /// Everything the command line said about the build: the level, the
    /// mode, and the link libraries. The project path resolves the profile
    /// with it, the single-file path compiles at the level it names.
    pub(crate) intent: BuildIntent,
    pub(crate) pie: bool,
    pub(crate) features: Vec<String>,
}

impl RunOptions {
    /// The build a run asks for: what the command line chose, and the
    /// pipeline options that carry the run-only settings.
    ///
    /// `run` carries no `--alloc-stats` (the tally would interleave with the
    /// program's own stderr), no profiler hooks (`axle profile` asks for those
    /// through `build`) and no `--codegen-units` (the default, sized from the
    /// program, is the answer for a build made to run).
    ///
    /// The intent keeps its own copy of the link lists: a project build
    /// merges them with every crate's `[link]` section after this point.
    fn into_build(self) -> (BuildIntent, PipelineOptions) {
        let RunOptions {
            intent,
            pie,
            features,
        } = self;
        let pipeline = PipelineOptions {
            opt_level: OptLevel::from_u8(intent.cli_level()),
            verbose: 0,
            timings: false,
            target: None,
            link_libs: intent.extra_libs.clone(),
            lib_paths: intent.extra_paths.clone(),
            target_cpu: None,
            target_features: None,
            pie,
            alloc_stats: false,
            native_leaves: NativeLeaves::Folded,
            profile: false,
            features,
            codegen_units: None,
        };
        (intent, pipeline)
    }
}

/// Build the file `input` into a temporary directory, run it, and exit with
/// its code.
pub(crate) fn run_command(input: &Path, opts: RunOptions, args: &[String]) -> Result<(), String> {
    // Per-process directory: two concurrent `axle run` invocations must not
    // overwrite each other's binary or delete each other's directory.
    let dir = env::temp_dir().join(format!("axle_run_{}", process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create temp directory: {e}"))?;

    let (_, pipeline) = opts.into_build();
    let outcome = build_and_run(input, &dir, pipeline, args);

    // Removed on every path, build failure included; the `process::exit`
    // below would skip a drop guard.
    if let Err(e) = fs::remove_dir_all(&dir) {
        eprintln!(
            "warning: failed to clean up temp directory {}: {}",
            dir.display(),
            e
        );
    }

    process::exit(exit_code_of(outcome?));
}

/// Build the project at `dir` where `axle build` would, run it, and exit with
/// its code. The project's own `[link]` libraries join the CLI's.
pub(crate) fn run_project_command(
    dir: &Path,
    opts: RunOptions,
    args: &[String],
) -> Result<(), String> {
    let (intent, pipeline) = opts.into_build();
    let binary = build_project_command(
        dir,
        None,
        EmitKind::Binary,
        pipeline,
        BuildCache::Rebuild,
        &intent,
    )?;
    println!("{}", format!("Running {binary}").cyan());
    process::exit(exit_code_of(run_binary(Path::new(&binary), args)?));
}

/// Build `input` into `dir` and run the binary with `args`. Split out so the
/// caller cleans `dir` up whichever step fails.
fn build_and_run(
    input: &Path,
    dir: &Path,
    opts: PipelineOptions,
    args: &[String],
) -> Result<ExitStatus, String> {
    let binary = binary_path(input, dir);
    let output = binary
        .to_str()
        .ok_or_else(|| format!("temporary path is not UTF-8: {}", binary.display()))?;
    build_command(input, output, EmitKind::Binary, opts, BuildCache::Rebuild)?;
    run_binary(&binary, args)
}

/// Run `binary` with `args`. The child inherits env + stdio: live streaming and
/// a working stdin, which a captured `.output()` would sever.
fn run_binary(binary: &Path, args: &[String]) -> Result<ExitStatus, String> {
    Command::new(binary)
        .args(args)
        .status()
        .map_err(|e| format!("Failed to run {}: {}", binary.display(), e))
}

/// `dir/<stem><exe suffix>` — the suffix, because a bare name does not
/// resolve as an executable on Windows.
fn binary_path(input: &Path, dir: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .map_or_else(|| "main".to_string(), |s| s.to_string_lossy().into_owned());
    dir.join(format!("{stem}{}", env::consts::EXE_SUFFIX))
}

/// The program's own code, or 1 when it was killed by a signal (Unix) or
/// ended abnormally (Windows).
fn exit_code_of(status: ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            match status.signal() {
                Some(sig) => eprintln!("error: the program was killed by signal {sig}"),
                None => eprintln!("error: the program exited abnormally"),
            }
        }
        #[cfg(not(unix))]
        {
            eprintln!("error: the program exited abnormally");
        }
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_binary_path_takes_the_source_stem_and_platform_suffix() {
        let path = binary_path(Path::new("demo/hello.axle"), Path::new("tmp"));
        assert_eq!(
            path,
            Path::new("tmp").join(format!("hello{}", env::consts::EXE_SUFFIX))
        );
    }

    #[test]
    fn test_binary_path_without_a_stem_falls_back_to_main() {
        let path = binary_path(Path::new(""), Path::new("tmp"));
        assert_eq!(
            path,
            Path::new("tmp").join(format!("main{}", env::consts::EXE_SUFFIX))
        );
    }
}
