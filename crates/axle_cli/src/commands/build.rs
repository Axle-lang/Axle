//! `axle build` — compile a `.axle` source to the requested artefact
//! (binary / IR / bitcode / asm / object / HIR / AST dump).

use axle_cli::pipeline;
use axle_cli::pipeline::{EmitKind, PipelineOptions};
use std::fs;
use std::path::PathBuf;

pub(crate) fn build_command(
    input: &PathBuf,
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
) -> Result<(), String> {
    let source = fs::read_to_string(input)
        .map_err(|e| format!("Failed to read {}: {}", input.display(), e))?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    pipeline::compile_emit_with_opts(&source, &path, output, emit, opts)
        .map_err(|_| String::new())?;

    use colored::*;
    println!("{}", "✓ Build successful".green());
    Ok(())
}
