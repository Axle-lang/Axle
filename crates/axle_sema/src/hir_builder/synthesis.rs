//! Prelude / `use`-directive synthesis pre-passes.
//!
//! Both helpers run before `passes::preregister_ids`, so the stdlib
//! ids they inject occupy `program.functions[0..N]` while user ids
//! reserved later start from `N`. This keeps `functions_by_name`
//! lookups consistent with the positions `lower_declarations`
//! pushes to.

use super::ctx::LowerCtx;
use super::passes;
use super::stdlib_class;
use axle_ast::{declaration::DeclarationKind, Program};

/// Walk every `use` directive in `ast` and synthesise the stdlib
/// type / free-function signatures the user referenced.
///
/// Each directive's leaf names route through
/// [`stdlib_class::synthesize`]; the module path itself is not
/// consulted — the stdlib metadata lookup accepts plain leaf
/// names.
pub(super) fn synthesize_imports(ctx: &mut LowerCtx, ast: &Program) {
    for decl in &ast.declarations {
        if let DeclarationKind::Use(u) = &decl.kind {
            // Snapshot the metadata behind a clone so the
            // classifier doesn't fight the `&mut ctx` borrow that
            // `synthesize_module_namespace` needs.
            let stdlib = ctx.stdlib_meta.clone();
            let (symbols, modules) = passes::classify_use_bindings(&u.path, &u.tree, &stdlib);
            for (_alias, original) in &symbols {
                stdlib_class::synthesize(ctx, original, decl.span);
            }
            for (alias, prefix) in &modules {
                stdlib_class::synthesize_module_namespace(ctx, alias, prefix, decl.span);
            }
        }
    }
}

/// Auto-import every name in `stdlib_meta.prelude.free_functions`
/// + `stdlib_meta.prelude.builtin_classes` so user code can call
///   them without an explicit `use std::module::name;` directive.
///
/// Without this, prelude entries declared in
/// `axle_stdlib/axle/prelude.toml` would be visible only as
/// metadata — sema's identifier resolver wouldn't find them and
/// every `cwd()` / `pid()` call site would surface as
/// `undefined variable`. The hardcoded builtins (`print` /
/// `println` / `exit` / `sleep` / `now`) bypass this path because
/// they live in `axle_hir::builtins::BUILTIN_NAMES`.
///
/// Exception hierarchy + the rest of the stdlib types reach user
/// code via lazy synthesis at the point of first reference
/// (`class MyError extends Exception` →
/// `lower_class_inheritance` → `synthesize`; `throws X` /
/// `catch (X e)` → the type resolver's `resolve_unknown_named`
/// fallback).
pub(super) fn synthesize_prelude(ctx: &mut LowerCtx) {
    let span = axle_diagnostics::Span::Source(axle_diagnostics::SourceSpan::new(
        axle_diagnostics::SourceId::ANONYMOUS,
        0,
        0,
    ));
    // Snapshot the names so we can iterate without holding a
    // borrow on `ctx.stdlib_meta`.
    let free_fns: Vec<String> = ctx
        .stdlib_meta
        .prelude
        .free_functions
        .keys()
        .cloned()
        .collect();
    for name in free_fns {
        stdlib_class::synthesize(ctx, &name, span);
    }
    // Auto-synthesise every class listed under `[builtin_classes]`
    // in the prelude. The list is the canonical source of "what
    // does the compiler treat as a built-in class" — sema doesn't
    // know any class names directly. Adding a class to the toml
    // is enough to make it reachable bare-name AND give its
    // builtin-named methods (print / println / …) the typed-
    // variadic dispatch path.
    let builtin_classes: Vec<String> = ctx
        .stdlib_meta
        .prelude
        .builtin_classes
        .keys()
        .cloned()
        .collect();
    for name in builtin_classes {
        stdlib_class::synthesize(ctx, &name, span);
    }
}
