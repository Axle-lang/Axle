//! Heap / arena / stack allocation expressions: `new`, `malloc`,
//! arena-allocated constructors, and struct literals.
//!
//! These variants decide **where** a value is stored. The AST has
//! already tagged which flavour by the syntactic form; HIR keeps
//! the distinction in its variant (`HeapAlloc`, `ArenaAlloc`,
//! `MallocArray`, `StructInit`) so later passes can reason about
//! ownership directly from the HIR shape.
//!
//! As with calls, the `TypeId` for the allocated type is a
//! placeholder until the type table on `HirProgram` is populated —
//! the children of the expression are still walked so their type
//! info propagates.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::stdlib_class;
use crate::hir_builder::types::resolve_type;
use axle_ast::expression::FieldInit;
use axle_ast::types::AxleType;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    naming, ArenaId, HirAllocStrategy, HirAllocation, HirArenaAllocation, HirExpr, HirExprKind,
    HirFieldInit, HirStructInit, HirType, HirTypeDef, TypeId,
};

/// Shape of a named-class allocation — selects the outer HIR type
/// and the `HirExprKind` variant built by [`lower_named_alloc`].
#[derive(Clone, Copy)]
enum AllocShape {
    /// `new ClassName(args)` → `HeapOwned<User(ty)>` + `HeapAlloc`.
    /// Also validates the ctor arity against the registered signature.
    Heap,
    /// `new shared ClassName(args)` → `HeapShared<User(ty)>` +
    /// `SharedAlloc`. Routes through the atomic-refcount runtime.
    Shared,
    /// Compiler-inserted arena allocation → `ArenaRef<User(ty), 0>` +
    /// `ArenaAlloc`.
    Arena,
}

/// Factored lowering for `new` and arena allocations. The two share
/// the full shape: resolve class type → on miss, walk args for
/// errors and emit `HirExpr::Error` → otherwise lower args, build
/// the outer wrapper type, emit the correct `HirExprKind` variant.
fn lower_named_alloc(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    generic_args: &[AxleType],
    span: Span,
    shape: AllocShape,
) -> HirExpr {
    // `new Foo<T>(args)` must resolve to the per-T instantiation
    // TypeId, not the template's, so the ctor + method tables on
    // the receiver are the cloned ones. Route through
    // `try_instantiate` for the generic case; fall back to the
    // standard type lookup otherwise.
    let resolved: Option<TypeId> = if generic_args.is_empty() {
        ctx.lookup_type_or_err(class_name, span)
    } else {
        match stdlib_class::try_instantiate(ctx, class_name, generic_args, span) {
            Some(HirType::User(id)) => Some(id),
            // `try_instantiate` wraps user-class instantiations in
            // `HeapOwned` so `let x : Box<i32> = …` typechecks against
            // the same reference shape a non-generic `let x : Bag` gets;
            // for the allocation site we still need the bare TypeId.
            Some(HirType::HeapOwned(inner)) => match *inner {
                HirType::User(id) => Some(id),
                _ => None,
            },
            // A reported instantiation failure already carries its own
            // diagnostic — stay silent to avoid a duplicate.
            Some(HirType::Error) => None,
            // `None` means the name names no known generic template:
            // `new Ghost<i32>()` is the generic mirror of the
            // non-generic `lookup_type_or_err` E0014 path, which would
            // otherwise pass under the radar.
            None => {
                ctx.err(SemanticError::undefined_type(class_name, span));
                None
            }
            // Any other instantiated shape is an internal inconsistency
            // (not a user-facing miss) — fail the site without a
            // second diagnostic.
            Some(_) => None,
        }
    };
    let Some(ty_id) = resolved else {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    };
    // An abstract class is a contract, not a value — `new AbstractC(…)`
    // has no concrete body to run. Reject every allocation shape here
    // (heap / shared / arena) before the args are committed. The
    // bounds-safe lookup tolerates a resolved-but-unregistered `ty_id`
    // (partial-program fixtures) without panicking.
    if let Some((
        _,
        HirTypeDef::Class {
            is_abstract: true, ..
        },
    )) = ctx.program.types.get(ty_id.0 as usize)
    {
        ctx.err(SemanticError::abstract_class_instantiated(class_name, span));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    }
    let mut hir_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    match shape {
        AllocShape::Shared => {
            // A stdlib handle class is an `i64` registry handle, not a
            // heap struct: its native ctor returns the handle by value,
            // so wrapping it in a refcounted `Shared<...>` header stores
            // a copy the handle methods never read back — aborts
            // cross-thread. Reject here (the runtime can't honour it);
            // `Shared<UserClass>` stays valid.
            if ctx.program.stdlib_handle_classes.contains(&ty_id) {
                ctx.err(SemanticError::shared_handle_class_rejected(
                    class_name, span,
                ));
                ctx.walk_args_for_errors(args);
                return ctx.make_error(span, HirType::Unit);
            }
            check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span);
            ctx.make_expr(
                span,
                HirType::HeapShared(Box::new(HirType::User(ty_id))),
                HirExprKind::SharedAlloc(HirAllocation {
                    ty: ty_id,
                    args: hir_args,
                    strategy: HirAllocStrategy::default(),
                }),
            )
        }
        AllocShape::Heap => {
            // Stdlib handle classes are i32 registry handles at the
            // LLVM level — `new AtomicI32(7)` lowers to a direct
            // call to the native `_new(7)` and returns the i32
            // handle verbatim. The resulting expression's type is
            // `User(id)` (no `HeapOwned` wrap) so the declared type
            // of a `let ai : AtomicI32` matches without a cast.
            if ctx.program.stdlib_handle_classes.contains(&ty_id) {
                // Validate the user-supplied arg count + types
                // against the synthetic ctor — stdlib handle
                // classes were silently accepting wrong-arity calls
                // before this guard.
                check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span);
                return ctx.make_expr(
                    span,
                    HirType::User(ty_id),
                    HirExprKind::HeapAlloc(HirAllocation {
                        ty: ty_id,
                        args: hir_args,
                        strategy: HirAllocStrategy::default(),
                    }),
                );
            }
            check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span);
            ctx.make_expr(
                span,
                HirType::HeapOwned(Box::new(HirType::User(ty_id))),
                HirExprKind::HeapAlloc(HirAllocation {
                    ty: ty_id,
                    args: hir_args,
                    strategy: HirAllocStrategy::default(),
                }),
            )
        }
        AllocShape::Arena => ctx.make_expr(
            span,
            HirType::ArenaRef(Box::new(HirType::User(ty_id)), ArenaId::new(0)),
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: ty_id,
                args: hir_args,
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
            }),
        ),
    }
}

/// `new ClassName(args)` → heap-allocated object with a known type.
/// `generic_args` carries `<T, ...>` when the call site is on a
/// generic class — empty for non-generic constructors.
///
/// `shared = true` selects the refcounted tier: emits
/// `HirExprKind::SharedAlloc` typed `HeapShared<T>`. Default
/// (`shared = false`) emits `HeapAlloc` typed `HeapOwned<T>`.
pub(crate) fn new_expr(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    generic_args: &[AxleType],
    shared: bool,
    span: Span,
) -> HirExpr {
    let shape = if shared {
        AllocShape::Shared
    } else {
        AllocShape::Heap
    };
    lower_named_alloc(ctx, class_name, args, generic_args, span, shape)
}

/// Validate `new Class(args)` against the class's constructor signature.
///
/// The constructor lives as a top-level `HirFunction` named
/// `Class::__ctor` after synthesis (`naming::ctor_of`). Its first
/// parameter is the receiver `this`, which `new Class(…)` supplies
/// implicitly — user args compare against `params.len() - 1`. No-op
/// when the ctor hasn't been registered yet (forward reference /
/// parameterless default).
/// Class-typed variant of [`check_ctor_signature`]. Looks the ctor
/// up via the **instance**'s method table (`new` key) before falling
/// back to the bare-name function lookup — generic-class
/// instantiations like `Box<i32>` carry a cloned ctor whose params
/// have already been substituted (`T → i32`), and that's the
/// signature the call site must compare against, not the template's.
fn check_ctor_signature_on(
    ctx: &mut LowerCtx,
    class_name: &str,
    class_id: TypeId,
    args: &mut [HirExpr],
    span: Span,
) {
    let Some(param_types) = ctor_user_param_types_on(ctx, class_name, class_id) else {
        return;
    };
    if !check_arity(ctx, param_types.len(), args.len(), span) {
        return;
    }
    check_arg_types(ctx, args, &param_types);
}

/// Same as [`ctor_user_param_types`] but resolves the ctor through
/// the class's method table first — needed for generic
/// instantiations whose ctor was cloned per-`<T>` and is NOT
/// registered under the bare `Class::__ctor` key.
fn ctor_user_param_types_on(
    ctx: &LowerCtx,
    class_name: &str,
    class_id: TypeId,
) -> Option<Vec<HirType>> {
    // Two ctor-registry conventions live side-by-side:
    //   - User-declared ctors land under `CTOR_NAME` (`"__ctor"`)
    //     via `lower_class_members`.
    //   - Stdlib synthetic ctors land under
    //     `stdlib_naming::CTOR_METHOD_KEY` (`"new"`) via
    //     `stdlib_class::register::register_synthetic_ctor`.
    // Probe both so generic-class instantiations resolve regardless
    // of which path produced the original ctor.
    let table = ctx.naming.sigs.method_tables.get(&class_id);
    let entry = table
        .and_then(|m| m.get(axle_hir::naming::CTOR_NAME))
        .or_else(|| table.and_then(|m| m.get(axle_common::abi::stdlib_naming::CTOR_METHOD_KEY)))
        .and_then(|entries| entries.first());
    if let Some(entry) = entry {
        if let Some(func) = ctx.program.functions.get(entry.function.0 as usize) {
            return Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect());
        }
    }
    let ctor_name = naming::ctor_of(class_name);
    let fid = ctx.naming.ids.lookup_function(&ctor_name)?;
    let func = ctx.program.functions.get(fid.0 as usize)?;
    Some(func.params.iter().skip(1).map(|p| p.ty.clone()).collect())
}

/// Compare expected vs found arity at a call site. Emits E0006 and
/// returns `false` on mismatch so the caller can skip per-arg type
/// validation (which would only produce noise).
fn check_arity(ctx: &mut LowerCtx, expected: usize, found: usize, span: Span) -> bool {
    if expected == found {
        return true;
    }
    ctx.err(SemanticError::wrong_argument_count(expected, found, span));
    false
}

/// Per-argument assignability check, mirroring
/// `expr::calls::check_call_signature` but specialised for the
/// `new` site so the ctor's user-visible param list (no implicit
/// receiver) feeds the loop directly.
///
/// Mutates each arg with the same `wrap_implicit_widening` cast
/// that `check_call_signature` applies on regular call sites —
/// without this, an `i32` user arg landing in an `i64` ctor slot
/// would reach codegen un-widened and surface as a verify-time
/// "Call parameter type does not match function signature!".
fn check_arg_types(ctx: &mut LowerCtx, args: &mut [HirExpr], param_types: &[HirType]) {
    for (arg, pty) in args.iter_mut().zip(param_types.iter()) {
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            ctx.err_argument_mismatch(&arg.ty, pty, arg.span);
            continue;
        }
        calls::wrap_implicit_widening(arg, pty);
    }
}

/// Compiler-inserted arena allocation — escape analysis chose to keep
/// the object stack-local in its enclosing arena.
pub(crate) fn arena_allocate(
    ctx: &mut LowerCtx,
    class_name: &str,
    args: &[AstExpression],
    generic_args: &[AxleType],
    span: Span,
) -> HirExpr {
    lower_named_alloc(ctx, class_name, args, generic_args, span, AllocShape::Arena)
}

/// `malloc<T>(count)` — typed-count array allocation on the heap.
pub(crate) fn malloc(
    ctx: &mut LowerCtx,
    target: &AxleType,
    count: &AstExpression,
    span: Span,
) -> HirExpr {
    let elem = resolve_type(ctx, target, span);
    let count_hir = convert_expression(ctx, count);
    // The count is the number of elements — it must be integer.
    // Floats / strings / objects / null land here as hard errors.
    // `Unit` / `Error` are post-error sentinels (a diagnostic was
    // already emitted upstream), so skip the redundant cascade.
    if !count_hir.ty.is_integer() && !matches!(count_hir.ty, HirType::Unit | HirType::Error) {
        let found = ctx.pretty_type(&count_hir.ty);
        ctx.err(SemanticError::malloc_count_not_integer(
            &found,
            count_hir.span,
        ));
    }
    // `malloc<T>` needs an element with a storage representation. A
    // `Unit` element (e.g. via a malformed alias) has no slot to size,
    // so codegen would reject it with an internal error — surface a
    // front-end diagnostic here instead, the way `malloc_count_not_integer`
    // does for a bad count. `Error` is a post-error sentinel: skip it so
    // we don't double-diagnose an already-failing element.
    if matches!(elem, HirType::Unit) {
        ctx.err(SemanticError::malloc_unsized_element(span));
        return ctx.make_error(span, HirType::Unit);
    }
    // Refcounted and destructor-bearing element types are safe :
    // `transforms::drop_insertion` classifies the element shape
    // and emits `HirStmtKind::FreeArray` with the matching
    // per-slot cleanup walk (`RefcountDec` for `Shared<U>`,
    // `DtorThenFree(class)` for user classes with `~class()`)
    // before `libc::free(arr)`. No source-level guard is needed.
    ctx.make_expr(
        span,
        HirType::HeapOwned(Box::new(elem.clone())),
        HirExprKind::MallocArray(axle_hir::HirMallocArray {
            elem,
            count: Box::new(count_hir),
            strategy: HirAllocStrategy::default(),
            runtime_check: axle_hir::MallocRuntimeCheck::default(),
        }),
    )
}

/// `StructName { field: value, ... }` — struct literal.
pub(crate) fn struct_init(
    ctx: &mut LowerCtx,
    name: &str,
    fields: &[FieldInit],
    span: Span,
    name_span: Span,
) -> HirExpr {
    let Some(ty_id) = ctx.lookup_type_or_err(name, span) else {
        for f in fields {
            let _ = convert_expression(ctx, &f.value);
        }
        return ctx.make_error(span, HirType::Unit);
    };
    // Look each written name up in the recorded field layout so the
    // emitted HIR index always matches the struct's declaration
    // order (not the write order). Unknown field names emit E0016;
    // the field is then dropped from the HIR so codegen never sees
    // an out-of-bounds index — the diagnostic is sufficient.
    let layout = ctx.naming.sigs.field_layouts.get(&ty_id).cloned();
    let hir_fields = fields
        .iter()
        .filter_map(|f| {
            let value = convert_expression(ctx, &f.value);
            let index = layout
                .as_ref()
                .and_then(|l| l.iter().position(|entry| entry.name == f.name))
                .map(|i| i as u32);
            match index {
                Some(idx) => Some(HirFieldInit {
                    index: idx,
                    value,
                    span: f.span,
                }),
                None => {
                    ctx.err(SemanticError::field_not_found(name, &f.name, f.span));
                    None
                }
            }
        })
        .collect();
    ctx.make_expr(
        span,
        HirType::User(ty_id),
        HirExprKind::StructInit(HirStructInit {
            ty: ty_id,
            fields: hir_fields,
            name_span,
        }),
    )
}

#[cfg(test)]
#[path = "allocation_tests.rs"]
mod tests;
