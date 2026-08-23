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
//! The helpers take only the slices of state they actually touch —
//! `&mut IdTable` for the name maps, `&mut Vec<SemanticError>` for
//! the diagnostic sink, `&mut HirProgram` for the type table —
//! instead of the whole `&mut LowerCtx`. This surfaces the real
//! dependencies in their signatures and lets future phases compose
//! against `IdTable` / `SignatureTable` without dragging the rest of
//! `LowerCtx`.

use super::tables;

mod field_layouts;
mod global_const_eval;
mod inheritance_check;
mod lower_decls;
mod preregister_ids;
mod preregister_signatures;
mod use_tree;
mod xcrate;

pub(super) use field_layouts::preregister_field_layouts;
pub(super) use inheritance_check::check_inheritance;
pub(crate) use use_tree::{classify_use_bindings, SymbolImport};
pub(crate) use xcrate::collect_use_leaves;

use super::ctx::{IdTable, LowerCtx};
use super::declaration_visitor;
use crate::error::SemanticError;
use axle_ast::Program;
use axle_diagnostics::Span;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{FunctionId, TypeId};

// ── Pass entry points (pub(super) — called from `build_with_ctx`) ─────────

/// Pass 1 — assign a `FunctionId` / `TypeId` to every declaration,
/// pushing a placeholder `HirFunction` for each so nested-fn walks
/// during pass 3 don't collide with an outer's reserved slot.
pub(super) fn preregister_ids(ctx: &mut LowerCtx, ast: &Program) {
    // User ids land **after** anything `synthesize_imports` already
    // pushed: each `take_*` reserves the slot at the current table
    // length, so user functions / types never reuse a slot a
    // stdlib-synthesised extern "C" fn occupies (which would point the
    // user's callers at the wrong target). No counter to seed — the id
    // is the table length at push time.
    //
    // The trait + class maps let pass 1 reserve a `FunctionId` for every
    // defaulted trait method a class omits (the graft decision), so a call
    // lowered before the class resolves the default.
    let mut v = preregister_ids::RegisterVisitor {
        traits: trait_decl_map(ast),
        classes: class_decl_map(ast),
    };
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Index the unit's `trait` declarations by name (whole-unit, not
/// declaration order) so the graft passes reach a trait's AST-only default
/// bodies regardless of where the implementing class sits.
fn trait_decl_map(
    ast: &Program,
) -> std::collections::HashMap<&str, &axle_ast::declaration::TraitDecl> {
    ast.declarations
        .iter()
        .filter_map(|d| match &d.kind {
            axle_ast::declaration::DeclarationKind::Trait(t) => Some((t.name.as_str(), t)),
            _ => None,
        })
        .collect()
}

/// Index the unit's `class` declarations by name so the graft decision can
/// walk a class's AST base chain to tell whether a method is provided
/// (inherited) before grafting a trait default for it.
fn class_decl_map(
    ast: &Program,
) -> std::collections::HashMap<&str, &axle_ast::declaration::ClassDecl> {
    ast.declarations
        .iter()
        .filter_map(|d| match &d.kind {
            axle_ast::declaration::DeclarationKind::Class(c) => Some((c.name.as_str(), c)),
            _ => None,
        })
        .collect()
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
    // Index trait declarations by name so a class's omitted-but-defaulted
    // trait method can reach the (AST-only) default body when it is grafted.
    let traits = trait_decl_map(ast);
    let mut v = lower_decls::LowerDeclarationsVisitor { traits };
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

// ── Private helpers shared across passes ──────────────────────────────────

/// Insert a fresh `(name → FunctionId)` mapping. Records `E0003` if the
/// name was already registered — both a function-vs-function duplicate
/// and a cross-namespace clash with an existing global / type / import,
/// which the function map alone cannot see.
pub(super) fn reg_fn(
    ids: &mut IdTable,
    errors: &mut Vec<SemanticError>,
    key: String,
    id: FunctionId,
    span: Span,
) {
    if matches!(
        ids.is_name_taken(&key),
        Some(
            tables::ConflictKind::Global
                | tables::ConflictKind::Type
                | tables::ConflictKind::Import
        )
    ) {
        errors.push(SemanticError::duplicate_declaration(&key, span));
        return;
    }
    if ids.try_insert_function(key.clone(), id) {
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
    if ids.try_insert_type(name.clone(), id) {
        errors.push(SemanticError::duplicate_declaration(&name, span));
    }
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
        || stdlib.find_trait_any_module(orig).is_some()
        || stdlib.find_enum_any_module(orig).is_some()
        || stdlib
            .modules
            .iter()
            .any(|m| m.hir.functions.iter().any(|f| f.name == orig));
    // Imports compete in the same namespace as functions, types,
    // globals, and existing imports. `is_name_taken` consolidates
    // the collision rule across all four maps.
    if !is_stdlib_synth {
        match ids.is_name_taken(alias) {
            // An existing import to the same original is the
            // idempotent path (e.g. `use std::io::println` listed
            // twice in two different `use` lists). Anything else is
            // a real conflict.
            Some(tables::ConflictKind::Import) => {
                if let Some(existing) = ids.lookup_import(alias) {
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
    ids.insert_import(alias.to_string(), orig.to_string());
}

// ── `synthesize_imports` stays in `mod.rs` — it's not visitor-based
//    and the logic is tight enough to live beside `build_with_ctx`.
