//! `let x : T = init;`  /  `const x : T = init;`
//!
//! Allocates a fresh [`LocalId`], resolves the declared (or
//! inferred) type via [`resolve_type`](crate::hir_builder::types::resolve_type),
//! converts the initializer (if any), and registers the binding in
//! the current scope frame so subsequent identifier lookups see it.
//!
//! When no explicit type is given, the type is taken from the
//! initializer's HIR type — that's the MVP rule; richer inference
//! (propagation, default int widening, unification) is a later pass
//! on the HIR itself.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::bounds::infer;
use crate::hir_builder::bounds::IntRange;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::int_eval::limits;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::VariableDecl as AstVarDecl;
use axle_ast::types::AxleType;
use axle_diagnostics::Span;
use axle_hir::{HirLocal, HirStmt, HirStmtKind, HirType, HirVariableDecl};

pub(crate) fn check(ctx: &mut LowerCtx, decl: &AstVarDecl, span: Span) -> HirStmt {
    // `auto x = expr` parses as `Some(AxleType::Inferred)` (see
    // axle_parser/src/types.rs). Route it through the same
    // "infer from initializer" path as explicit `None` so the HIR
    // builder doesn't flag a spurious E0001 on the inferred marker.
    let declared = match &decl.var_type {
        Some(AxleType::Inferred) | None => None,
        Some(t) => Some(t),
    };
    // Resolve the declared type first so we can thread it into
    // literal lowering as target context. Without this,
    // `let n : i64 = 600_851_475_143;` would land as an I32 literal
    // that silently wraps before widening.
    let declared_ty: Option<HirType> = declared.map(|t| resolve_type(ctx, t, span));

    let mut init = decl
        .initializer
        .as_ref()
        .map(|e| expr::coerce::into_slot::lower_into_slot(ctx, e, declared_ty.as_ref()));

    let ty = match declared_ty {
        Some(t) => promote_array_size(t, init.as_ref().map(|e| &e.ty)),
        None => init.as_ref().map(|e| e.ty.clone()).unwrap_or(HirType::Unit),
    };

    // Explicit `let x : T = init` requires `init.ty` to be assignable to T.
    if declared.is_some() {
        if let Some(init_expr) = init.as_mut() {
            // Primitive→trait coercion (§5.11.5): a primitive initialiser
            // flowing into a trait-typed slot (`let x : D = 42;`) is boxed so
            // it carries the `__type_id` RTTI header trait dispatch needs. The
            // box wrap replaces `init_expr` and stands in for the
            // assignability check — a boxed primitive is no longer a numeric
            // literal, so the overflow check is moot too.
            // A named function initialising a thin `extern "C"` slot takes
            // that shape, for the reason the argument path takes it: the two
            // types differ by exactly the ABI, so the ordinary rule would
            // report a mismatch instead of the reason a degradation was
            // refused. Like the box wrap above, it stands in for the checks.
            let thin = !matches!(
                expr::thin_fn::adopt_thin_fn_type(ctx, init_expr, &ty),
                expr::thin_fn::Adoption::NotApplicable
            );
            if !thin && !expr::dispatch::calls::try_box_coercion(ctx, init_expr, &ty) {
                check_assignability(ctx, init_expr, &ty, span);
                check_const_overflow(ctx, init_expr, &ty);
            }
        }
    }

    // Reject duplicate declarations within the same scope frame.
    // Shadowing an outer scope is still allowed — the check is
    // limited to the innermost frame.
    if ctx.fn_ctx.scope.has_in_top_frame(&decl.name) {
        ctx.err(SemanticError::duplicate_variable_in_scope(&decl.name, span));
    }
    let local = ctx.alloc_local_id();
    ctx.fn_ctx.scope.declare(
        decl.name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: ty.clone(),
            mutability: decl.mutability.clone(),
        },
    );
    // Peek the constant element count of an array-init expression
    // (`T[N]` / `T[N](v)` / `malloc<T>(N)` with literal N). Stamped on
    // `HirLocal::static_buf_count` so codegen emits typed `[N x T]`
    // GEPs that preserve SCEV info, reading it via
    // `cg.current_local(id)`.
    let static_buf_count = init.as_ref().and_then(static_array_count);
    ctx.fn_ctx.current_locals.push(HirLocal {
        static_buf_count,
        ..HirLocal::new(local, decl.name.clone(), ty.clone(), span)
    });

    // Bind the local's static range when the initialiser has one.
    // Only `const` bindings carry a range past the declaration site:
    // sema rejects every reassignment through `Mutability::Const`,
    // so the inferred bound stays valid at every read. `let` /
    // `let mut` would need range invalidation on each write, which
    // is intentionally not attempted here — the cost outweighs the
    // current uses of the range.
    if matches!(decl.mutability, axle_ast::Mutability::Const) {
        if let Some(init_expr) = &init {
            let r = infer::infer_range(init_expr, &ctx.fn_ctx.bounds_scope);
            if r != IntRange::unknown() {
                ctx.fn_ctx.bounds_scope.bind_local(local, r);
            }
            // Record a `const b = true` binding's value so a bool `match`
            // whose arms are these consts (`ConstEq`) can prove it covers
            // both `true` and `false`. Safe past the declaration for the same
            // reason as the range: a `const` is never reassigned.
            if let axle_hir::HirExprKind::BoolLiteral(b) = init_expr.kind {
                ctx.fn_ctx.const_bool_locals.insert(local, b);
            }
        }
    }

    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: decl.name.clone(),
            ty,
            init,
            mutability: decl.mutability.clone(),
        }),
        span,
    )
}

/// Peek the constant element-count of a heap-array init expression,
/// or `None` for any other shape. Recognises `T[N]` / `T[N](v)`
/// (`ArrayRepeat` with a literal count) and `malloc<T>(N)`
/// (`MallocArray` with a literal count). Falls through cleanly on
/// runtime-sized counts and non-array initialisers.
///
/// Moved here from `axle_codegen::stmt::var_decl::static_array_count`
/// so the binding stamps the value once and codegen reads it from
/// `HirLocal::static_buf_count`.
fn static_array_count(init: &axle_hir::HirExpr) -> Option<u64> {
    use axle_hir::HirExprKind;
    let count_expr = match &init.kind {
        HirExprKind::ArrayRepeat { count, .. } => count,
        HirExprKind::MallocArray(m) => &m.count,
        _ => return None,
    };
    if let HirExprKind::IntLiteral(n) = count_expr.kind {
        if n >= 0 {
            return Some(n as u64);
        }
    }
    None
}

/// E0001 if `init.ty` is not assignable to the declared `slot_ty`.
/// Pulled out so `check::variable_decl` stays a high-level driver
/// and the type-mismatch path doesn't sit beside an unrelated check.
///
/// `decl_span` covers the whole `let x : T = init;` statement and is
/// attached as a secondary label so the renderer points at the
/// declared-type side as well as the offending expression.
fn check_assignability(
    ctx: &mut LowerCtx,
    init: &axle_hir::HirExpr,
    slot_ty: &HirType,
    decl_span: Span,
) {
    // A plain `let s : Shared<T> = new T(...)` promotes a non-shared
    // allocation (no refcount header) into a refcounted slot — the same
    // unsound tier jump the return path rejects. Give it the dedicated
    // `new shared` hint rather than the generic type-mismatch, and skip
    // the generic path so a single diagnostic fires.
    if let Some(class_id) = crate::assignability::plain_new_into_shared(init, slot_ty) {
        let name = ctx.pretty_type(&HirType::User(class_id));
        ctx.err(SemanticError::plain_new_into_shared(&name, init.span));
        return;
    }
    if ctx.is_assignable_in(&init.ty, slot_ty, AssignContext::VariableInit) {
        return;
    }
    let declared_pretty = ctx.pretty_type(slot_ty);
    let init_pretty = ctx.pretty_type(&init.ty);
    let label = crate::error::msg::types::decl_label::declared_as(&declared_pretty);
    ctx.err(
        SemanticError::var_decl_type_mismatch(&declared_pretty, &init_pretty, init.span)
            .with_label(decl_span, label),
    );
}

/// Detect `let x : iN = constant_expression` where the folded value
/// overflows `iN`'s range. Single integer literals are already
/// caught by `int_literal_with_target` at literal-lowering time;
/// this check fires for arithmetic over literals — `100 + 100` on
/// an `i8` slot, etc. — which the literal path never sees.
fn check_const_overflow(ctx: &mut LowerCtx, init: &axle_hir::HirExpr, slot_ty: &HirType) {
    let Some(value) = crate::hir_builder::int_eval::try_eval(init) else {
        return;
    };
    if limits::fits(value, slot_ty) {
        return;
    }
    let pretty = ctx.pretty_type(slot_ty);
    ctx.err(SemanticError::const_int_overflow(value, &pretty, init.span));
}

/// Reconcile a declared array type with its initializer's actual type.
/// Three shapes need attention, and each one is the initialiser's *storage*
/// answering a count the annotation could not settle:
///
/// * `let arr : T[]  = [a, b, c]` — the user left the count to the
///   initializer, and the initializer materialised an inline `T[N]`; bind the
///   local to the shape that exists.
/// * `let arr : T[N] = malloc<T>(N)` — the annotation spells the count out,
///   but a `malloc<T>(n)` buffer is a `[capacity|length]`-headered heap
///   allocation, not an inline `[N x T]`. It keeps the dynamic type it has;
///   the count the annotation carried is not lost, it is stamped on the
///   binding as `HirLocal::static_buf_count`.
/// * `let arr : T[N] = T[N](v)` (and the `T[]` spelling of the same) — the
///   typed constructor heap-allocates and returns `HeapOwned<T>`. Keep the
///   local on that heap form: indexing then routes through the pointer path,
///   codegen never materialises a multi-megabyte SSA value, and — the part
///   that is a safety rule rather than a lowering preference — such a buffer
///   is **headerless** and often stack-promoted, so typing it `T[]` would
///   have its teardown free `ptr - 16` and read a length at `ptr - 8` on a
///   buffer that has neither. The same reasoning covers a `&x` initialiser,
///   which is a `HeapOwned<T>` pointing at a frame slot.
fn promote_array_size(declared: HirType, init_ty: Option<&HirType>) -> HirType {
    use axle_hir::ArraySize;
    match (&declared, init_ty) {
        (
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            },
            Some(HirType::Array {
                elem: init_elem,
                size: init_size @ ArraySize::Static(_),
            }),
        ) if elem == init_elem => HirType::Array {
            elem: elem.clone(),
            size: *init_size,
        },
        (
            HirType::Array {
                elem,
                size: ArraySize::Static(_),
            },
            Some(
                init_ty @ HirType::Array {
                    elem: init_elem,
                    size: ArraySize::Dynamic,
                },
            ),
        ) if elem == init_elem => init_ty.clone(),
        (
            HirType::Array {
                elem,
                size: ArraySize::Static(_) | ArraySize::Dynamic,
            },
            Some(HirType::HeapOwned(init_elem)),
        ) if elem == init_elem => HirType::HeapOwned(elem.clone()),
        _ => declared,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::scope::SymbolKind;
    use axle_ast::declaration::Mutability;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::types::AxleType;
    use axle_common::NodeId;
    use axle_hir::HirExprKind;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn decl_with_init(name: &str, ty: Option<AxleType>, init: Option<Expression>) -> AstVarDecl {
        AstVarDecl {
            name: name.to_string(),
            var_type: ty,
            initializer: init,
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: sp(),
        }
    }

    #[test]
    fn typed_decl_with_initializer() {
        let mut ctx = LowerCtx::new();
        let init = Expression::new(ExpressionKind::IntLiteral(42), sp(), NodeId::new(0));
        let d = decl_with_init("x", Some(AxleType::I32), Some(init));
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!("expected VariableDecl");
        };
        assert_eq!(v.name, "x");
        assert_eq!(v.ty, HirType::I32);
        // This test built the decl with `Some(init)` above, so the
        // `expect` is a test assertion, not a sema invariant.
        // `decl_with_init`'s `init: Option<Expression>` round-trips
        // through to the HIR's `v.init: Option<HirExpr>` 1:1, so
        // there is no place the parser-side `Some(...)` would become
        // `None` between the call site and this point.
        let init = v.init.expect("initializer present");
        assert!(matches!(init.kind, HirExprKind::IntLiteral(42)));
        // scope must see the new binding under its LocalId.
        let sym = ctx.fn_ctx.scope.lookup("x").unwrap();
        assert!(matches!(sym.kind, SymbolKind::Local(id) if id == v.local));
    }

    #[test]
    fn untyped_decl_infers_from_initializer() {
        let mut ctx = LowerCtx::new();
        let init = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let d = decl_with_init("flag", None, Some(init));
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!();
        };
        assert_eq!(v.ty, HirType::Bool);
    }

    #[test]
    fn uninitialized_untyped_decl_falls_back_to_unit() {
        let mut ctx = LowerCtx::new();
        let d = decl_with_init("y", None, None);
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!();
        };
        assert_eq!(v.ty, HirType::Unit);
        assert!(v.init.is_none());
    }

    /// The three shapes `promote_array_size` reconciles, and — the half that
    /// costs the most when it is wrong — the shapes it must leave alone.
    /// Every case below is one `let` an author can write.
    mod promote {
        use super::super::promote_array_size;
        use axle_hir::{ArraySize, HirType};

        fn dynamic(elem: HirType) -> HirType {
            HirType::Array {
                elem: Box::new(elem),
                size: ArraySize::Dynamic,
            }
        }

        fn fixed(elem: HirType, n: u64) -> HirType {
            HirType::Array {
                elem: Box::new(elem),
                size: ArraySize::Static(n),
            }
        }

        fn owned(elem: HirType) -> HirType {
            HirType::HeapOwned(Box::new(elem))
        }

        /// `let m : i32[] = malloc<i32>(4);` — the annotation is what the
        /// buffer is, so it stands. Taking the initialiser's word instead is
        /// what made `m` unpassable to any function asking for an `i32[]`.
        #[test]
        fn test_promote_array_size_dynamic_slot_from_malloc_keeps_the_declared_array() {
            let init = dynamic(HirType::I32);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init)),
                dynamic(HirType::I32)
            );
        }

        /// `let m : i32[4] = malloc<i32>(4);` — the annotation spells the
        /// count, but the value is a headered heap buffer and must not be read
        /// as an inline `[4 x i32]`.
        #[test]
        fn test_promote_array_size_fixed_slot_from_malloc_keeps_the_heap_buffer() {
            let init = dynamic(HirType::I32);
            assert_eq!(
                promote_array_size(fixed(HirType::I32, 4), Some(&init)),
                dynamic(HirType::I32)
            );
        }

        /// `let a : i32[] = [1, 2, 3];` when the literal stayed inline: the
        /// count the annotation left open is the one the initialiser built.
        #[test]
        fn test_promote_array_size_dynamic_slot_from_inline_literal_adopts_the_count() {
            let init = fixed(HirType::I32, 3);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init)),
                fixed(HirType::I32, 3)
            );
        }

        /// `let a : i32[8] = i32[8](0);` — the constructor's buffer is
        /// headerless and may be stack-promoted, so the binding stays on the
        /// heap-pointer form whose teardown frees at `ptr`, not `ptr - 16`.
        #[test]
        fn test_promote_array_size_fixed_slot_from_array_repeat_demotes_to_heap_owned() {
            let init = owned(HirType::I32);
            assert_eq!(
                promote_array_size(fixed(HirType::I32, 8), Some(&init)),
                owned(HirType::I32)
            );
        }

        /// `let a : i32[] = i32[8](0);` — same buffer, dynamic annotation.
        /// Typing this one `i32[]` would free a headerless (often stack)
        /// buffer at `ptr - 16` and read its length at `ptr - 8`.
        #[test]
        fn test_promote_array_size_dynamic_slot_from_array_repeat_demotes_to_heap_owned() {
            let init = owned(HirType::I32);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init)),
                owned(HirType::I32)
            );
        }

        /// `let a : i32[] = &x;` — an address-of is a `HeapOwned<i32>` naming
        /// a frame slot. It takes the same demotion, and for the same reason:
        /// nothing here owns a buffer to free off a header.
        #[test]
        fn test_promote_array_size_dynamic_slot_from_address_of_demotes_to_heap_owned() {
            let init = owned(HirType::I32);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init)),
                owned(HirType::I32)
            );
        }

        /// A mismatched element type is a type error for the assignability
        /// check to report; the promotion must not paper over it by adopting
        /// the initialiser's element.
        #[test]
        fn test_promote_array_size_mismatched_element_keeps_the_declaration() {
            let init = dynamic(HirType::I64);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init)),
                dynamic(HirType::I32)
            );
            let owned_init = owned(HirType::I64);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&owned_init)),
                dynamic(HirType::I32)
            );
        }

        /// A non-array declaration, and a declaration with no initialiser at
        /// all, are both none of this function's business.
        #[test]
        fn test_promote_array_size_non_array_declaration_is_unchanged() {
            let init = dynamic(HirType::I32);
            assert_eq!(promote_array_size(HirType::I32, Some(&init)), HirType::I32);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), None),
                dynamic(HirType::I32)
            );
        }
    }
}
