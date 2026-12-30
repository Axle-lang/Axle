//! Heap / arena / stack allocation expressions: `new`, `malloc`,
//! arena-allocated constructors, and struct literals.
//!
//! These variants decide **where** a value is stored. The AST has
//! already tagged which flavour by the syntactic form; HIR keeps
//! the distinction in its variant (`HeapAlloc`, `ArenaAlloc`,
//! `NewArray`, `StructInit`) so later passes can reason about
//! ownership directly from the HIR shape.
//!
//! The allocated type is resolved to its concrete `TypeId` here (via
//! the naming table, or `stdlib_class::try_instantiate` for a generic
//! `new Foo<T>(…)`). On an unresolved name the argument subtree is
//! still walked for its own diagnostics before an `HirExpr::Error`
//! placeholder is returned.

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{ArenaId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::HirAllocStrategy;

use axle_ast::expression::Expression as AstExpression;
use axle_ast::types::AxleType;
use axle_hir::expr::{HirAllocation, HirArenaAllocation, HirExpr, HirExprKind};
use axle_hir::program::HirTypeDef;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls;
use crate::hir_builder::expr::mem::ctor_check;
use crate::hir_builder::stdlib_class;
use crate::hir_builder::types::resolve_slot_type;

/// Shape of a named-class allocation — selects the outer HIR type
/// and the `HirExprKind` variant built by [`lower_named_alloc`].
#[derive(Clone, Copy)]
pub(crate) enum AllocShape {
    /// `new ClassName(args)` → `HeapOwned<User(ty)>` + `HeapAlloc`.
    /// Also validates the ctor arity against the registered signature.
    Heap,
    /// `share new ClassName(args)` → `HeapShared<User(ty)>` +
    /// `SharedAlloc`. Routes through the atomic-refcount runtime.
    Shared,
    /// Compiler-inserted arena allocation → `ArenaRef<User(ty), 0>` +
    /// `ArenaAlloc`.
    Arena,
}

/// Whether `new` builds `id`, reported when it does not: an enum is one of its variants,
/// and a trait is only a contract.
///
/// Asked of the kind, which a type declared further down already carries.
fn accepts_new(ctx: &mut LowerCtx, name: &str, id: TypeId, span: Span) -> bool {
    let refusal = match ctx.program.try_type_def(id) {
        Some(HirTypeDef::Enum { .. }) => SemanticError::new_on_enum(name, span),
        Some(HirTypeDef::Trait { .. }) => SemanticError::new_on_trait(name, span),
        Some(
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Alias { .. },
        )
        | None => return true,
    };
    ctx.err(refusal);
    false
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
    // `new Foo<T>(args)` must resolve to the per-T instantiation TypeId, not
    // the template's, so the receiver's ctor + method tables are the cloned
    // ones: route through `try_instantiate`, fall back to the plain lookup.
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
                let unknown = ctx.naming.ids.undefined_type(class_name, span);
                ctx.err(unknown);
                None
            }
            // Any other instantiated shape is an internal inconsistency, not a
            // user-facing miss: `instantiated_type_id` cannot reduce it to a
            // class `TypeId`. Surface a typed internal diagnostic rather than an
            // `HirExpr::Error` that only trips codegen with no sema message.
            Some(_) => {
                ctx.err(SemanticError::instantiation_shape_invalid(class_name, span));
                None
            }
        }
    };
    let Some(ty_id) = resolved.filter(|id| accepts_new(ctx, class_name, *id, span)) else {
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Error);
    };
    // An argument label on `new Foo(x: 1)` is checked against the constructor
    // that will actually run, then removed. `skip: 1` because a ctor's
    // `params[0]` is the implicit `self`, which no written argument
    // corresponds to. Labels are stripped before lowering, so the ctor is
    // selected by arity alone — and only when it is unique.
    let stripped = ctor_check::ctor_for_named_args(ctx, class_name, ty_id, args.len())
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
            // A stdlib handle class is an `i64` registry handle, not a heap
            // struct: its native ctor returns the handle by value, so a
            // refcounted `Shared<...>` header stores a copy never read back —
            // aborting cross-thread. Reject it here; `Shared<UserClass>` stands.
            if ctx.program.stdlib_handle_classes.contains(&ty_id) {
                ctx.err(SemanticError::shared_handle_class_rejected(
                    class_name, span,
                ));
                ctx.walk_args_for_errors(args);
                return ctx.make_error(span, HirType::Error);
            }
            let ctor =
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
                    escape: Default::default(),
                    ctor_fid: ctor,
                }),
            )
        }
        AllocShape::Heap => {
            // A handle class is the native's own handle, unwrapped, so that
            // `let ai : AtomicI32 = new AtomicI32(7)` types without a cast.
            if ctx.program.stdlib_handle_classes.contains(&ty_id) {
                // The ctor is synthetic: nothing else holds the call to its arity.
                let ctor = ctor_check::check_ctor_signature_on(
                    ctx,
                    class_name,
                    ty_id,
                    &mut hir_args,
                    span,
                );
                return ctx.make_expr(
                    span,
                    HirType::User(ty_id),
                    HirExprKind::HeapAlloc(HirAllocation {
                        ctor: Default::default(),
                        ty: ty_id,
                        args: hir_args,
                        strategy: HirAllocStrategy::default(),
                        unwind: Default::default(),
                        escape: Default::default(),
                        ctor_fid: ctor,
                    }),
                );
            }
            let ctor =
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
                    escape: Default::default(),
                    ctor_fid: ctor,
                }),
            )
        }
        AllocShape::Arena => {
            let ctor =
                ctor_check::check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span);
            ctx.make_expr(
                span,
                HirType::ArenaRef(Box::new(HirType::User(ty_id)), ArenaId::new(0)),
                HirExprKind::ArenaAlloc(HirArenaAllocation {
                    ty: ty_id,
                    args: hir_args,
                    arena: ArenaId::new(0),
                    strategy: HirAllocStrategy::ArenaBump,
                    unwind: Default::default(),
                    // Stamped later by `hir_passes::memory::escape::arena`, where
                    // the class's `Finalization` is in hand: lowering knows the
                    // tier the source asked for, not what teardown costs.
                    finalizer: None,
                    ctor_fid: ctor,
                    ctor: Default::default(),
                }),
            )
        }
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
    shape: AllocShape,
    span: Span,
) -> HirExpr {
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

/// The source form of a typed-count heap buffer: the element type as written
/// and the count.
pub(crate) struct ArrayAllocation<'a> {
    pub(crate) element_type: &'a AxleType,
    pub(crate) count: &'a AstExpression,
    /// Whether the slots start zeroed or are left as the allocator had them.
    pub(crate) data_init: DataInit,
}

/// `new T[count]` — typed-count array allocation on the heap; every slot is
/// zero before the first write. `new unzeroed T[count]` leaves the slots to the
/// program and is confined to `unsafe { … }` (E0787); an element that owns
/// something is zeroed all the same, by `alloc_routing`, because the
/// scope-exit walk reads every slot.
pub(crate) fn new_array(ctx: &mut LowerCtx, array: ArrayAllocation<'_>, span: Span) -> HirExpr {
    let ArrayAllocation {
        element_type,
        count,
        data_init,
    } = array;
    if data_init == DataInit::Unzeroed && !ctx.in_unsafe() {
        ctx.err(SemanticError::unzeroed_allocation_outside_unsafe(span));
    }
    let elem = resolve_slot_type(ctx, element_type, span);
    let count_hir = convert_expression(ctx, count);
    // The count is the number of elements — it must be integer.
    // Floats / strings / objects / null land here as hard errors.
    // A recovery placeholder already has its diagnostic, so skip the
    // redundant cascade; a `void` call is refused.
    if !count_hir.ty.is_integer() && !count_hir.is_recovery_placeholder() {
        let found = ctx.pretty_type(&count_hir.ty);
        ctx.err(SemanticError::array_count_not_integer(
            &found,
            count_hir.span,
        ));
    }
    // An owning element type needs no guard here: `strategy::decide_new_array`
    // picks the tier and `drop_insertion` walks the slots. The result type is
    // the dynamic array the declaration claims, never `HeapOwned<T>` — every
    // site here allocates `payload + ARRAY_HEADER_SIZE`, so the header its
    // readers assume is always there.
    ctx.make_expr(
        span,
        HirType::Array {
            elem: Box::new(elem.clone()),
            size: ArraySize::Dynamic,
        },
        HirExprKind::NewArray(axle_hir::expr::HirNewArray {
            elem,
            count: Box::new(count_hir),
            strategy: HirAllocStrategy::default(),
            count_proof: Box::default(),
            data_init,
            supersedes: None,
            confinement: Default::default(),
        }),
    )
}

#[cfg(test)]
#[path = "allocation_tests.rs"]
mod tests;
