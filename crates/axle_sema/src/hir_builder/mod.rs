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

pub mod builtins;
pub mod ctx;
pub mod declaration_visitor;
pub mod stdlib_class;
pub mod escape;
pub mod exception_check;
pub mod expr;
pub mod function;
pub mod function_builder;
pub mod ownership_check;
pub mod range_check;
pub mod scope;
pub mod stmt;
pub mod flow;
mod passes;
pub mod return_type;
pub mod type_def;
pub mod types;

pub use ctx::SemaCtx;
pub use scope::{ScopeEnv, Symbol, SymbolKind};
pub use types::resolve_type;

use crate::SemanticError;
use axle_ast::{declaration::DeclarationKind, Program};
use axle_hir::HirProgram;

/// Entry point — convert an AST program to a `HirProgram`.
///
/// Two-pass so declaration order does not constrain references
/// (an `impl`-of-Interface struct may precede the interface; a
/// function may call another defined below it):
///
/// 1. **Pre-pass** — walk the AST, assign a `TypeId` to every
///    `StructDecl` / `ClassDecl` / `InterfaceDecl` / `EnumDecl` /
///    `TypeAliasDecl` and a `FunctionId` to every `FunctionDecl`
///    (plus class methods under `Class::method` mangled names).
///    No body is walked; only names. IDs are recorded in
///    `ctx.naming.types_by_name` / `ctx.naming.functions_by_name` so every
///    subsequent resolver step is position-independent.
///
/// 2. **Conversion pass** — walk again and convert each declaration
///    to its HIR counterpart. Stubs pushed in the same order slot
///    into the IDs allocated in pre-pass.
///
/// Errors accumulated in `ctx` become the `Err` variant; otherwise
/// we hand back the populated program.
/// Options controlling the HIR builder run. Audit v5 Phase N /
/// §15.5: collapses the four previous `build_hir*` entry points
/// (whose signatures only differed by two orthogonal flags) into a
/// single [`build_hir`] + `AnalyzeOptions` form.
#[derive(Default, Clone)]
pub struct AnalyzeOptions<'a> {
    /// Real stdlib metadata emitted by `axle_stdlib`'s build
    /// pipeline, or `None` to use the empty fallback (tests /
    /// early bring-up).
    pub stdlib_meta: Option<&'a axle_hir::stdlib_metadata::StdlibMetadata>,
    /// `true` when compiling a stdlib `.axle` source file.
    /// Suppresses `E0014` for exception types like `IOException`
    /// that are referenced in `throws` clauses but not declared as
    /// classes in the same file.
    pub is_stdlib_module: bool,
}

impl<'a> AnalyzeOptions<'a> {
    pub fn with_stdlib(meta: &'a axle_hir::stdlib_metadata::StdlibMetadata) -> Self {
        Self {
            stdlib_meta: Some(meta),
            is_stdlib_module: false,
        }
    }

    pub fn for_stdlib_module() -> Self {
        Self {
            stdlib_meta: None,
            is_stdlib_module: true,
        }
    }
}

pub fn build_hir(ast: &Program) -> Result<HirProgram, Vec<SemanticError>> {
    build_hir_with_opts(ast, AnalyzeOptions::default())
}

/// Variant of [`build_hir`] that feeds a real
/// `axle_hir::stdlib_metadata::StdlibMetadata` into `SemaCtx`. Used
/// by the CLI once it loads the real `stdlib_meta.bin` (audit §6.4).
pub fn build_hir_with_stdlib(
    ast: &Program,
    metadata: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> Result<HirProgram, Vec<SemanticError>> {
    build_hir_with_opts(ast, AnalyzeOptions::with_stdlib(metadata))
}

/// Variant of [`build_hir`] used when compiling a stdlib `.axle`
/// source. Sets `is_stdlib_module = true` in the `SemaCtx`.
pub fn build_hir_for_stdlib(ast: &Program) -> Result<HirProgram, Vec<SemanticError>> {
    build_hir_with_opts(ast, AnalyzeOptions::for_stdlib_module())
}

/// Unified entry point — every prior `build_hir*` funnels here.
pub fn build_hir_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>> {
    let mut ctx = match opts.stdlib_meta {
        Some(m) => SemaCtx::with_stdlib_metadata(m.clone()),
        None => SemaCtx::new(),
    };
    ctx.is_stdlib_module = opts.is_stdlib_module;
    build_with_ctx(ast, ctx)
}

fn build_with_ctx(ast: &Program, mut ctx: SemaCtx) -> Result<HirProgram, Vec<SemanticError>> {
    // Stdlib synthesis runs **first** so the ids it allocates on
    // `program.functions` / `program.types` take slots 0..N.
    // `passes::preregister_ids` then starts its reservation
    // counters from `len()` so user functions / types occupy N..,
    // keeping `functions_by_name` and `types_by_name` lookups
    // consistent with the positions `passes::lower_declarations`
    // ultimately pushes to.
    synthesize_imports(&mut ctx, ast);
    passes::preregister_ids(&mut ctx, ast);
    passes::preregister_signatures(&mut ctx, ast);
    passes::lower_declarations(&mut ctx, ast);

    let mut errors = ctx.take_errors();
    if errors.is_empty() {
        // HIR-based escape analysis: rewrite non-escaping HeapAlloc → StackAlloc.
        // This disconnects storage decisions from the AST-based pass5_ownership
        // and grounds them in the HIR itself (audit V3 §15).
        escape::promote_stack_allocations(&mut ctx.program);
        // Ownership diagnostics (E0280 / E0281) run on the finished
        // HIR — the AST-based `move_analysis` + `borrow_check` that
        // produced these in Analyzer.pass5_ownership are retired in
        // the same commit (audit V4 §18 Phase G.3).
        ownership_check::check(&ctx.program, &mut errors);
        // Checked-exception analysis (E0005) — replaces the AST-based
        // `analyzer::pass4_exceptions` (audit V4 §18 Phase G.4).
        exception_check::check(&ctx.program, &mut errors);
        // Control-flow validity + reachability (E0008 / E0013
        // break/continue outside loop, E0001 non-bool condition,
        // E0009 missing return value, E0001 missing return
        // statement). Split out of the old `type_check.rs` — see
        // coherence P-02. Replaces the AST-based
        // `pass2_typecheck::{check_return, check_function_body}`.
        flow::check(&ctx.program, &mut errors);
        // Return-expression type compatibility (E0001). Separate
        // from `flow::check` because it's a genuine type rule, not
        // a control-flow one.
        return_type::check(&ctx.program, &mut errors);
        // Range only supports the for-of / for-in iterable position.
        // Standalone `let r = 0..10;` is rejected at sema with a span
        // so the user doesn't get a spanless codegen Unsupported
        // (audit §3.6 / BUG-CG-31).
        range_check::check(&ctx.program, &mut errors);
        #[cfg(debug_assertions)]
        {
            ctx.program.assert_well_formed();
            ctx.program.validate_references();
        }
        if errors.is_empty() {
            Ok(ctx.program)
        } else {
            Err(errors)
        }
    } else {
        Err(errors)
    }
}

/// Pre-pass: walk every `import` / `use` directive and synthesise
/// the stdlib type / free-function signatures the user referenced.
///
/// Runs **before** `passes::preregister_ids` so the stdlib ids
/// occupy `program.functions[0..N]`; user ids reserved later start
/// from `N`, keeping `functions_by_name` lookups consistent with
/// the positions `lower_declarations` pushes to. Coherence P-03
/// moved the three `preregister_*` / `lower_declarations` passes
/// into `passes.rs`; this synthesis step stays here because it
/// isn't visitor-based.
///
/// Both the legacy `import { X } from "std/io";` and the new
/// `use std::io::X;` shapes (audit
/// `AXLE_IMPORTS_MIGRATION_ROADMAP.md`) route through
/// [`stdlib_class::synthesize`] by leaf name — the module path is
/// not consulted, so both syntaxes are equivalent at this stage.
fn synthesize_imports(ctx: &mut SemaCtx, ast: &Program) {
    for decl in &ast.declarations {
        match &decl.kind {
            DeclarationKind::Import(imp) => {
                for item in &imp.items {
                    stdlib_class::synthesize(ctx, &item.name, decl.span);
                }
            }
            DeclarationKind::Use(u) => {
                walk_use_tree(&u.tree, decl.span, &mut |name, span| {
                    stdlib_class::synthesize(ctx, name, span);
                });
            }
            _ => {}
        }
    }
}

/// Walk a [`axle_ast::UseTree`] and invoke `f(leaf_name, span)` for
/// every leaf the user brought into scope. Module-only bindings
/// (`use std::io;` — the `io` tail would map to a module at sema
/// time but no symbol) invoke `f` with the segment name too; today
/// the stdlib metadata lookup accepts either shape so a module name
/// that isn't a known symbol is harmlessly a no-op.
fn walk_use_tree(
    tree: &axle_ast::declaration::UseTree,
    span: axle_common::Span,
    f: &mut dyn FnMut(&str, axle_common::Span),
) {
    use axle_ast::declaration::{UseItem, UseTree};
    match tree {
        UseTree::Leaf { name, .. } => f(name, span),
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, .. } => f(name, span),
                    UseItem::Nested { tree, .. } => walk_use_tree(tree, span, f),
                }
            }
        }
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
