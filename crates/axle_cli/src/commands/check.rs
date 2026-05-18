//! `axle check` — run lex / parse / sema without code generation.

use axle_cli::pipeline;
use axle_cli::pipeline::PipelineOptions;
use std::fs;
use std::path::PathBuf;

pub(crate) fn check_command(input: &PathBuf, opts: PipelineOptions) -> Result<(), String> {
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    // Pipeline prints errors directly to stderr; we just propagate
    // the failure marker (empty error to suppress double-reporting).
    pipeline::run_check_pipeline_with_opts(&source, &path, opts).map_err(|_| String::new())?;

    use colored::*;
    println!("{}", "✓ Check successful".green());
    Ok(())
}
