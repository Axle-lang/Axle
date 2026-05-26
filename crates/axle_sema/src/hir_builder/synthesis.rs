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
/// every `new MyError(...)` / `catch (MyError e)` / `MyError::__ctor`
/// resolves through the **wrong** TypeId.
///
/// Doing the synthesis here, before any user `TypeId` is reserved,
/// closes the window : `preregister_ids` then sees the final
/// `program.types.len()` and assigns user ids that match their
/// final positions.
pub(super) fn synthesize_user_class_bases(ctx: &mut LowerCtx, ast: &Program) {
    use axle_ast::{AxleType, ClassMember};

    // Run for both user and stdlib compiles. The original guard
    // disabled this pass for stdlib modules to avoid HIR pollution,
    // but the stdlib build now filters synthesised classes /
    // functions / interfaces out of `stdlib_meta.bin` (see
    // `build_stdlib_metadata` in `axle_stdlib/build_modules/`), so
    // letting synthesis run here is safe — and necessary, because
    // any lazy synthesis triggered DURING lowering would push
    // synthesised classes onto `program.types` AFTER preregister_ids
    // has reserved user-class TypeIds, shifting indices and
    // breaking the name→id invariant (cf. doc comment above).

    // Collect every Named reference inside `ty` as a pair
    // `(name, Option<generic_args>)`. `Some(args)` carries the original
    // AST generic argument list so the caller can route through
    // `try_instantiate` for `ArrayList<string>` and similar — eager
    // instantiation here is what prevents the lazy push during
    // `lower_declarations` from racing the user-class TypeId
    // reservations.
    fn collect_named<'a>(ty: &'a AxleType, out: &mut Vec<(&'a str, Option<&'a [AxleType]>)>) {
        match ty {
            AxleType::Named { name, generic_args } => {
                let args_slot = if generic_args.is_empty() {
                    None
                } else {
                    Some(generic_args.as_slice())
                };
                out.push((name.as_str(), args_slot));
                for g in generic_args {
                    collect_named(g, out);
                }
            }
            AxleType::Pointer(Some(inner))
            | AxleType::Nullable(inner)
            | AxleType::Range(inner)
            | AxleType::Future(inner)
            | AxleType::AsyncFuture(inner) => collect_named(inner, out),
            AxleType::Array { element_type, .. } => collect_named(element_type, out),
            AxleType::Tuple(ts) => {
                for t in ts {
                    collect_named(t, out);
                }
            }
            _ => {}
        }
    }

    // Locally-declared class / interface / struct names — skip
    // synthesis for these so the file's own declaration (registered
    // by `preregister_ids`) wins. Without the skip a stdlib module
    // that declares `class Path` AND references `Path` in a sibling
    // signature would get the metadata-shape Path synthesised first,
    // then trip an E0003 duplicate-declaration on its own definition.
    let mut local_names: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for decl in &ast.declarations {
        match &decl.kind {
            DeclarationKind::Class(c) => {
                local_names.insert(c.name.as_str());
            }
            DeclarationKind::Struct(s) => {
                local_names.insert(s.name.as_str());
            }
            DeclarationKind::Interface(i) => {
                local_names.insert(i.name.as_str());
            }
            _ => {}
        }
    }

    // Each entry is `(name, optional generic-arg list, span)`. The
    // generic-arg list is `Some(_)` only for the outermost `Named`
    // carrying a `<...>` — nested ones (e.g. the `string` inside
    // `ArrayList<string>`) record `None`.
    let mut to_resolve: Vec<(String, Option<Vec<AxleType>>, axle_diagnostics::Span)> = Vec::new();
    let push_type = |ty: &AxleType, span: axle_diagnostics::Span, sink: &mut Vec<_>| {
        let mut names = Vec::new();
        collect_named(ty, &mut names);
        for (n, args) in names {
            sink.push((n.to_string(), args.map(|a| a.to_vec()), span));
        }
    };
    for decl in &ast.declarations {
        match &decl.kind {
            DeclarationKind::Class(c) => {
                if let Some(base) = &c.base_class {
                    push_type(base, decl.span, &mut to_resolve);
                }
                for iface in &c.interfaces {
                    push_type(iface, decl.span, &mut to_resolve);
                }
                for memb in &c.members {
                    match memb {
                        ClassMember::Field(f) => {
                            push_type(&f.field_type, decl.span, &mut to_resolve);
                        }
                        ClassMember::Method(m) => {
                            for p in &m.params {
                                push_type(&p.param_type, decl.span, &mut to_resolve);
                            }
                            push_type(&m.return_type, decl.span, &mut to_resolve);
                            for t in &m.throws {
                                push_type(t, decl.span, &mut to_resolve);
                            }
                        }
                        ClassMember::Constructor(ctor) => {
                            for p in &ctor.params {
                                push_type(&p.param_type, decl.span, &mut to_resolve);
                            }
                        }
                        ClassMember::Destructor(_) => {}
                    }
                }
            }
            DeclarationKind::Function(f) => {
                for p in &f.params {
                    push_type(&p.param_type, decl.span, &mut to_resolve);
                }
                push_type(&f.return_type, decl.span, &mut to_resolve);
                for t in &f.throws {
                    push_type(t, decl.span, &mut to_resolve);
                }
            }
            _ => {}
        }
    }
    for (name, generic_args, span) in to_resolve {
        // Skip user-defined names that will be registered by
        // `preregister_ids` — `find_class_any_module` only matches
        // names declared in `stdlib_meta`, so a user class extending
        // another user class is a no-op here.
        if local_names.contains(name.as_str()) {
            continue;
        }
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
