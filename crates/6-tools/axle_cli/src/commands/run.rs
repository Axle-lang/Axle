//! `axle run` — compile to LLVM IR, then execute via `lli` (LLVM JIT).
//! Exits with the program's own exit code so shell `$?` works as
//! expected. The program inherits this process's environment and
//! stdio streams, and receives the trailing `-- args` verbatim
//! (appended after the module path on the `lli` command line).

use axle_cli::pipeline;
use axle_cli::pipeline::PipelineOptions;
use std::fs;
use std::path::Path;
use std::process::Command;

pub(crate) fn run_command(
    input: &Path,
    opts: PipelineOptions,
    args: &[String],
) -> Result<(), String> {
    let source =
        axle_cli::project::resolve_file(input, &opts.target_facts()).map_err(|_| String::new())?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    let ir = pipeline::run_pipeline_with_opts(&source, &path, opts).map_err(|_| String::new())?;
    execute_ir_with_lli(&ir, args)
}

fn execute_ir_with_lli(ir: &str, args: &[String]) -> Result<(), String> {
    // Per-process temp directory: two concurrent `axle run` invocations
    // must not clobber a shared `module.ll` or delete each other's dir.
    let temp_dir = std::env::temp_dir().join(format!("axle_run_{}", std::process::id()));
    fs::create_dir_all(&temp_dir).map_err(|e| format!("Failed to create temp directory: {}", e))?;

    let outcome = write_ir_and_run(&temp_dir, ir, args);

    // Clean up on every path (write/spawn failure included); the
    // `std::process::exit` below would skip any RAII drop guard.
    if let Err(e) = fs::remove_dir_all(&temp_dir) {
        eprintln!(
            "warning: failed to clean up temp directory {}: {}",
            temp_dir.display(),
            e
        );
    }

    let status = outcome?;

    // Exit with the same code as lli, or 1 if the process was killed by a
    // signal (Unix) / exited abnormally (Windows).
    let exit_code = status.code().unwrap_or_else(|| {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            match status.signal() {
                Some(sig) => eprintln!("error: lli was killed by signal {}", sig),
                None => eprintln!("error: lli exited abnormally"),
            }
        }
        #[cfg(not(unix))]
        {
            eprintln!("error: lli exited abnormally");
        }
        1
    });
    std::process::exit(exit_code);
}

/// Write the module IR into `dir/module.ll` and execute it with `lli`,
/// returning the exit status. The child inherits env + stdio (live
/// streaming, working stdin — a captured `.output()` would sever
/// stdin and buffer everything until exit); the trailing user args
/// land after the module path, which `lli` forwards to the JIT'd
/// `main` as its argv. Split out so the caller can clean `dir` up on
/// both the success and failure paths.
fn write_ir_and_run(
    dir: &Path,
    ir: &str,
    args: &[String],
) -> Result<std::process::ExitStatus, String> {
    let ll_file = dir.join("module.ll");
    fs::write(&ll_file, ir).map_err(|e| format!("Failed to write IR file: {}", e))?;
    Command::new("lli")
        .arg(&ll_file)
        .args(args)
        .status()
        .map_err(|e| format!("Failed to run lli: {}", e))
}
