//! `let x : T = init;` / `const x : T = init;` — resolves the declared type (or
//! infers it from the initializer's HIR type when none is written), converts the
//! initializer, and registers the binding in the current scope frame so later
//! identifier lookups see it.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_ast::declaration::Mutability;
use axle_ast::declaration::VariableDecl as AstVarDecl;
use axle_ast::types::AxleType;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirLocal;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use crate::assignability::AssignContext;
use crate::error::msg::types::decl_label;
use crate::error::SemanticError;
use crate::hir_builder::bounds::{infer, IntRange, PlaceKey};
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::rebound::Rebind;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::types::resolve_type;
use crate::int_eval::{self, limits};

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

    let rebind = if ctx.fn_ctx.rebound_names.contains(&decl.name) {
        Rebind::Possible
    } else {
        Rebind::Never
    };

    // A re-bound body keeps its declared `T[]` pointer slot (see
    // `promote_array_size`), so an inline array initialiser must become a
    // headered buffer — the same reconciliation a store into a field of that
    // type performs, through the same function.
    let mut init = decl
        .initializer
        .as_ref()
        .map(|e| match (rebind, declared_ty.as_ref()) {
            (Rebind::Possible, Some(slot)) => expr::assignment::lower_rhs_for_slot(ctx, e, slot),
            _ => expr::coerce::into_slot::lower_into_slot(
                ctx,
                e,
                declared_ty.as_ref(),
                expr::coerce::into_slot::SlotKind::Binding,
            ),
        });
    let ty = match declared_ty {
        Some(t) => promote_array_size(t, init.as_ref().map(|e| &e.ty), rebind),
        None => init.as_ref().map(|e| e.ty.clone()).unwrap_or(HirType::Unit),
    };

    // Explicit `let x : T = init` requires `init.ty` to be assignable to T.
    if declared.is_some() {
        if let Some(init_expr) = init.as_mut() {
            // Primitive→trait coercion (`let x : D = 42;`): box the initialiser so
            // it carries the `__type_id` RTTI header trait dispatch needs — the
            // box stands in for the assignability and overflow checks. A named
            // function initialising a thin `extern "C"` slot takes the same shape.
            let fit = expr::coerce::slot_fit::fit_to_declared_slot(ctx, init_expr, &ty);
            if !fit.settles_assignability() {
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
    ctx.refuse_parameter_name(&decl.name, span);
    let local = ctx.alloc_local_id();
    ctx.fn_ctx.scope.declare(
        decl.name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: ty.clone(),
            mutability: decl.mutability.clone(),
        },
    );
    if let Some(from) = silent_copy_source(ctx, &decl.mutability, init.as_ref()) {
        ctx.fn_ctx.scope.mark_copied_from_place(local, from);
    }
    // Peek the constant element count of an array-init expression (`T[N]` /
    // `T[N](v)` / `new T[N]` with literal N). Stamped on
    // `HirLocal::static_buf_count`, which the length and bounds proofs read
    // through `axle_sema_facts::place::counts::BufferCounts`.
    let static_buf_count = init.as_ref().and_then(static_array_count);
    ctx.fn_ctx.current_locals.push(HirLocal {
        static_buf_count,
        ..HirLocal::new(local, decl.name.clone(), ty.clone(), span)
    });

    // A range stated here is read at every later use, so only a binding whose
    // value cannot change may carry it: a `let` (a range describes an integer,
    // and an integer `let` has nothing to write but itself), or a `var`
    // no write in this body reaches ([`Rebind::Never`]) — a loop's back edge
    // would otherwise carry a range the second iteration no longer honours.
    // The second arm is not redundant: a `var` the body happens not to
    // write is `Mutable`, and only `Rebind::Never` proves its range.
    let carries_range = matches!(decl.mutability, Mutability::Immutable) || rebind == Rebind::Never;
    if carries_range {
        if let Some(init_expr) = &init {
            let r = infer::infer_range(init_expr, &ctx.fn_ctx.bounds_scope);
            if r != IntRange::unknown() {
                ctx.fn_ctx
                    .bounds_scope
                    .bind_place(PlaceKey::local(local), r);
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

/// Where a `var` reads a struct out of a place without `copy`
/// (`var it = items[i];`): the binding is a copy that a later write into it
/// changes alone (E0799, `value_write`). A struct built where it stands, a
/// call's result and a written `copy` are values of their own.
fn silent_copy_source(
    ctx: &LowerCtx,
    mutability: &Mutability,
    init: Option<&HirExpr>,
) -> Option<Span> {
    let init = init?;
    let is_struct = matches!(&init.ty, HirType::User(id) if ctx.program.is_struct_type(*id));
    let read_out_of_a_place = is_struct && init.is_held_place();
    match (mutability, read_out_of_a_place) {
        (Mutability::Mutable, true) => Some(init.span),
        (Mutability::Mutable, false) | (Mutability::Immutable, _) => None,
    }
}

/// Peek the constant element-count of a heap-array init expression,
/// or `None` for any other shape. Recognises `T[N]` / `T[N](v)`
/// (`ArrayRepeat` with a literal count) and `new T[N]`
/// (`NewArray` with a literal count). Falls through cleanly on
/// runtime-sized counts and non-array initialisers.
///
/// Decided here, at the binding, so it is stamped once; the proofs read it
/// through `axle_sema_facts::place::counts::BufferCounts`, and codegen does not
/// read the field.
fn static_array_count(init: &axle_hir::expr::HirExpr) -> Option<u64> {
    use axle_hir::expr::HirExprKind;

    let count_expr = match &init.kind {
        HirExprKind::ArrayRepeat { count, .. } => count,
        HirExprKind::NewArray(m) => &m.count,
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
/// Pulled out so `var_decl::check` stays a high-level driver
/// and the type-mismatch path doesn't sit beside an unrelated check.
///
/// `decl_span` covers the whole `let x : T = init;` statement and is
/// attached as a secondary label so the renderer points at the
/// declared-type side as well as the offending expression.
fn check_assignability(
    ctx: &mut LowerCtx,
    init: &axle_hir::expr::HirExpr,
    slot_ty: &HirType,
    decl_span: Span,
) {
    // A poisoned initializer — an unknown callee, a name that resolved nowhere —
    // carries a placeholder type and was reported where it failed.
    if matches!(init.kind, HirExprKind::Error) {
        return;
    }
    if ctx.is_assignable_in(&init.ty, slot_ty, AssignContext::VariableInit) {
        return;
    }
    let declared_pretty = ctx.pretty_type(slot_ty);
    let label = decl_label::declared_as(&declared_pretty);
    let refusal = ctx.slot_mismatch(&init.ty, slot_ty, init.span, |init_text, declared_text| {
        SemanticError::var_decl_type_mismatch(declared_text, init_text, init.span)
    });
    ctx.err(refusal.with_label(decl_span, label));
}

/// Detect `let x : iN = constant_expression` where the folded value
/// overflows `iN`'s range.
///
/// Two shapes are already checked against the slot before this runs — a bare
/// literal by `int_literal_with_target`, an arithmetic fold by
/// `binary::arith::check` — so they are skipped rather than reported a second
/// time with the same value, type and span. What is left is the **bitwise**
/// constant expression: `let x : i8 = 5 << 5;` is 160 and no bitwise lowering
/// folds.
fn check_const_overflow(ctx: &mut LowerCtx, init: &axle_hir::expr::HirExpr, slot_ty: &HirType) {
    if matches!(
        init.kind,
        axle_hir::expr::HirExprKind::IntLiteral(_) | axle_hir::expr::HirExprKind::ArithBinary(_)
    ) {
        return;
    }
    let Some(value) = int_eval::try_eval(init) else {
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
/// * `let arr : T[N] = new T[N]` — the annotation spells the count out,
///   but a `new T[n]` buffer is a `[capacity|length]`-headered heap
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
///
/// The narrowing (`T[]` → inline `T[N]`) and the heap-owned adoption are refused
/// for a re-bound name: a later `a = <heap buffer>` would store a pointer over
/// the first elements while every `a[i]` addressed the inline array — no
/// diagnostic, the buffer leaked, the reads answering from the wrong memory. A
/// re-bound binding keeps exactly the type its declaration wrote, the type every
/// later store was checked against. The widening arm (`T[N]` → dynamic `T[]`) is
/// deliberately not gated, or an inline slot would be left holding a heap
/// pointer.
fn promote_array_size(declared: HirType, init_ty: Option<&HirType>, rebind: Rebind) -> HirType {
    use axle_hir_core::ty::ArraySize;

    match (&declared, init_ty) {
        // Narrowing to inline storage: refused for a re-bound name (see the doc).
        (
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            },
            Some(HirType::Array {
                elem: init_elem,
                size: init_size @ ArraySize::Static(_),
            }),
        ) if elem == init_elem && rebind == Rebind::Never => HirType::Array {
            elem: elem.clone(),
            size: *init_size,
        },
        // Widening inline `T[N]` to dynamic `T[]`: ungated, so an inline slot
        // never holds a heap pointer.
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
        ) if elem == init_elem && rebind == Rebind::Never => HirType::HeapOwned(elem.clone()),
        _ => declared,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::NodeId;

    use axle_ast::declaration::Mutability;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::types::AxleType;
    use axle_hir::expr::HirExprKind;

    use super::*;
    use crate::hir_builder::scope::SymbolKind;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn decl_with_init(name: &str, ty: Option<AxleType>, init: Option<Expression>) -> AstVarDecl {
        AstVarDecl {
            name: name.to_string(),
            var_type: ty,
            initializer: init,
            mutability: Mutability::Mutable,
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
        // The test built the decl with `Some(init)` above, so the `expect` is a
        // test assertion, not a sema invariant: `decl_with_init`'s
        // `init: Option<Expression>` round-trips to the HIR's
        // `v.init: Option<HirExpr>` 1:1, so nothing between the call site and
        // here turns the parser-side `Some(...)` into `None`.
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

    /// An initializer whose callee resolved nowhere is reported once, as the
    /// unknown name: its placeholder type is no second, mismatch, diagnostic.
    #[test]
    fn test_var_decl_unknown_callee_initializer_reports_only_the_unknown_name() {
        let src = "fn main() : i32 {\n    var s : string = nowhereDefined(1);\n    return 0;\n}\n";
        let errs = crate::tests::analyze_code(src).expect_err("an unknown callee is refused");
        assert!(
            errs.iter()
                .any(|e| e.code == crate::error::ErrorCode::E0002),
            "{errs:?}"
        );
        assert!(
            !errs.iter().any(|e| e.message.contains("Type mismatch")),
            "{errs:?}"
        );
    }

    /// The three shapes `promote_array_size` reconciles, and — the half that
    /// costs the most when it is wrong — the shapes it must leave alone.
    /// Every case below is one `let` an author can write.
    mod promote {
        use axle_hir_core::ty::{ArraySize, HirType};

        use super::super::promote_array_size;
        use crate::hir_builder::rebound::Rebind;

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

        /// `let m : i32[] = new i32[4];` — the annotation is what the
        /// buffer is, so it stands. Taking the initialiser's word instead is
        /// what made `m` unpassable to any function asking for an `i32[]`.
        #[test]
        fn test_promote_array_size_dynamic_slot_from_malloc_keeps_the_declared_array() {
            let init = dynamic(HirType::I32);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init), Rebind::Never),
                dynamic(HirType::I32)
            );
        }

        /// `let m : i32[4] = new i32[4];` — the annotation spells the
        /// count, but the value is a headered heap buffer and must not be read
        /// as an inline `[4 x i32]`.
        #[test]
        fn test_promote_array_size_fixed_slot_from_malloc_keeps_the_heap_buffer() {
            let init = dynamic(HirType::I32);
            assert_eq!(
                promote_array_size(fixed(HirType::I32, 4), Some(&init), Rebind::Never),
                dynamic(HirType::I32)
            );
        }

        /// `let a : i32[] = [1, 2, 3];` when the literal stayed inline: the
        /// count the annotation left open is the one the initialiser built.
        #[test]
        fn test_promote_array_size_dynamic_slot_from_inline_literal_adopts_the_count() {
            let init = fixed(HirType::I32, 3);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init), Rebind::Never),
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
                promote_array_size(fixed(HirType::I32, 8), Some(&init), Rebind::Never),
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
                promote_array_size(dynamic(HirType::I32), Some(&init), Rebind::Never),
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
                promote_array_size(dynamic(HirType::I32), Some(&init), Rebind::Never),
                owned(HirType::I32)
            );
        }

        /// `let a : i32[] = i32[8](0); … a = <heap buffer>;` — the narrowing
        /// is refused for a re-bound name. It is the only arm that turns the
        /// slot into inline storage, and inline storage cannot receive a
        /// pointer: the store would land on the first elements and every later
        /// `a[i]` would still address the inline array.
        #[test]
        fn test_promote_array_size_rebound_name_keeps_the_pointer_slot() {
            let init = fixed(HirType::I32, 8);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init), Rebind::Possible),
                dynamic(HirType::I32),
                "a re-bound binding keeps the declared `T[]`"
            );
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init), Rebind::Never),
                fixed(HirType::I32, 8),
                "and a binding that is never re-bound still narrows"
            );
        }

        /// Widening a declared `T[N]` to the initialiser's dynamic `T[]` is
        /// the opposite case and stays: refusing it would leave an inline slot
        /// holding a heap pointer — the same bug with the two sides swapped.
        #[test]
        fn test_promote_array_size_rebound_name_still_widens_to_dynamic() {
            let dyn_init = dynamic(HirType::I32);
            assert_eq!(
                promote_array_size(fixed(HirType::I32, 4), Some(&dyn_init), Rebind::Possible),
                dynamic(HirType::I32)
            );
        }

        /// `T*` and `T[]` are one pointer slot under two spellings, so
        /// adopting the initialiser's is free — until the binding is re-bound,
        /// when the spellings stop agreeing: `new T[n]` is a `T[]`, which
        /// assignability refuses into a `T*` slot. A re-bound binding keeps
        /// the type its declaration wrote.
        #[test]
        fn test_promote_array_size_rebound_name_keeps_the_declared_spelling() {
            let owned_init = owned(HirType::I32);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&owned_init), Rebind::Possible),
                dynamic(HirType::I32)
            );
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&owned_init), Rebind::Never),
                owned(HirType::I32),
                "and a binding that is never re-bound still adopts it"
            );
        }

        /// A mismatched element type is a type error for the assignability
        /// check to report; the promotion must not paper over it by adopting
        /// the initialiser's element.
        #[test]
        fn test_promote_array_size_mismatched_element_keeps_the_declaration() {
            let init = dynamic(HirType::I64);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&init), Rebind::Never),
                dynamic(HirType::I32)
            );
            let owned_init = owned(HirType::I64);
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), Some(&owned_init), Rebind::Never),
                dynamic(HirType::I32)
            );
        }

        /// A non-array declaration, and a declaration with no initialiser at
        /// all, are both none of this function's business.
        #[test]
        fn test_promote_array_size_non_array_declaration_is_unchanged() {
            let init = dynamic(HirType::I32);
            assert_eq!(
                promote_array_size(HirType::I32, Some(&init), Rebind::Never),
                HirType::I32
            );
            assert_eq!(
                promote_array_size(dynamic(HirType::I32), None, Rebind::Never),
                dynamic(HirType::I32)
            );
        }
    }
}
