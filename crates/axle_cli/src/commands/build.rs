//! `axle build` — compile a `.axle` source to the requested artefact
//! (binary / IR / bitcode / asm / object / HIR / AST dump).

use axle_cli::pipeline;
use axle_cli::pipeline::{EmitKind, PipelineOptions};
use std::path::PathBuf;

pub(crate) fn build_command(
    input: &PathBuf,
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
) -> Result<(), String> {
    // Resolve local sibling-module imports into one translation unit
    // (a single-file program is returned unchanged). Lex / parse errors
    // in any module are printed by the resolver itself.
    let source = axle_cli::project::resolve(input).map_err(|_| String::new())?;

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
