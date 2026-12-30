//! Declaration-level work over the AST, in two roles, plus the table helpers
//! both reach for.
//!
//! **Vetting**, before a name is registered (`LoweringOptions::vet_and_select`):
//! `annotation_check` and `target_filter` read the raw AST;
//! `declared_bindings` is the same selection for a caller holding the AST
//! alone; `link_libs` and `native_symbol_collision` read what the selected
//! declarations import.
//!
//! **Lowering passes**, each a `DeclarationVisitor` walked across one crate's
//! AST by `lowering::per_crate`:
//!
//! - **Pass 1.** [`preregister_ids`] reserves a `FunctionId` / `TypeId` slot per
//!    declaration, so forward and mutually-recursive references resolve by id,
//!    not by declaration order.
//! - **Pass 2.** [`preregister_signatures`] fills the placeholder functions with their
//!    parameter and return types.
//! - **Pass 2.5.** [`preregister_field_layouts`] and [`preregister_method_tables`] record
//!    every class's flattened layout and method table, base first, so a body
//!    lowered before a later class still resolves inherited access.
//! - **Pass 2.6.** [`check_inheritance`] validates the extends graph once every class id is
//!    registered.
//! - **Pass 2.7.** [`preregister_inheritance`] resolves every class's and exception's
//!    `: Base, Trait` clause onto its reserved slot, so a body lowered before a
//!    later class still sees what that class extends and declares.
//! - **Pass 2.8.** [`define_enums`] writes every enum's definition, so a body lowered
//!    before a later enum builds and matches its variants.
//! - **Pass 3.** [`lower_declarations`] builds each `HirFunction` / `HirTypeDef`,
//!    overwriting the placeholders from pass 1.
//!
//! The helpers take the slice of state they touch (`&mut IdTable`,
//! `&mut Vec<SemanticError>`) rather than the whole `&mut LowerCtx`, which
//! keeps their dependencies visible in the signature.

use std::collections::HashMap;

use axle_ast::declaration::{ClassDecl, DeclarationKind, TraitDecl};

use super::tables;

pub(crate) mod annotation_check;
mod class_statics;
pub(crate) mod declared_bindings;
mod enum_definitions;
mod field_layouts;
mod folded_const;
mod global_const_eval;
mod global_const_fold;
mod global_const_literals;
mod global_const_operands;
mod global_constants;
mod impl_index;
mod inheritance_check;
mod inheritance_clause;
pub mod link_libs;
mod lower_decls;
mod method_tables;
mod native_symbol_collision;
mod preregister_ids;
mod preregister_reserve;
mod preregister_signatures;
mod register_refusals;
pub(crate) mod target_filter;
mod use_tree;
mod xcrate;

pub(crate) use field_layouts::preregister_field_layouts;
pub(crate) use inheritance_check::check_inheritance;
pub(crate) use method_tables::preregister_method_tables;
pub(super) use register_refusals::reject_reserved_fn_name;
pub(super) use use_tree::{classify_use_bindings, SymbolImport};
pub(crate) use xcrate::collect_use_leaves;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, TypeId};

use axle_ast::program::Program;
use axle_hir_exports::StdlibMetadata;

use super::ctx::{IdTable, LowerCtx};
use super::declaration_visitor;
use crate::error::SemanticError;

// ── Pass entry points, called from the per-crate loop of `Lowering` ───────

/// Pass 1 — assign a `FunctionId` / `TypeId` to every declaration,
/// pushing a placeholder `HirFunction` for each so nested-fn walks
/// during pass 3 don't collide with an outer's reserved slot.
pub(crate) fn preregister_ids(ctx: &mut LowerCtx, ast: &Program) {
    // User ids land **after** anything `synthesize_imports` already pushed: each
    // `take_*` reserves the slot at the current table length, so a user function
    // / type never reuses a slot a stdlib-synthesised extern "C" fn occupies,
    // which would point a caller at the wrong target. No counter to seed; the id
    // is the table length at push. The trait + class maps let pass 1 reserve a
    // `FunctionId` for every defaulted trait method a class omits (the graft
    // decision), so a call lowered before the class resolves the default.
    let mut v = preregister_ids::RegisterVisitor {
        traits: trait_decl_map(ast),
        classes: class_decl_map(ast),
        constants: global_constants::GlobalConstants::of_unit(ast),
        impls: impl_index::ImplIndex::of_unit(ast),
    };
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
    // One uncatalogued C symbol, one binding per crate: refuse the second
    // top-level `extern "C" fn` that reaches one, before any body is lowered.
    native_symbol_collision::reject_duplicate_native_symbols(ctx, ast);
}

/// Index the unit's `trait` declarations by name (whole-unit, not
/// declaration order) so the graft passes reach a trait's AST-only default
/// bodies regardless of where the implementing class sits.
fn trait_decl_map(ast: &Program) -> HashMap<&str, &TraitDecl> {
    ast.declarations
        .iter()
        .filter_map(|d| match &d.kind {
            DeclarationKind::Trait(t) => Some((t.name.as_str(), t)),
            _ => None,
        })
        .collect()
}

/// Index the unit's `class` declarations by name so the graft decision can
/// walk a class's AST base chain to tell whether a method is provided
/// (inherited) before grafting a trait default for it.
fn class_decl_map(ast: &Program) -> HashMap<&str, &ClassDecl> {
    ast.declarations
        .iter()
        .filter_map(|d| match &d.kind {
            DeclarationKind::Class(c) => Some((c.name.as_str(), c)),
            _ => None,
        })
        .collect()
}

/// Pass 2 — fill pre-reserved placeholders with resolved return-type
/// and param-type information. Lets forward references and recursive
/// calls resolve against the real signature before pass 3 lowers
/// bodies.
pub(crate) fn preregister_signatures(ctx: &mut LowerCtx, ast: &Program) {
    let mut v = preregister_signatures::SignatureVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Pass 2.7 — resolve every class's and exception's inheritance clause before
/// any body lowers. See [`inheritance_clause`].
pub(crate) fn preregister_inheritance(ctx: &mut LowerCtx, ast: &Program) {
    let mut v = inheritance_clause::InheritanceClauseVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Pass 2.8 — write every enum's definition before any body lowers. See
/// [`enum_definitions`].
pub(crate) fn define_enums(ctx: &mut LowerCtx, ast: &Program) {
    let mut v = enum_definitions::EnumDefinitionVisitor;
    declaration_visitor::walk_declarations(ctx, ast, &mut v);
}

/// Pass 3 — walk each declaration and lower its body, overwriting
/// the placeholder pushed in pass 1 via
/// [`axle_hir::program::HirProgram::set_function`].
pub(crate) fn lower_declarations(ctx: &mut LowerCtx, ast: &Program) {
    // Index trait declarations by name so a class's omitted-but-defaulted
    // trait method can reach the (AST-only) default body when it is grafted.
    let traits = trait_decl_map(ast);
    let impls = impl_index::ImplIndex::of_unit(ast);
    let mut v = lower_decls::LowerDeclarationsVisitor { traits, impls };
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

/// One name an `import` or a `use` directive brings into scope.
pub(super) struct ImportBinding<'a> {
    /// The name the directive makes visible.
    pub(super) alias: &'a str,
    /// The declaration the alias stands for.
    pub(super) original_name: &'a str,
    /// The directive's position, for a collision.
    pub(super) span: Span,
}

/// Register an [`ImportBinding`] produced by
/// either an `import` or a `use` directive. Shared alias-collision /
/// dedup logic so the two front-ends stay in lockstep: stdlib-
/// synthesised names skip the collision check (the directive is
/// what asked for them); duplicates of the same original are
/// silently deduped; anything else with a conflicting alias is
/// `E0003`.
pub(super) fn register_import_binding(
    ids: &mut IdTable,
    stdlib: &StdlibMetadata,
    errors: &mut Vec<SemanticError>,
    binding: ImportBinding<'_>,
) {
    let ImportBinding {
        alias,
        original_name,
        span,
    } = binding;
    let is_stdlib_synth = stdlib.declares_anywhere(original_name);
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
                    if existing != original_name {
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
    ids.insert_import(alias.to_string(), original_name.to_string());
}
