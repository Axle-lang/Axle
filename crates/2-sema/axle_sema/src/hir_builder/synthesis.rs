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
use axle_hir::stdlib_metadata::StdlibKind;

/// Walk every `use` directive in `ast` and synthesise the stdlib
/// type / free-function signatures the user referenced.
///
/// Each directive's leaf names route through
/// [`stdlib_class::synthesize`]; the module path itself is not
/// consulted — the stdlib metadata lookup accepts plain leaf
/// names.
pub(super) fn synthesize_imports(ctx: &mut LowerCtx, ast: &Program) {
    for decl in super::declaration_visitor::non_synthetic_declarations(ast) {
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
    let mut local_names: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for decl in super::declaration_visitor::non_synthetic_declarations(ast) {
        match &decl.kind {
            DeclarationKind::Class(c) => {
                local_names.insert(c.name.as_str());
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

/// Collect every type referenced by a class base / trait / member
/// or a free-function signature across `ast`, flattened to a list of
/// [`TypeRef`]s for `synthesize_user_class_bases` to resolve. Recording
/// the outermost `<...>` lets the caller materialise generic
/// instantiations eagerly, before `preregister_ids` reserves user slots.
fn collect_referenced_types(ast: &Program) -> Vec<TypeRef> {
    use axle_ast::AxleType;

    // Every `Named` reference inside `ty`, paired with the AST generic
    // argument list of the outermost one (so a generic reference routes
    // through `try_instantiate`). Recurses into wrappers and aggregates.
    fn collect_named<'a>(ty: &'a AxleType, out: &mut Vec<(&'a str, Option<&'a [AxleType]>)>) {
        match ty {
            AxleType::Named {
                name, generic_args, ..
            } => {
                let args_slot = (!generic_args.is_empty()).then_some(generic_args.as_slice());
                out.push((name.as_str(), args_slot));
                for g in generic_args {
                    collect_named(g, out);
                }
            }
            AxleType::Pointer(Some(inner))
            | AxleType::Nullable(inner)
            | AxleType::Range(inner)
            | AxleType::Task(inner)
            | AxleType::Future(inner) => collect_named(inner, out),
            AxleType::Array { element_type, .. } => collect_named(element_type, out),
            AxleType::Tuple(ts, _) => {
                for t in ts {
                    collect_named(t, out);
                }
            }
            // A function type carries named references in its parameter and
            // return positions (`fn(MyStdlibClass) : Other`); a `Simd` lane
            // is a nested type too. Walking them keeps the eager-synth window
            // over a class reached only through a callback / vector type, so a
            // later lazy synth can't shift `program.types` indices.
            AxleType::Function {
                params,
                return_type,
                ..
            } => {
                for p in params {
                    collect_named(p, out);
                }
                collect_named(return_type, out);
            }
            AxleType::Simd { lane, .. } => collect_named(lane, out),
            // Ground / sentinel types carry no nested named reference.
            // Enumerated (no bare `_`) so a future type-bearing `AxleType`
            // variant breaks compilation here instead of silently escaping
            // the eager-synth window — the same discipline the sibling
            // `collect_referenced_types` DeclarationKind match keeps.
            AxleType::Pointer(None)
            | AxleType::I8
            | AxleType::I16
            | AxleType::I32
            | AxleType::I64
            | AxleType::U8
            | AxleType::U16
            | AxleType::U32
            | AxleType::U64
            | AxleType::F32
            | AxleType::F64
            | AxleType::Boolean
            | AxleType::Char
            | AxleType::String
            | AxleType::Void
            | AxleType::Inferred
            | AxleType::Error => {}
        }
    }

    let mut to_resolve: Vec<TypeRef> = Vec::new();
    let push_type = |ty: &AxleType, span: axle_diagnostics::Span, sink: &mut Vec<TypeRef>| {
        let mut names = Vec::new();
        collect_named(ty, &mut names);
        for (n, args) in names {
            sink.push((n.to_string(), args.map(|a| a.to_vec()), span));
        }
    };

    // Exhaustive over `DeclarationKind`: every variant that can carry a
    // named type reference routes it to `push_type` so the eager-synth
    // window (cf. `synthesize_user_class_bases`) covers it. Variants that
    // carry no type to materialise are explicit empty arms — adding a
    // future type-bearing variant breaks this match instead of silently
    // reopening the index-shift hole. The synthetic-decl filter is the
    // same one `walk_declarations` applies, so the eager-synth window and
    // the pre-registration pass see an identical set of declarations.
    for decl in super::declaration_visitor::non_synthetic_declarations(ast) {
        match &decl.kind {
            DeclarationKind::Class(c) => {
                if let Some(base) = &c.base_class {
                    push_type(base, decl.span, &mut to_resolve);
                }
                for iface in &c.traits {
                    push_type(iface, decl.span, &mut to_resolve);
                }
                for memb in &c.members {
                    collect_member_types(memb, decl.span, &push_type, &mut to_resolve);
                }
            }
            DeclarationKind::Function(f) => {
                collect_fn_signature_types(
                    &f.params,
                    &f.return_type,
                    &f.throws,
                    decl.span,
                    &push_type,
                    &mut to_resolve,
                );
            }
            DeclarationKind::Struct(s) => {
                for field in &s.fields {
                    push_type(&field.field_type, decl.span, &mut to_resolve);
                }
                for m in &s.methods {
                    collect_fn_signature_types(
                        &m.params,
                        &m.return_type,
                        &m.throws,
                        decl.span,
                        &push_type,
                        &mut to_resolve,
                    );
                }
            }
            DeclarationKind::Trait(t) => {
                for parent in &t.supertraits {
                    push_type(parent, decl.span, &mut to_resolve);
                }
                for m in &t.methods {
                    collect_fn_signature_types(
                        &m.params,
                        &m.return_type,
                        &m.throws,
                        decl.span,
                        &push_type,
                        &mut to_resolve,
                    );
                }
            }
            DeclarationKind::Enum(e) => {
                for v in &e.variants {
                    for field in &v.fields {
                        push_type(field, decl.span, &mut to_resolve);
                    }
                }
            }
            DeclarationKind::TypeAlias(a) => push_type(&a.target, decl.span, &mut to_resolve),
            DeclarationKind::Variable(v) => {
                if let Some(t) = &v.var_type {
                    push_type(t, decl.span, &mut to_resolve);
                }
            }
            // `use` directives carry no inline type reference to
            // materialise — their stdlib imports are synthesised by
            // `synthesize_imports`.
            DeclarationKind::Use(_) => {}
        }
    }
    to_resolve
}

/// Push every named type a function-like signature references (params,
/// return, `throws`) into `sink`. Shared by free functions, struct /
/// trait methods so the positional walk stays in one place.
fn collect_fn_signature_types(
    params: &[axle_ast::declaration::Parameter],
    return_type: &axle_ast::AxleType,
    throws: &[axle_ast::AxleType],
    span: axle_diagnostics::Span,
    push_type: &impl Fn(&axle_ast::AxleType, axle_diagnostics::Span, &mut Vec<TypeRef>),
    sink: &mut Vec<TypeRef>,
) {
    for p in params {
        push_type(&p.param_type, span, sink);
    }
    push_type(return_type, span, sink);
    for t in throws {
        push_type(t, span, sink);
    }
}

/// Push every type referenced by a single class member (field type,
/// method param / return / throws, constructor params) into `sink`.
/// Destructors reference no types.
fn collect_member_types(
    memb: &axle_ast::ClassMember,
    span: axle_diagnostics::Span,
    push_type: &impl Fn(&axle_ast::AxleType, axle_diagnostics::Span, &mut Vec<TypeRef>),
    sink: &mut Vec<TypeRef>,
) {
    use axle_ast::ClassMember;
    match memb {
        ClassMember::Field(f) => push_type(&f.field_type, span, sink),
        ClassMember::Method(m) => {
            for p in &m.params {
                push_type(&p.param_type, span, sink);
            }
            push_type(&m.return_type, span, sink);
            for t in &m.throws {
                push_type(t, span, sink);
            }
        }
        ClassMember::Constructor(ctor) => {
            for p in &ctor.params {
                push_type(&p.param_type, span, sink);
            }
        }
        ClassMember::Destructor(_) => {}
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
/// they live in the `axle_hir::builtins::BUILTINS` table.
///
/// Exception hierarchy + the rest of the stdlib types reach user
/// code via lazy synthesis at the point of first reference
/// (`class MyError extends Exception` →
/// `lower_class_inheritance` → `synthesize`; `throws X` /
/// `catch e : X` → the type resolver's `resolve_unknown_named`
/// fallback).
pub(super) fn synthesize_prelude(ctx: &mut LowerCtx) {
    let span = axle_diagnostics::Span::Source(axle_diagnostics::SourceSpan::new(
        axle_diagnostics::SourceId::ANONYMOUS,
        0,
        0,
    ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::stdlib_metadata::{
        HirClassExport, HirModuleExport, StdlibMetadata, StdlibModule,
    };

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
