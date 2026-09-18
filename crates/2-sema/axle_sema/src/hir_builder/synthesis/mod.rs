//! Prelude / `use`-directive synthesis passes.
//!
//! The three pre-passes run before `passes::preregister_ids`, so the stdlib
//! ids they inject occupy `program.functions[0..N]` while user ids
//! reserved later start from `N`. This keeps `functions_by_name`
//! lookups consistent with the positions `lower_declarations`
//! pushes to. [`close_exception_hierarchy`] runs at the other end: it asks
//! what the program already names.

mod referenced_types;

use std::collections::HashSet;

use axle_ast::{declaration::DeclarationKind, Program};
use axle_diagnostics::{SourceId, SourceSpan, Span};
use axle_hir::stdlib_metadata::StdlibKind;
use axle_hir::HirTypeDef;

use super::ctx::LowerCtx;
use super::{declaration_visitor, passes, stdlib_class};
use referenced_types::collect_referenced_types;

/// Walk every `use` directive in `ast` and synthesise the stdlib
/// type / free-function signatures the user referenced.
///
/// Each directive's leaf names route through
/// [`stdlib_class::synthesize`]; the module path itself is not
/// consulted — the stdlib metadata lookup accepts plain leaf
/// names.
pub(super) fn synthesize_imports(ctx: &mut LowerCtx, ast: &Program) {
    for decl in declaration_visitor::non_synthetic_declarations(ast) {
        if let DeclarationKind::Use(u) = &decl.kind {
            // Snapshot the metadata behind a clone so the
            // classifier doesn't fight the `&mut ctx` borrow that
            // `synthesize_module_namespace` needs.
            let stdlib = ctx.stdlib_meta.clone();
            let (symbols, modules) = passes::classify_use_bindings(&u.path, &u.tree, &stdlib);
            for import in &symbols {
                // The module the author wrote decides which declaration this
                // is. `std/io` declares `trait InputStream` and `std/net` a
                // `class` of that name; synthesising a class unconditionally
                // bound `net`'s, and the program failed several lines later on
                // an arity that was correct for the type it never asked for.
                let kind = stdlib
                    .resolve_import(&import.written_module, &import.name)
                    .and_then(|module| stdlib.declared_kind_in(module, &import.name));
                match kind {
                    Some(StdlibKind::Trait) => {
                        stdlib_class::synthesize_trait(ctx, &import.name, decl.span);
                    }
                    Some(StdlibKind::Type) => {
                        stdlib_class::synthesize_value_type(ctx, &import.name, decl.span);
                    }
                    // A value, not a type: it becomes a global of this
                    // program, and the ordinary identifier path reads it.
                    Some(StdlibKind::Const) => {
                        stdlib_class::synthesize_const(ctx, &import.name, decl.span);
                    }
                    // A class under the written path, a free function, or a
                    // path this does not answer for (a dependency alias, a
                    // local module) — the class synthesiser is the one that
                    // declines quietly when the name is not a class.
                    Some(StdlibKind::Class) | None => {
                        stdlib_class::synthesize(ctx, &import.name, decl.span);
                    }
                }
            }
            for (alias, prefix) in &modules {
                stdlib_class::synthesize_module_namespace(ctx, alias, prefix, decl.span);
            }
        }
    }
}

/// Walk every user-declared class / impl block in `ast` and
/// pre-synthesise any stdlib class referenced through `extends T`
/// / `implements T` / impl-target `T`.
///
/// Why this runs **before** `preregister_ids` :
/// the lazy fallback in `lower_class_inheritance::resolve_inherited_type`
/// calls `stdlib_class::synthesize` at lowering time, which pushes
/// the freshly-materialised stdlib class onto `program.types`. If
/// any user-declared class has already reserved a `TypeId` via
/// `preregister_ids`, the lazy push **shifts the program.types
/// indices** so the user-class def lands at a higher index than its
/// reserved id. The naming table then maps `name → reserved_id`
/// while `program.types[reserved_id]` holds the stdlib base —
/// every `new MyError(...)` / `catch e : MyError` / `MyError::__ctor`
/// resolves through the **wrong** TypeId.
///
/// Doing the synthesis here, before any user `TypeId` is reserved,
/// closes the window : `preregister_ids` then sees the final
/// `program.types.len()` and assigns user ids that match their
/// final positions.
pub(super) fn synthesize_user_class_bases(ctx: &mut LowerCtx, ast: &Program) {
    // Runs for both user and stdlib compiles. Stdlib compiles are safe
    // because the stdlib build filters synthesised classes / functions /
    // traits out of `stdlib_meta.bin` (see `build_stdlib_metadata` in
    // `axle_stdlib/build_modules/`). Running it here is also necessary:
    // any lazy synthesis triggered DURING lowering would push synthesised
    // classes onto `program.types` after `preregister_ids` has reserved
    // user-class TypeIds, shifting indices and breaking the name→id
    // invariant (cf. doc comment above).

    // Locally-declared class / trait / struct names — skip
    // synthesis for these so the file's own declaration (registered
    // by `preregister_ids`) wins. Without the skip a stdlib module
    // that declares `class Path` AND references `Path` in a sibling
    // signature would get the metadata-shape Path synthesised first,
    // then trip an E0003 duplicate-declaration on its own definition.
    let mut local_names: HashSet<&str> = HashSet::new();
    for decl in declaration_visitor::non_synthetic_declarations(ast) {
        match &decl.kind {
            DeclarationKind::Class(c) => {
                local_names.insert(c.name.as_str());
            }
            DeclarationKind::Exception(e) => {
                local_names.insert(e.name.as_str());
            }
            DeclarationKind::Struct(s) => {
                local_names.insert(s.name.as_str());
            }
            DeclarationKind::Trait(t) => {
                local_names.insert(t.name.as_str());
            }
            _ => {}
        }
    }

    let to_resolve = collect_referenced_types(ast);
    for (name, generic_args, span) in to_resolve {
        // Skip user-defined names that will be registered by
        // `preregister_ids` — `find_class_any_module` only matches
        // names declared in `stdlib_meta`, so a user class extending
        // another user class is a no-op here.
        if local_names.contains(name.as_str()) {
            continue;
        }
        // A name reached only through a *signature* has no written path to
        // consult, so the library-wide probe is the only answer available and
        // "first module wins" is its documented rule. A name the file
        // **imported** was already materialised by `synthesize_imports`, under
        // the kind its own `use` named.
        if ctx.stdlib_meta.find_class_any_module(&name).is_none() {
            continue;
        }
        match generic_args {
            // Generic reference (`ArrayList<string>`, `HashMap<i32, i64>`).
            // Materialise the instantiation eagerly so the per-`<...>`
            // TypeId is pushed BEFORE `preregister_ids` reserves slots
            // for user classes. Without this, `lower_declarations`
            // resolves the field type lazily and the push collides with
            // the reserved slot, leaving `program.types[user_id]` holding
            // the instantiation while `IdTable[user_name]` still points
            // at the now-shifted slot.
            Some(args) if !args.is_empty() => {
                let _ = stdlib_class::try_instantiate(ctx, &name, &args, span);
            }
            // Non-generic reference — the legacy template-synth path
            // covers it.
            _ => {
                stdlib_class::synthesize(ctx, &name, span);
            }
        }
    }
}

/// A type reference to (maybe) synthesise: `(name, optional generic-arg
/// list, span)`. The generic-arg list is `Some(_)` only for the
/// outermost `Named` carrying a `<...>` — nested references (e.g. the
/// `string` inside `ArrayList<string>`) record `None`.
type TypeRef = (
    String,
    Option<Vec<axle_ast::AxleType>>,
    axle_diagnostics::Span,
);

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
/// they live in the `axle_hir::builtins::BUILTINS` table.
///
/// Exception hierarchy + the rest of the stdlib types reach user
/// code via lazy synthesis at the point of first reference
/// (`class MyError extends Exception` →
/// `lower_class_inheritance` → `synthesize`; `throws X` /
/// `catch e : X` → the type resolver's `resolve_unknown_named`
/// fallback).
pub(super) fn synthesize_prelude(ctx: &mut LowerCtx) {
    let span = Span::Source(SourceSpan::new(SourceId::ANONYMOUS, 0, 0));
    // Snapshot the names so we can iterate without holding a
    // borrow on `ctx.stdlib_meta`.
    //
    // Sort before synthesising: `stdlib_class::synthesize` mints a
    // `TypeId` via `program.push_type` in call order, and a class's
    // `TypeId.0` is the numeric class-id codegen stamps into the RTTI
    // slot and the exception name→id registry. `PreludeSpec.free_functions`
    // is a `HashMap`, whose key-iteration order varies process-to-process
    // (a fresh `RandomState` seed per build). Left unsorted, two builds of
    // the same source assign different class-ids — an ABI hazard the moment
    // a precompiled module's frozen ids meet a separately-compiled one.
    // The lexicographic key order is stable and reproducible.
    let mut free_fns: Vec<String> = ctx
        .stdlib_meta
        .prelude
        .free_functions
        .keys()
        .cloned()
        .collect();
    free_fns.sort_unstable();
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
    // Sorted for the same reason as `free_fns` above: a builtin class's
    // methods carry `throws` clauses that transitively synthesise the
    // exception hierarchy, so this iteration order seeds the class-ids of
    // `IOException` / `ParseException` / … . `HashMap` key order is
    // process-random; the lexicographic order keeps the ids reproducible.
    let mut builtin_classes: Vec<String> = ctx
        .stdlib_meta
        .prelude
        .builtin_classes
        .keys()
        .cloned()
        .collect();
    builtin_classes.sort_unstable();
    for name in builtin_classes {
        stdlib_class::synthesize(ctx, &name, span);
    }
}

/// Materialise every stdlib exception descending from one the program names.
///
/// Naming an exception admits its subclasses — `catch e : IOException` accepts
/// a `FileNotFoundException` — and both the catch closure and `main`'s
/// class-name registry are built from the exceptions present in the program.
/// A descendant no source line mentions is in neither, so a stdlib body that
/// raises it by name resolves to no id and the catch the source wrote never
/// fires.
pub(super) fn close_exception_hierarchy(ctx: &mut LowerCtx) {
    let span = Span::Source(SourceSpan::new(SourceId::ANONYMOUS, 0, 0));
    // In id order, because a `TypeId` is the class-id the RTTI slot carries and
    // the mint order has to be the same on every build. One round: `extends` is
    // transitive, so a grandchild answers under the ancestor expanded here.
    let named: Vec<String> = ctx
        .program
        .types
        .iter()
        .filter_map(|(_, def)| match def {
            HirTypeDef::Exception { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    for ancestor in named {
        let descendants: Vec<String> = ctx
            .stdlib_meta
            .exception_subclasses(&ancestor)
            .map(str::to_string)
            .collect();
        for name in descendants {
            stdlib_class::synthesize(ctx, &name, span);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::stdlib_metadata::{
        HirClassExport, HirModuleExport, StdlibMetadata, StdlibModule,
    };

    use super::*;

    const MODULE: &str = "std/probe";

    /// Metadata exposing `names` as plain (non-exception, field-less,
    /// method-less) builtin classes, with `builtin_classes` populated in
    /// `insertion` order — the order a `HashMap` would iterate under one
    /// process seed. Each class mints exactly one `TypeId` when
    /// synthesised (no base / trait / field recursion), so the resulting
    /// id order is a direct readout of the synthesis call order.
    fn builtin_meta(names: &[&str], insertion: &[&str]) -> StdlibMetadata {
        let mut m = StdlibMetadata::empty();
        let classes = names
            .iter()
            .map(|n| HirClassExport {
                name: (*n).into(),
                ..Default::default()
            })
            .collect();
        m.modules.push(StdlibModule {
            path: MODULE.into(),
            hir: HirModuleExport {
                types: vec![],
                functions: vec![],
                classes,
                traits: vec![],
                consts: Vec::new(),
            },
        });
        for n in insertion {
            m.prelude.builtin_classes.insert((*n).into(), MODULE.into());
        }
        m
    }

    /// Map each synthesised class name to the `TypeId.0` it was assigned.
    fn synth_ids(meta: StdlibMetadata, names: &[&str]) -> Vec<(String, u32)> {
        let mut ctx = LowerCtx::with_stdlib_metadata(meta);
        synthesize_prelude(&mut ctx);
        names
            .iter()
            .map(|n| {
                let id = ctx
                    .naming
                    .ids
                    .lookup_type(n)
                    .expect("every builtin class in the prelude is synthesised");
                ((*n).to_string(), id.0)
            })
            .collect()
    }

    /// A class's `TypeId.0` is the numeric class-id codegen stamps into
    /// the RTTI slot and the exception name→id registry, so the synthesis
    /// order must not depend on `HashMap` seed. Inserting the prelude
    /// entries in reverse order must still assign ids in lexicographic
    /// name order — i.e. sorting the classes by their assigned id
    /// reproduces the sorted-name sequence. Without the `sort_unstable`
    /// in `synthesize_prelude` the ids follow the `HashMap` iteration
    /// order and this reverse-insertion case fails.
    #[test]
    fn test_synthesize_prelude_builtin_classes_assign_ids_in_sorted_name_order() {
        let names = ["Alpha", "Bravo", "Charlie", "Delta", "Echo"];
        let reversed: Vec<&str> = names.iter().rev().copied().collect();
        let mut pairs = synth_ids(builtin_meta(&names, &reversed), &names);
        pairs.sort_by_key(|(_, id)| *id);
        let by_id: Vec<&str> = pairs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            by_id,
            names.to_vec(),
            "class-ids must ascend in lexicographic name order regardless of prelude insertion order"
        );
    }

    /// Determinism across two independent constructions: two prelude maps
    /// holding the same class set in different insertion orders must yield
    /// an identical name→class-id mapping. This is the ABI-stability
    /// guarantee — two separate compilations of the same source assign the
    /// same ids.
    #[test]
    fn test_synthesize_prelude_ids_are_insertion_order_independent() {
        let names = ["Alpha", "Bravo", "Charlie", "Delta", "Echo"];
        let forward: Vec<&str> = names.to_vec();
        let reversed: Vec<&str> = names.iter().rev().copied().collect();
        let a = synth_ids(builtin_meta(&names, &forward), &names);
        let b = synth_ids(builtin_meta(&names, &reversed), &names);
        assert_eq!(
            a, b,
            "class-id assignment must be independent of prelude insertion order"
        );
    }
}
