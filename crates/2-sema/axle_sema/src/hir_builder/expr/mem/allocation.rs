//! Heap / arena / stack allocation expressions: `new`, `malloc`,
//! arena-allocated constructors, and struct literals.
//!
//! These variants decide **where** a value is stored. The AST has
//! already tagged which flavour by the syntactic form; HIR keeps
//! the distinction in its variant (`HeapAlloc`, `ArenaAlloc`,
//! `MallocArray`, `StructInit`) so later passes can reason about
//! ownership directly from the HIR shape.
//!
//! The allocated type is resolved to its concrete `TypeId` here (via
//! the naming table, or `stdlib_class::try_instantiate` for a generic
//! `new Foo<T>(…)`). On an unresolved name the argument subtree is
//! still walked for its own diagnostics before an `HirExpr::Error`
//! placeholder is returned.

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::mem::ctor_check;
use crate::hir_builder::stdlib_class;
use crate::hir_builder::tables::FieldLayoutEntry;
use crate::hir_builder::types::resolve_type;
use axle_ast::expression::FieldInit;
use axle_ast::types::AxleType;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    ArenaId, HirAllocStrategy, HirAllocation, HirArenaAllocation, HirExpr, HirExprKind,
    HirFieldInit, HirStructInit, HirType, TypeId,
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
            // The `HirType → TypeId` reduction lives once in
            // `instantiated_type_id` (it owns the knowledge that
            // user-class instantiations are wrapped in `HeapOwned`),
            // so the allocation site can build its own outer wrapper.
            Some(ref t @ (HirType::User(_) | HirType::HeapOwned(_) | HirType::HeapShared(_))) => {
                stdlib_class::instantiated_type_id(t)
            }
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
            // (not a user-facing miss): `instantiated_type_id` cannot
            // reduce it to a class `TypeId`. Surface a typed internal
            // diagnostic here rather than falling silently into an
            // `HirExpr::Error` that only trips codegen's
            // `HIR_ERROR_REACHED_CODEGEN` with no sema message.
            Some(_) => {
                ctx.err(SemanticError::instantiation_shape_invalid(class_name, span));
                None
            }
        }
    };
    let Some(ty_id) = resolved else {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    };
    // An argument label on `new Foo(x: 1)` is checked against the constructor
    // that will actually run, then removed. `skip: 1` because a ctor's
    // `params[0]` is the implicit `self`, which no written argument
    // corresponds to.
    let stripped = ctor_check::ctor_function_id(ctx, class_name, ty_id)
        .map(|fid| calls::named_args::param_names_of(ctx, fid))
        .and_then(|params| {
            let (values, labels) = calls::named_args::split(args)?;
            calls::named_args::check(ctx, class_name, &params, 1, &labels);
            Some(values)
        });
    let args = stripped.as_deref().unwrap_or(args);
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
            ctor_check::check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span);
            ctx.make_expr(
                span,
                HirType::HeapShared(Box::new(HirType::User(ty_id))),
                HirExprKind::SharedAlloc(HirAllocation {
                    ctor: Default::default(),
                    ty: ty_id,
                    args: hir_args,
                    strategy: HirAllocStrategy::default(),
                    unwind: Default::default(),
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
                ctor_check::check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span);
                return ctx.make_expr(
                    span,
                    HirType::User(ty_id),
                    HirExprKind::HeapAlloc(HirAllocation {
                        ctor: Default::default(),
                        ty: ty_id,
                        args: hir_args,
                        strategy: HirAllocStrategy::default(),
                        unwind: Default::default(),
                    }),
                );
            }
            ctor_check::check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span);
            ctx.make_expr(
                span,
                HirType::HeapOwned(Box::new(HirType::User(ty_id))),
                HirExprKind::HeapAlloc(HirAllocation {
                    ctor: Default::default(),
                    ty: ty_id,
                    args: hir_args,
                    strategy: HirAllocStrategy::default(),
                    unwind: Default::default(),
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
                unwind: Default::default(),
                // Stamped later by `hir_passes::escape::arena`, which is where
                // the class's `Finalization` is in hand. Lowering knows the
                // tier the source asked for, not what tearing the class down
                // costs, and `None` here registers nothing — the answer for a
                // plain-data object and the safe start for any other.
                finalizer: None,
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
            // Stamped by `alloc_routing` once the concrete element type is
            // known and the dtor set is built.
            zero_data: false,
            supersedes: None,
        }),
    )
}

/// **E0743** when the literal left a field unwritten.
///
/// A brace literal is the whole value: codegen stores the slots the literal
/// names and no others, so an omitted field keeps its zero-initialised bytes.
/// For a number that reads as `0`, which is merely surprising; for a `string`,
/// an array, or an object reference it is **null** held by a non-nullable
/// type, and the first read of it faults. That is the same hazard E0740 names
/// for a constructor that misses a field on one path — this is the literal's
/// half of it.
///
/// A layout the naming tables could not resolve yields an empty `written`, so
/// nothing is reported: the missing-field question has no answer there, and a
/// diagnostic naming zero fields would be noise on top of the error that
/// already explains why the type is unknown.
fn report_omitted_fields(
    ctx: &mut LowerCtx,
    name: &str,
    layout: Option<&[FieldLayoutEntry]>,
    written: &[bool],
    span: Span,
) {
    let Some(layout) = layout else {
        return;
    };
    let omitted: Vec<&str> = layout
        .iter()
        .zip(written)
        .filter(|(_, w)| !**w)
        .map(|(entry, _)| entry.name.as_str())
        .collect();
    if omitted.is_empty() {
        return;
    }
    ctx.err(SemanticError::struct_literal_missing_fields(
        name,
        &render_field_list(&omitted),
        span,
    ));
}

/// The omitted names as the message reads them — `field `x``, `fields `x` and
/// `y``, `fields `x`, `y`, and `z``. Written out rather than debug-printed so
/// the diagnostic is a sentence; a bare `["x", "y"]` makes the reader parse
/// the compiler's data structure instead of their own mistake.
pub(super) fn render_field_list(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.split_last() {
        None => String::new(),
        Some((last, [])) => format!("field {last}"),
        Some((last, [only])) => format!("fields {only} and {last}"),
        Some((last, rest)) => format!("fields {}, and {last}", rest.join(", ")),
    }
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
    // Brace-init is struct-only syntax. A class (constructor-bearing,
    // RTTI-tagged) reaching here would lower to a tag-less by-value aggregate:
    // its `__type_id` header stays 0 (so `is` / trait dispatch misreads it) and
    // any omitted non-nullable pointer field stays null. A class is built with
    // `new Foo(...)` so its constructor runs and its tag is stamped.
    if matches!(
        ctx.program.types.get(ty_id.0 as usize).map(|(_, d)| d),
        Some(axle_hir::HirTypeDef::Class { .. } | axle_hir::HirTypeDef::Exception { .. })
    ) {
        ctx.err(SemanticError::brace_init_on_class(name, span));
        for f in fields {
            let _ = convert_expression(ctx, &f.value);
        }
        return ctx.make_error(span, HirType::Unit);
    }
    // Look each written name up in the recorded field layout so the
    // emitted HIR index always matches the struct's declaration
    // order (not the write order). Unknown field names emit E0016;
    // the field is then dropped from the HIR so codegen never sees
    // an out-of-bounds index — the diagnostic is sufficient.
    let layout = ctx.naming.sigs.field_layouts.get(&ty_id).cloned();
    let mut written: Vec<bool> = vec![false; layout.as_ref().map_or(0, |l| l.len())];
    let hir_fields: Vec<HirFieldInit> = fields
        .iter()
        .filter_map(|f| {
            let value = convert_expression(ctx, &f.value);
            let index = layout
                .as_ref()
                .and_then(|l| l.iter().position(|entry| entry.name == f.name));
            match index {
                Some(idx) => {
                    // Written-once is tracked per slot rather than by counting:
                    // a repeated name would otherwise make the literal look
                    // complete while a different field is still missing.
                    if std::mem::replace(&mut written[idx], true) {
                        ctx.err(SemanticError::struct_literal_duplicate_field(
                            name, &f.name, f.span,
                        ));
                    }
                    Some(HirFieldInit {
                        index: idx as u32,
                        value,
                        span: f.span,
                    })
                }
                None => {
                    ctx.err(SemanticError::field_not_found(name, &f.name, f.span));
                    None
                }
            }
        })
        .collect();
    report_omitted_fields(ctx, name, layout.as_deref(), &written, span);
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
