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

mod field_layouts;
mod lower_decls;
mod preregister_ids;
mod preregister_signatures;

pub(super) use field_layouts::preregister_field_layouts;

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
        u32::try_from(ctx.program.functions.len())
            .expect("function count exceeds u32 on this target"),
        u32::try_from(ctx.program.types.len()).expect("type count exceeds u32 on this target"),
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
    let mut v = lower_decls::LowerDeclarationsVisitor;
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

/// Push a `HirTypeDef` to `program.types`, allocating its `TypeId`
/// from the current vector length. Lower-pass uses this to commit
/// the resolved type definition once a struct / class / interface /
/// enum / alias has been walked.
pub(super) fn push_type(program: &mut HirProgram, def: HirTypeDef) {
    // Route through `add_type` so the `id == index` invariant
    // is enforced at the public API boundary.
    let _id = program.add_type(def);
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
    // globals, and existing imports. `is_name_taken` consolidates
    // the collision rule across all four maps.
    if !is_stdlib_synth {
        match ids.is_name_taken(alias) {
            // An existing import to the same original is the
            // idempotent path (e.g. `use std::io::println` listed
            // twice in two different `use` lists). Anything else is
            // a real conflict.
            Some(super::tables::ConflictKind::Import) => {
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

/// Classify `use` tree leaves into **symbol** imports (a specific
/// function / class / type) vs **module** imports (a Rust-style
/// namespace covering one or more stdlib modules).
///
/// Each leaf carries its full segment path (`use std::math::sqrt`
/// → `["std", "math", "sqrt"]`). A leaf is a *module* alias when
/// `segments.join("/")` either matches an existing stdlib module
/// path exactly (e.g. `std/math`) or is a strict prefix of one
/// (e.g. `std` is a prefix of `std/math`, `std/io`, …). Otherwise
/// it's treated as a symbol.
///
/// One `(alias, target)` pair recovered by `classify_use_bindings`:
/// for a symbol binding `target` is the original function/type name,
/// for a module alias `target` is the slash-joined namespace prefix.
pub(super) type UseBinding = (String, String);

/// Returns two vectors of [`UseBinding`]: the symbol bindings and
/// the module aliases.
pub(super) fn classify_use_bindings(
    decl_path: &[axle_ast::declaration::PathSegment],
    tree: &axle_ast::declaration::UseTree,
    stdlib: &axle_hir::stdlib_metadata::StdlibMetadata,
) -> (Vec<UseBinding>, Vec<UseBinding>) {
    let mut symbols = Vec::new();
    let mut modules = Vec::new();
    let prefix: Vec<String> = decl_path.iter().map(|s| s.name.clone()).collect();
    walk_use_classify(&prefix, tree, stdlib, &mut symbols, &mut modules);
    (symbols, modules)
}

fn walk_use_classify(
    prefix: &[String],
    tree: &axle_ast::declaration::UseTree,
    stdlib: &axle_hir::stdlib_metadata::StdlibMetadata,
    symbols: &mut Vec<(String, String)>,
    modules: &mut Vec<(String, String)>,
) {
    use axle_ast::declaration::{UseItem, UseTree};
    match tree {
        UseTree::Leaf { name, alias, .. } => {
            classify_leaf(prefix, name, alias, stdlib, symbols, modules)
        }
        UseTree::Group(items) => {
            for item in items {
                match item {
                    UseItem::Leaf { name, alias, .. } => {
                        classify_leaf(prefix, name, alias, stdlib, symbols, modules)
                    }
                    UseItem::Nested { segment, tree } => {
                        let mut extended: Vec<String> = prefix.to_vec();
                        extended.push(segment.name.clone());
                        walk_use_classify(&extended, tree, stdlib, symbols, modules);
                    }
                }
            }
        }
    }
}

/// Short import paths → their on-disk module path. The stdlib keeps a
/// thematic folder layout (`numeric/`, `system/`, `text/`, …) on disk —
/// the FFI mangling depends only on the file *stem*, so a short alias
/// resolves to the same symbols with zero ABI churn (audit §2.6 / E5).
/// `use std::math;` and `use std::math::sqrt;` both work; the long
/// `use std::numeric::math::…;` path keeps working unchanged.
pub(super) const MODULE_PATH_ALIASES: &[(&str, &str)] = &[
    ("std/math", "std/numeric/math"),
    ("std/random", "std/numeric/random"),
    ("std/process", "std/system/process"),
    ("std/env", "std/system/env"),
    ("std/sysinfo", "std/system/sysinfo"),
    ("std/cli", "std/system/cli"),
    ("std/log", "std/system/log"),
    ("std/regex", "std/text/regex"),
    ("std/boxing", "std/text/boxing"),
    ("std/datetime", "std/time/datetime"),
    ("std/util", "std/core/util"),
    ("std/path", "std/io/path"),
];

fn classify_leaf(
    prefix: &[String],
    name: &str,
    alias: &Option<String>,
    stdlib: &axle_hir::stdlib_metadata::StdlibMetadata,
    symbols: &mut Vec<(String, String)>,
    modules: &mut Vec<(String, String)>,
) {
    let local = alias.clone().unwrap_or_else(|| name.to_string());
    let full: Vec<String> = prefix
        .iter()
        .cloned()
        .chain(std::iter::once(name.to_string()))
        .collect();
    let joined = full.join("/");
    // Expand a short alias (`std/math` → `std/numeric/math`) so the
    // module form resolves against the real on-disk path.
    let resolved = MODULE_PATH_ALIASES
        .iter()
        .find(|(short, _)| *short == joined)
        .map(|(_, real)| (*real).to_string());
    let module_path = resolved.as_deref().unwrap_or(joined.as_str());
    let exact = stdlib.modules.iter().any(|m| m.path == module_path);
    let prefix_of_some = stdlib
        .modules
        .iter()
        .any(|m| m.path.starts_with(&format!("{}/", module_path)));
    if exact || prefix_of_some {
        modules.push((local, module_path.to_string()));
    } else {
        symbols.push((local, name.to_string()));
    }
}

// ── `synthesize_imports` stays in `mod.rs` — it's not visitor-based
//    and the logic is tight enough to live beside `build_with_ctx`.
