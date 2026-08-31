//! The front-end round trip the guards in this crate are written against.
//!
//! Every module here derives a fact by walking a `HirProgram`, and a fact
//! derived from HIR someone assembled by hand only proves the code agrees with
//! the author's model of sema. The models drift: a test that parks a function's
//! last statement in `stmts` describes a body sema never produces, and an
//! optimisation gated on the real shape can be dead program-wide with every
//! assertion green.
//!
//! So the guards that claim something about a *program* lower real `.axle`
//! source through the whole pipeline. The ones that claim something about a
//! single transfer function keep their hand-built input, where the shape is the
//! point.

use axle_sema::{analyze_with_opts, AnalyzeOptions, HirProgram, SemanticResult};

/// The embedded stdlib metadata, decoded once per test binary, so a fixture
/// sees the prelude a real compilation sees rather than an empty one.
fn stdlib_metadata() -> &'static axle_hir::stdlib_metadata::StdlibMetadata {
    use std::sync::OnceLock;
    static CELL: OnceLock<axle_hir::stdlib_metadata::StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
            .expect("test harness: stdlib_meta.bin failed to deserialise")
    })
}

/// Lower `source` to HIR exactly as the compiler does, minus the entry-point
/// requirement: most fixtures here are a class or a free function, and demanding
/// a stub `main` in each would put noise in every guard.
pub fn analyze_code(source: &str) -> SemanticResult<HirProgram> {
    let tokens = axle_lexer::tokenize(source).map_err(|_| vec![])?;
    let program = axle_parser::parse(tokens).map_err(|_| vec![])?;
    analyze_with_opts(
        &program,
        AnalyzeOptions::with_stdlib(stdlib_metadata()).with_require_main(false),
    )
}
