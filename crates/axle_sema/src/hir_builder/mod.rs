//! AST → HIR construction.
//!
//! Audit §5.1 / §7 Phase 4. `build_hir` is the (eventual) replacement
//! for `axle_sema::analyze` — it consumes a pure AST and produces an
//! owned [`HirProgram`] without mutating the input.
//!
//! This module is currently a **skeleton**: only the entry point and
//! the expression dispatcher are present. Conversion is filled in
//! theme by theme (literals, unary, binary, …) — see the subsequent
//! commits in this series.
//!
//! During the migration, the existing `analyze()` pipeline keeps
//! running unchanged; nothing calls `build_hir` from production
//! code yet.

pub mod ctx;
pub mod expr;
pub mod function;
pub mod scope;
pub mod stmt;
pub mod types;

pub use ctx::SemaCtx;
pub use scope::{ScopeEnv, Symbol, SymbolKind};
pub use types::resolve_type;

use crate::SemanticError;
use axle_ast::{declaration::DeclarationKind, Program};
use axle_hir::HirProgram;

/// Entry point — convert an AST program to a `HirProgram`.
///
/// Walks the top-level declarations. For each `DeclarationKind` we
/// delegate to the matching thematic builder:
///
/// - `Function` → [`function::convert`], then
///   [`HirProgram::push_function`] to register it.
/// - Other item kinds (struct, class, interface, enum, type alias,
///   import, export, impl block, top-level variable) fall through
///   for now; each will wire in as the corresponding builder
///   lands (follow-up sessions).
///
/// Errors accumulated in `ctx` become the `Err` variant; otherwise
/// we hand back the populated program.
pub fn build_hir(ast: &Program) -> Result<HirProgram, Vec<SemanticError>> {
    let mut ctx = SemaCtx::new();
    for decl in &ast.declarations {
        match &decl.kind {
            DeclarationKind::Function(f) => {
                let hf = function::convert(&mut ctx, f, decl.span);
                ctx.program.push_function(hf);
            }
            // Remaining declaration kinds will plug in with their
            // own thematic builders in upcoming sessions.
            _ => {}
        }
    }
    let errors = ctx.take_errors();
    if errors.is_empty() {
        Ok(ctx.program)
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Span;

    #[test]
    fn build_hir_returns_empty_program_for_empty_ast() {
        let ast = Program::empty(Span::dummy());
        let hir = build_hir(&ast).expect("empty program should not error");
        assert!(hir.functions.is_empty());
        assert!(hir.types.is_empty());
        assert!(hir.lambdas.is_empty());
    }
}
