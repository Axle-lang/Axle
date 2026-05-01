//! Three sequential declaration-level passes run by `build_with_ctx`.
//!
//! Each pass is a `DeclarationVisitor` walked across the AST:
//!
//! 1. [`preregister_ids`] — seed `FunctionId` / `TypeId` slots so
//!    forward references and mutually-recursive declarations resolve
//!    by id, not by declaration order.
//! 2. [`preregister_signatures`] — fill the pre-reserved placeholder
//!    functions with their parameter types + return type so
//!    `calls::resolve_return_type` sees the real arity / shape even
//!    for forward references.
//! 3. [`lower_declarations`] — walk each declaration and build its
//!    `HirFunction` / `HirTypeDef` body, overwriting the placeholders
//!    at the ids reserved in pass 1.
//!
//! Vague 2.3 of the rearchitecture (cf. `AXLE_REARCHITECTURE.md` §3.3
//! / F-02) narrowed the helpers to take only the slices of state they
//! actually touch — `&mut IdTable` for the name maps, `&mut
//! Vec<SemanticError>` for the diagnostic sink, `&mut HirProgram` for
//! the type table — instead of the whole `&mut LowerCtx`. Moving them
//! off the god object surfaces the real dependencies in their
//! signatures and lets future phases compose against `IdTable` /
//! `SignatureTable` without dragging the rest of `LowerCtx`.
//!
//! Maintenance ultime C.1 split the original 719-line
//! `passes.rs` into per-pass sub-modules. Each visitor still
//! implements `DeclarationVisitor` against `&mut LowerCtx`; only the
//! file boundary changed.

mod lower_decls;
mod preregister_ids;
mod preregister_signatures;

use super::ctx::{IdTable, LowerCtx};
use super::declaration_visitor;
use crate::error::SemanticError;
use axle_ast::Program;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{FunctionId, HirProgram, HirTypeDef, TypeId};

// ── Pass entry points (pub(super) — called from `build_with_ctx`) ─────────

/// Pass 1 — assign a `FunctionId` / `TypeId` to every declaration,
/// pushing a placeholder `HirFunction` for each so nested-fn walks
/// during pass 3 don't collide with an outer's reserved slot.
pub(super) fn preregister_ids(ctx: &mut LowerCtx, ast: &Program) {
    // Seed the counters from the current program size so that
    // user-declared functions / types take ids **after** any
    // synthesised by `synthesize_imports`. Without this, every
    // user function would reserve an id already occupied by a
    // stdlib-synthesised native fn and `functions_by_name` would
    // point the user's callers at the wrong target.
    let mut v = preregister_ids::RegisterVisitor::new(
        ctx.program.functions.len() as u32,
        ctx.program.types.len() as u32,
    );
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Pass 2 — fill pre-reserved placeholders with resolved return-type
/// and param-type information. Lets forward references and recursive
/// calls resolve against the real signature before pass 3 lowers
/// bodies.
pub(super) fn preregister_signatures(ctx: &mut LowerCtx, ast: &Program) {
    let mut v = preregister_signatures::SignatureVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Pass 3 — walk each declaration and lower its body, overwriting
/// the placeholder pushed in pass 1 via
/// [`axle_hir::HirProgram::set_function`].
pub(super) fn lower_declarations(ctx: &mut LowerCtx, ast: &Program) {
    let mut v = lower_decls::LowerVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

// ── Private helpers shared across passes ──────────────────────────────────

/// Insert a fresh `(name → FunctionId)` mapping. Records `E0003` if
/// the name was already registered.
pub(super) fn reg_fn(
    ids: &mut IdTable,
    errors: &mut Vec<SemanticError>,
    key: String,
    id: FunctionId,
    span: Span,
) {
    if ids.functions_by_name.insert(key.clone(), id).is_some() {
        errors.push(SemanticError::duplicate_declaration(&key, span));
    }
}

/// Insert a fresh `(name → TypeId)` mapping. Records `E0003` on
/// duplicate.
pub(super) fn reg_type(
    ids: &mut IdTable,
    errors: &mut Vec<SemanticError>,
    name: String,
    id: TypeId,
    span: Span,
) {
    if ids.types_by_name.insert(name.clone(), id).is_some() {
        errors.push(SemanticError::duplicate_declaration(&name, span));
    }
}

/// Push a `HirTypeDef` to `program.types`, allocating its `TypeId`
/// from the current vector length. Lower-pass uses this to commit
/// the resolved type definition once a struct / class / interface /
/// enum / alias has been walked.
pub(super) fn push_type(program: &mut HirProgram, def: HirTypeDef) {
    let expected_id = TypeId::new(program.types.len() as u32);
    program.types.push((expected_id, def));
}

/// Register an `(alias_in_scope, original_name)` pair produced by
/// either an `import` or a `use` directive. Shared alias-collision /
/// dedup logic so the two front-ends stay in lockstep: stdlib-
/// synthesised names skip the collision check (the directive is
/// what asked for them); duplicates of the same original are
/// silently deduped; anything else with a conflicting alias is
/// `E0004`.
pub(super) fn register_import_binding(
    ids: &mut IdTable,
    stdlib: &StdlibMetadata,
    errors: &mut Vec<SemanticError>,
    alias: &str,
    orig: &str,
    span: Span,
) {
    let is_stdlib_synth = stdlib.find_class_any_module(orig).is_some()
        || stdlib
            .modules
            .iter()
            .any(|m| m.hir.functions.iter().any(|f| f.name == orig));
    // Imports compete in the same namespace as functions, types,
    // globals, and existing imports. Pre-fix this check only looked
    // at functions + types — `let foo = 0; use std::io::foo;` would
    // silently shadow the global. `is_name_taken` consolidates the
    // collision rule across all four maps (audit S-10 / D-02).
    if !is_stdlib_synth {
        match ids.is_name_taken(alias) {
            // An existing import to the same original is the
            // idempotent path (e.g. `use std::io::println` listed
            // twice in two different `use` lists). Anything else is
            // a real conflict.
            Some(super::tables::ConflictKind::Import) => {
                if let Some(existing) = ids.imports_by_name.get(alias) {
                    if existing != orig {
                        errors.push(SemanticError::duplicate_declaration(alias, span));
                    }
                    return;
                }
            }
            Some(_) => {
                errors.push(SemanticError::duplicate_declaration(alias, span));
                return;
            }
            None => {}
        }
    }
    ids.imports_by_name
        .insert(alias.to_string(), orig.to_string());
}

/// Flatten a `UseTree` into `(alias_in_scope, original_name)` pairs.
/// The path prefix is ignored — stdlib metadata lookup is
/// module-path-agnostic.
pub(super) fn collect_use_bindings(
    tree: &axle_ast::declaration::UseTree,
    out: &mut Vec<(String, String)>,
) {
    use axle_ast::declaration::{UseItem, UseTree};
    match tree {
        UseTree::Leaf { name, alias, .. } => {
            let local = alias.clone().unwrap_or_else(|| name.clone());
            out.push((local, name.clone()));
        }
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        let local = alias.clone().unwrap_or_else(|| name.clone());
                        out.push((local, name.clone()));
                    }
                    UseItem::Nested { tree, .. } => collect_use_bindings(tree, out),
                }
            }
        }
    }
}

// ── `synthesize_imports` stays in `mod.rs` — it's not visitor-based
//    and the logic is tight enough to live beside `build_with_ctx`.
