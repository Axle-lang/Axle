//! `expr as T`, `expr is T`, `expr !is T`.
//!
//! The HIR `Cast` variant carries a [`CastKind`] that tells codegen
//! which LLVM instruction to emit (integer widen / truncate,
//! float-to-int, up / downcast, …). Picking the right kind requires
//! both the source and target types to be known. We classify the
//! simple numeric cases here; genuine reinterpret candidates (same
//! shape, pointer ↔ pointer) get `Reinterpret`; everything else
//! yields `None` and the caller emits a diagnostic.
//!
//! `TypeCheck` is positive-only — `!is` is parsed as
//! `Unary(LogicalNot, TypeCheck(..))` by the infix handler, so a
//! negation is the logical-not of a positive check rather than a
//! distinct node shape, and the lowered `HirTypeCheck` carries no
//! negation flag.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::types::resolve_type;
use axle_ast::types::AxleType;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{CastKind, HirCastExpr, HirExpr, HirExprKind, HirType, HirTypeCheck};

pub(crate) fn cast(
    ctx: &mut LowerCtx,
    inner: &AstExpression,
    target: &AxleType,
    span: Span,
) -> HirExpr {
    let source = convert_expression(ctx, inner);
    let to = resolve_type(ctx, target, span);
    // Source already diagnosed upstream — don't cascade a spurious
    // `invalid cast: <error> as T`. The error sentinel is the Error
    // *kind* (an unresolved identifier is an `Error` node carrying a
    // `Unit` recovery type, not an `Error` type), so key on the kind as
    // well as the type. Carry the target type forward so downstream
    // still sees the intended shape.
    if matches!(source.kind, HirExprKind::Error) || matches!(source.ty, HirType::Error) {
        return ctx.make_error(span, to);
    }
    // A `void`/`Unit` operand has no value to cast. The common cause is a
    // call to a function with no `: T` return clause (which defaults to
    // `void`) — point at that instead of the generic "invalid cast", which
    // misleadingly blames the cast site rather than the missing return type.
    if matches!(source.ty, HirType::Unit) {
        let to_p = ctx.pretty_type(&to);
        // Name the callee when the void operand is a call — the usual case
        // (`floorToInt(...) as i32` where `floorToInt` has no return type),
        // so the fix points at the function even when it lives in another
        // file whose own return-mismatch diagnostic the editor doesn't show.
        match callee_name(inner) {
            Some(name) => {
                ctx.err(crate::error::SemanticError::cast_void_call_operand(
                    name, &to_p, span,
                ));
            }
            None => ctx.err(crate::error::SemanticError::cast_void_operand(&to_p, span)),
        }
        return ctx.make_error(span, to);
    }
    // `enum as <int>` — unwrap the discriminant and reconcile its width
    // to the target `to`. The node is typed `to`, and codegen's
    // `EnumToInt` lowering routes the unwrapped tag through the single
    // `match_int_width` point (sext / trunc to `to`), so the stamped type
    // and the produced width always agree — a narrower target truncates
    // the tag exactly like `i32 as i8`. Lets a pure-Axle facade hand the
    // raw tag to an `extern "C" fn` taking the backing int (an enum can't cross
    // the FFI boundary as a value). Only integer targets; else falls through.
    if let HirType::User(id) = &source.ty {
        if is_enum_type(ctx, *id)
            && matches!(
                to,
                HirType::I8
                    | HirType::I16
                    | HirType::I32
                    | HirType::I64
                    | HirType::U8
                    | HirType::U16
                    | HirType::U32
                    | HirType::U64
            )
        {
            return ctx.make_expr(
                span,
                to.clone(),
                HirExprKind::Cast(HirCastExpr {
                    signedness: axle_hir::ScalarSignedness::default(),
                    expr: Box::new(source),
                    to,
                    kind: CastKind::EnumToInt,
                    narrowing_fit: Default::default(),
                }),
            );
        }
    }
    // `addr as extern "C" (A, B) => R` — the other half of the C boundary.
    // A `GetProcAddress` / `dlsym` / `vkGetInstanceProcAddr` returns an
    // address and nothing else; this is what makes it callable.
    //
    // Nothing here can be checked. The address may be null, may point at a
    // function of a different signature, may not point at code at all — so
    // it earns the same `unsafe` gate as every other raw-pointer operation
    // (E0707), and for the same reason: the confinement is what makes the
    // audit `grep unsafe` mean something.
    // `ptr` ↔ a thin C function pointer, in both directions. Split out
    // because the pair is one subject with one gate, and it reads as such
    // beside a classifier that has nothing to say about either.
    if let Some(e) = super::fn_ptr_cast::try_cast(ctx, &source, &to, span) {
        return e;
    }
    // User↔User goes through a hierarchy-aware classifier first so
    // we can distinguish upcast (safe Reinterpret) from downcast
    // (rejected unless a preceding `is` already narrowed the source to
    // the target — that narrowing makes this an identity Reinterpret, so
    // a downcast reaching here is by definition unproven) and from
    // unrelated pairs (statically impossible match — invalid cast). The
    // structural classifier `classify_cast` handles every other
    // shape (numeric widen / truncate, pointer-pointer, …).
    let kind = match classify_user_cast(ctx, &source.ty, &to) {
        Some(UserCastVerdict::Reject(reason)) => {
            let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
            match reason {
                UserCastReject::Downcast => ctx.err(
                    crate::error::SemanticError::downcast_without_is_proof(&from_p, &to_p, span),
                ),
                UserCastReject::Unrelated => ctx.err(
                    crate::error::SemanticError::cast_unrelated_classes(&from_p, &to_p, span),
                ),
            }
            return ctx.make_error(span, to);
        }
        Some(UserCastVerdict::Accept(k)) => Some(k),
        None => classify_cast(&source.ty, &to),
    };
    // Unclassifiable casts (`42 as bool`, `"x" as i32`) get a
    // diagnostic rather than a silent LLVM bitcast — return an
    // error-typed node so downstream passes don't cascade.
    let Some(kind) = kind else {
        let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
        ctx.err(crate::error::SemanticError::invalid_cast(
            &from_p, &to_p, span,
        ));
        return ctx.make_error(span, to);
    };
    // Float→int via surface `as` is rejected: the conversion is lossy
    // and its rounding / out-of-range semantics must be named by the
    // user (`Math::round` / `truncToInt` / `floorToInt` / `ceilToInt`).
    // Stdlib code keeps the cast — those very conversions route through
    // the sanctioned saturating `fptosi.sat` lowering, so the only
    // float→int site is the library, never user source.
    //
    // This gate is the *explicit* `x as i32` half; the *implicit*
    // coercion path (call argument / return slot / match arm) refuses
    // the same `(float, int)` pair in `assignability::numeric_assignable`,
    // so `g(3.9)` against `fn g(x: i32)` is rejected exactly like
    // `3.9 as i32`. The two halves agree — there is no silent-truncation
    // back door. Pinned by
    // `tests/samples/compile_fail/types/s08_float_arg_to_int_param.axle`
    // (rejected) and `compile_pass/types/s08_implicit_numeric_widening_ok.axle`
    // (lossless widenings still accepted).
    if matches!(kind, CastKind::FloatToInt) && !ctx.is_stdlib_module {
        let (from_p, to_p) = ctx.pretty_pair(&source.ty, &to);
        ctx.err(crate::error::SemanticError::float_to_int_cast_forbidden(
            &from_p, &to_p, span,
        ));
        return ctx.make_error(span, to);
    }
    // Raw-pointer casts (`i64 → ptr<T>`, `ptr<T> → i64`, `ptr → ptr`,
    // `array → ptr`) defeat provenance and bounds tracking, so they
    // are only legal inside `unsafe`. The gate keys on the raw
    // `HirType::Ptr` specifically — managed `T*` (HeapOwned / Shared)
    // and class up/downcasts carry no `Ptr` and stay safe.
    if !ctx.in_unsafe() && (matches!(source.ty, HirType::Ptr(_)) || matches!(to, HirType::Ptr(_))) {
        ctx.err(crate::error::SemanticError::raw_ptr_op_outside_unsafe(
            "a `ptr` cast",
            span,
        ));
        return ctx.make_error(span, to);
    }
    ctx.make_expr(
        span,
        to.clone(),
        HirExprKind::Cast(HirCastExpr {
            signedness: axle_hir::ScalarSignedness::default(),
            expr: Box::new(source),
            to,
            kind,
            narrowing_fit: Default::default(),
        }),
    )
}

/// The callee name of a call expression — `floorToInt` in
/// `floorToInt(...)`, the method name in `x.m(...)` — for a pointed
/// void-operand cast diagnostic. `None` for any non-call operand.
fn callee_name(inner: &AstExpression) -> Option<&str> {
    use axle_ast::ExpressionKind;
    match &inner.kind {
        ExpressionKind::FunctionCall { callee, .. } => match &callee.kind {
            ExpressionKind::Identifier(name) => Some(name),
            _ => None,
        },
        ExpressionKind::MethodCall { method, .. } => Some(method),
        _ => None,
    }
}

/// `true` when `id` names an `enum` type def.
///
/// `TypeId.0` is the index into `types` (the program upholds the
/// `id == index` invariant), so this is an O(1) bounded lookup; a
/// `.get` keeps it panic-safe — an out-of-range id degrades to
/// `false`, exactly like a miss.
fn is_enum_type(ctx: &LowerCtx, id: axle_hir::TypeId) -> bool {
    matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(axle_hir::HirTypeDef::Enum { .. })
    )
}

enum UserCastVerdict {
    Accept(CastKind),
    Reject(UserCastReject),
}

enum UserCastReject {
    /// A cast sound only at runtime with a covering `is` proof: a class
    /// downcast (`Parent as Child`) or a trait capability query
    /// (`dyn Mob as Flies`). A proven source already reads as the target
    /// (smart-cast), so the cast classifies as identity there — a
    /// `Downcast` reaching this point is therefore always unproven.
    Downcast,
    /// Two classes with no ancestor relationship — the cast can never
    /// succeed at runtime, so reject statically.
    Unrelated,
}

/// User↔User cast classification. Covers both the class `base` chain
/// (`dog as Animal`) and cross-trait / trait-object capability queries
/// (`mob as Flies`, where `mob : dyn Mob`). Peels pointer / arena
/// wrappers from both sides so `let a : Animal* = dog as Animal*` is
/// accepted (HeapOwned<Dog> → HeapOwned<Animal> when Dog has Animal in
/// its base chain). Returns:
///
/// * `Some(Accept(Reinterpret))` for identity or a **statically-known**
///   upcast (a subclass to an ancestor, a class to a trait it implements,
///   a sub-trait to a super-trait it extends) — the object pointer and
///   its tag are unchanged, only the static view widens.
/// * `Some(Reject(Downcast))` when the cast is sound only at runtime —
///   a class downcast (`Parent as Child`) or a trait capability query
///   (`dyn Mob as Flies`): both require a covering `is` proof, which
///   narrows the source so it re-classifies as the identity Reinterpret
///   above.
/// * `Some(Reject(Unrelated))` when both sides are classes with no
///   ancestor relationship — statically impossible.
/// * `None` if the pair isn't a User↔User shape — the structural
///   classifier handles those.
fn classify_user_cast(ctx: &LowerCtx, from: &HirType, to: &HirType) -> Option<UserCastVerdict> {
    let from_id = from.peel_class_id()?;
    let to_id = to.peel_class_id()?;
    if from_id == to_id {
        return Some(UserCastVerdict::Accept(CastKind::Reinterpret));
    }
    let from_trait = is_trait_type(ctx, from_id);
    let to_trait = is_trait_type(ctx, to_id);
    // Both sides are classes — the class `base` chain decides.
    if !from_trait && !to_trait {
        // Upcast: `to` is in `from`'s base chain — child as Parent.
        if ctx.is_subclass_or_same(from_id, to_id) {
            return Some(UserCastVerdict::Accept(CastKind::Reinterpret));
        }
        // Downcast: `from` is in `to`'s base chain — Parent as Child.
        if ctx.is_subclass_or_same(to_id, from_id) {
            return Some(UserCastVerdict::Reject(UserCastReject::Downcast));
        }
        return Some(UserCastVerdict::Reject(UserCastReject::Unrelated));
    }
    // A trait sits on at least one side — a capability relationship, not a
    // `base` chain. A statically-known capability (the source provably
    // implements the trait target, or a sub-trait extends the super-trait
    // target) is a safe upcast reinterpret; `is_subclass_or_same` already
    // consults the implements / extends graph for a trait `sup`.
    if to_trait && ctx.is_subclass_or_same(from_id, to_id) {
        return Some(UserCastVerdict::Accept(CastKind::Reinterpret));
    }
    // Otherwise the concrete type is only known at runtime — a capability
    // query (`dyn Mob as Flies`) accepted only once a covering `is` has
    // proven it (the `is`-narrowing then makes this the identity case).
    Some(UserCastVerdict::Reject(UserCastReject::Downcast))
}

/// `true` when `id` names a `trait` type def. Bounds-safe: an
/// out-of-range id (malformed / minimal program) degrades to `false`
/// rather than panicking.
fn is_trait_type(ctx: &LowerCtx, id: axle_hir::TypeId) -> bool {
    matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(axle_hir::HirTypeDef::Trait { .. })
    )
}

pub(crate) fn type_check(
    ctx: &mut LowerCtx,
    inner: &AstExpression,
    against: &AxleType,
    span: Span,
) -> HirExpr {
    let source = convert_expression(ctx, inner);
    // Source already diagnosed upstream — don't cascade. The error
    // sentinel is the Error *kind* (an unresolved identifier carries a
    // `Unit` recovery type). `is` always yields a `Bool`, so the
    // recovery node keeps that type.
    if matches!(source.kind, HirExprKind::Error) || matches!(source.ty, HirType::Error) {
        return ctx.make_error(span, HirType::Bool);
    }
    // `TypeCheck.against` requires a `TypeId`; only user types carry
    // one. Primitive / structural targets (`x is i32`, `x is (int,int)`)
    // are rejected here rather than falling back to a sentinel id
    // that would silently reference whichever type occupies slot 0.
    let resolved = resolve_type(ctx, against, span);
    // Peel pointer / nullable / arena wrappers — `x is Dog` / `x is
    // Dog*` / `x is Dog?` should all resolve to the underlying class
    // id. The hierarchy walker on the codegen side reads the runtime
    // tag through the receiver pointer regardless of the static
    // wrapper shape.
    let against_id = match resolved.peel_class_id() {
        Some(id) => id,
        None => {
            let found = ctx.pretty_type(&resolved);
            ctx.err(crate::error::SemanticError::is_op_non_user_type(
                &found, span,
            ));
            return ctx.make_error(span, HirType::Bool);
        }
    };
    ctx.make_expr(
        span,
        HirType::Bool,
        HirExprKind::TypeCheck(HirTypeCheck {
            expr: Box::new(source),
            against: against_id,
        }),
    )
}

/// Decide which [`CastKind`] lowers `from → to`, or `None` if the
/// pair isn't a supported cast. Only genuine reinterpret candidates
/// (same-shape identity, pointer ↔ pointer) get `Reinterpret`;
/// everything else yields `None` so the caller can diagnose.
fn classify_cast(from: &HirType, to: &HirType) -> Option<CastKind> {
    use HirType::*;
    // Exact match is a no-op reinterpret — keeps `x as T` a trivial
    // pass-through when `x: T`.
    if from == to {
        return Some(CastKind::Reinterpret);
    }
    // Integer → integer, derived from the two widths rather than enumerated.
    // Eight integer types make fifty-six ordered pairs, and a table of that
    // size is not read, it is trusted — a missing pair reads to the user as
    // "cannot cast u32 to u64", which is not a rule anyone could have meant.
    //
    // Equal widths differing only in signedness are a `Reinterpret`: the bits
    // do not move, only the reading of them does, which is precisely what the
    // user wrote the cast to say.
    if let (Some(f), Some(t)) = (from.int_kind(), to.int_kind()) {
        return Some(match f.bits().cmp(&t.bits()) {
            std::cmp::Ordering::Less => CastKind::IntWidening,
            std::cmp::Ordering::Greater => CastKind::IntTruncation,
            std::cmp::Ordering::Equal => CastKind::Reinterpret,
        });
    }
    let kind = match (from, to) {
        // int→float is accepted for every pair, including the lossy ones
        // (`i64 → f32` / `i64 → f64` / `i32 → f32` lose precision past the
        // mantissa). This is tolerated by design — the conversion is total
        // and never traps (unlike float→int, whose out-of-range / rounding
        // is undefined and so must be named by the user). C accepts the
        // same implicit widening; naming it would be noise.
        // Every integer to every float, and back — the instruction each
        // direction needs (`sitofp`/`uitofp`, `fptosi`/`fptoui`) is chosen
        // from the `signedness` stamp, not from the pair named here.
        _ if from.is_integer() && to.is_float() => CastKind::IntToFloat,
        _ if from.is_float() && to.is_integer() => CastKind::FloatToInt,
        (F32, F64) => CastKind::FloatWidening,
        (F64, F32) => CastKind::FloatTruncation,
        // A dynamic array decays to the raw user-data pointer of its
        // heap buffer — the FFI seam, handed to a C binding under
        // `unsafe`. ONLY `array → ptr`: never `array → array` (which
        // would reinterpret the element type and defeat the bounds
        // check) nor `array → i64` (which would fabricate an address),
        // because `is_reinterpretable_ptr` deliberately excludes arrays.
        // The `to`-is-`ptr` shape means the `unsafe`-cast gate in
        // `cast()` always fires on it.
        _ if from.is_dynamic_array() && matches!(to, HirType::Ptr(_)) => CastKind::Reinterpret,
        // Pointer ↔ pointer is still a Reinterpret — the user is
        // explicitly saying "treat this address as a different
        // pointee type". User↔User shapes have already been classified
        // via the hierarchy-aware path in `cast()`.
        _ if is_reinterpretable_ptr(from) && is_reinterpretable_ptr(to) => CastKind::Reinterpret,
        // Pointer ↔ i64 — needed by user `unsafe` code that does
        // explicit pointer arithmetic (`(p as i64 + i * 4) as ptr<T>`).
        // Codegen lowers via LLVM `ptrtoint` / `inttoptr`. Only `i64`
        // is accepted as the integer side so a portable pointer width
        // is the only knob — `i32 as ptr` would silently truncate on
        // a 64-bit host.
        _ if is_reinterpretable_ptr(from) && matches!(to, I64) => CastKind::Reinterpret,
        _ if matches!(from, I64) && is_reinterpretable_ptr(to) => CastKind::Reinterpret,
        _ => return None,
    };
    Some(kind)
}

/// Cast-side superset of [`HirType::is_pointer_like`] — adds
/// `Nullable<T>` because a nullable carries a raw pointer payload and
/// can therefore be reinterpreted to any other pointer-shaped type
/// at the LLVM level. The canonical predicate on `HirType` excludes
/// `Nullable` (it's a value-level option, not a memory wrapper).
///
/// Dynamic arrays are deliberately NOT included: a `T[]` carries a
/// `[capacity|length]` header, so reinterpreting it to another array
/// (`i8[] as i32[]`) or to `i64` would silently defeat the bounds
/// check — a memory-safety hole. The only legitimate `array → raw`
/// decay is the FFI seam, taken as an explicit `unsafe`-gated cast on
/// the malloc result, which is already typed `HeapOwned<T>` (a member
/// of `is_pointer_like`), so it never needs the array form.
fn is_reinterpretable_ptr(ty: &HirType) -> bool {
    ty.is_pointer_like() || matches!(ty, HirType::Nullable(_) | HirType::Ptr(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn int(v: i128) -> Expression {
        Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
    }

    fn flt(v: f64) -> Expression {
        Expression::new(ExpressionKind::FloatLiteral(v), sp(), NodeId::new(0))
    }

    /// `f as i32` in user code is rejected: a lossy float→int cast must
    /// be named (`Math::round` / `truncToInt` / …).
    #[test]
    fn float_to_int_cast_rejected_in_user_code() {
        let mut ctx = LowerCtx::new(); // is_stdlib_module = false
        let e = cast(&mut ctx, &flt(3.9), &AxleType::I32, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert!(
            ctx.errors
                .iter()
                .any(|d| d.message.contains("float-to-int")),
            "expected float-to-int-forbidden diagnostic, got: {:?}",
            ctx.errors
        );
    }

    /// The same cast is allowed inside stdlib code — that's the single
    /// sanctioned float→int site (lowered as saturating `fptosi.sat`).
    #[test]
    fn float_to_int_cast_allowed_in_stdlib_module() {
        let mut ctx = LowerCtx::new();
        ctx.is_stdlib_module = true;
        let e = cast(&mut ctx, &flt(3.9), &AxleType::I64, sp());
        let HirExprKind::Cast(c) = e.kind else {
            panic!("expected a Cast node");
        };
        assert_eq!(c.kind, CastKind::FloatToInt);
    }

    #[test]
    fn i32_to_i64_is_widening() {
        let mut ctx = LowerCtx::new();
        let e = cast(&mut ctx, &int(1), &AxleType::I64, sp());
        let HirExprKind::Cast(c) = e.kind else {
            panic!();
        };
        assert_eq!(c.to, HirType::I64);
        assert_eq!(c.kind, CastKind::IntWidening);
    }

    #[test]
    fn i32_to_f64_is_int_to_float() {
        let mut ctx = LowerCtx::new();
        let e = cast(&mut ctx, &int(1), &AxleType::F64, sp());
        let HirExprKind::Cast(c) = e.kind else {
            panic!();
        };
        assert_eq!(c.kind, CastKind::IntToFloat);
    }

    /// Regression: `int → bool` must be rejected at sema with a
    /// diagnostic; returning `HirExprKind::Error` keeps codegen
    /// from lowering it to a stray LLVM bitcast.
    #[test]
    fn int_to_bool_cast_is_rejected() {
        let mut ctx = LowerCtx::new();
        let e = cast(&mut ctx, &int(1), &AxleType::Boolean, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
        assert!(
            ctx.errors[0].message.contains("invalid cast"),
            "expected invalid-cast diagnostic, got: {}",
            ctx.errors[0].message,
        );
    }

    /// Pointer ↔ pointer is still a legitimate Reinterpret — user
    /// is explicitly saying "treat this address as a different
    /// pointee type".
    #[test]
    fn pointer_to_pointer_cast_is_reinterpret() {
        let mut ctx = LowerCtx::new();
        // Resolve_type maps `ptr<i32>` via `AxleType::Pointer`.
        let from_ty = AxleType::Pointer(Some(Box::new(AxleType::I32)));
        let to_ty = AxleType::Pointer(Some(Box::new(AxleType::I64)));
        let source = Expression::new(ExpressionKind::IntLiteral(0), sp(), NodeId::new(0));
        // Wrap the int in a fake pointer-typed HIR slot by round-
        // tripping through resolve_type. Simpler: verify the
        // classifier directly.
        use crate::hir_builder::types::resolve_type;
        let from = resolve_type(&mut ctx, &from_ty, sp());
        let to = resolve_type(&mut ctx, &to_ty, sp());
        let kind = super::classify_cast(&from, &to).expect("pointer cast should classify");
        assert_eq!(kind, CastKind::Reinterpret);
        // Silence the unused binding warning for `source`.
        let _ = source;
    }

    /// Memory-safety regression: a dynamic array decays to a raw `ptr`
    /// for the FFI seam, but NEVER to another array nor to `i64`.
    /// `i8[] as i32[]` would reinterpret the element stride over a
    /// header'd buffer (then `b[i]` = out-of-bounds), and `array as i64`
    /// would fabricate an address — both must stay unclassifiable so the
    /// caller emits `invalid cast`. The `array → ptr` form is still
    /// `unsafe`-gated by `cast()` (it cannot reach `classify_cast`'s
    /// result un-gated because `to` is `ptr`).
    #[test]
    fn dynamic_array_casts_only_to_ptr() {
        use axle_hir::ArraySize;
        let dyn_arr = |elem| HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        };
        let i8arr = dyn_arr(HirType::I8);
        let i32arr = dyn_arr(HirType::I32);

        assert_eq!(
            classify_cast(&i8arr, &HirType::Ptr(None)),
            Some(CastKind::Reinterpret),
            "array → ptr is the FFI decay"
        );
        assert_eq!(
            classify_cast(&i8arr, &i32arr),
            None,
            "array → array must be rejected (element-stride reinterpret = OOB)"
        );
        assert_eq!(
            classify_cast(&i8arr, &HirType::I64),
            None,
            "array → i64 must be rejected (fabricated address)"
        );
    }

    /// A static array (`i8[N]`, inline, no heap buffer) does not decay
    /// to `ptr` — only the dynamic `T[]` heap form does. Keeps the seam
    /// narrow.
    #[test]
    fn static_array_does_not_decay_to_ptr() {
        use axle_hir::ArraySize;
        let stat = HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Static(4),
        };
        assert_eq!(classify_cast(&stat, &HirType::Ptr(None)), None);
    }

    #[test]
    fn type_check_has_bool_type() {
        let mut ctx = LowerCtx::new();
        // `type_check` requires a registered user type as the
        // target; primitive / unresolved targets produce `HirExpr::Error`.
        ctx.naming
            .ids
            .insert_type("Animal".into(), axle_hir::TypeId::new(0));
        let ty = AxleType::Named {
            name: "Animal".into(),
            generic_args: vec![],
            is_dyn: false,
        };
        let e = type_check(&mut ctx, &int(1), &ty, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert!(matches!(e.kind, HirExprKind::TypeCheck(_)));
    }

    #[test]
    fn type_check_against_primitive_emits_error() {
        let mut ctx = LowerCtx::new();
        let e = type_check(&mut ctx, &int(1), &AxleType::I32, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(ctx.errors.len(), 1);
    }

    /// An `enum` type def is recognised by `is_enum_type`; a non-enum
    /// slot (or out-of-range id) is not.
    #[test]
    fn test_is_enum_type_recognises_enum_def() {
        let mut ctx = LowerCtx::new();
        let id = ctx.program.push_type(axle_hir::HirTypeDef::Enum {
            name: "Color".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![],
            span: sp(),
        });
        assert!(is_enum_type(&ctx, id));
        // An id past the end degrades to `false`, never panics.
        assert!(!is_enum_type(&ctx, axle_hir::TypeId::new(9999)));
    }

    /// Casting an already-errored source must NOT cascade a second
    /// `invalid cast` diagnostic — the caller already reported the
    /// real fault that produced the `HirType::Error` source.
    #[test]
    fn test_cast_errored_source_does_not_cascade() {
        let mut ctx = LowerCtx::new();
        // `undefinedVar as i32` — the identifier miss is the one and
        // only diagnostic.
        let bad = Expression::new(
            ExpressionKind::Identifier("undefinedVar".into()),
            sp(),
            NodeId::new(0),
        );
        let e = cast(&mut ctx, &bad, &AxleType::I32, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(
            ctx.errors.len(),
            1,
            "errored cast source must not stack a second diagnostic, got {:?}",
            ctx.errors
        );
    }

    /// Register a class named `name` with an optional base, returning its
    /// `TypeId`. Used to build hierarchy fixtures for the cast classifier.
    fn push_class(
        ctx: &mut LowerCtx,
        name: &str,
        base: Option<axle_hir::TypeId>,
    ) -> axle_hir::TypeId {
        ctx.program.push_type(axle_hir::HirTypeDef::Class {
            name: name.into(),
            base,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        })
    }

    /// `enumVal as i32` is the FFI passerelle: an enum unwraps to its
    /// backing integer width via `CastKind::EnumToInt`. Drives the full
    /// `cast()` path off an enum-typed identifier so the dedicated
    /// `EnumToInt` arm (not the structural classifier) is exercised.
    #[test]
    fn cast_enum_to_int_is_enum_to_int() {
        use crate::hir_builder::scope::{Symbol, SymbolKind};
        use axle_hir::LocalId;

        let mut ctx = LowerCtx::new();
        let enum_id = ctx.program.push_type(axle_hir::HirTypeDef::Enum {
            name: "Color".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![],
            span: sp(),
        });
        // Bind `c : Color` so the cast source lowers to `User(enum_id)`.
        ctx.fn_ctx.scope.declare(
            "c".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(0)),
                ty: HirType::User(enum_id),
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        let src = Expression::new(ExpressionKind::Identifier("c".into()), sp(), NodeId::new(0));
        let e = cast(&mut ctx, &src, &AxleType::I32, sp());
        let HirExprKind::Cast(c) = e.kind else {
            panic!("expected a Cast node, got errors {:?}", ctx.errors);
        };
        assert_eq!(c.kind, CastKind::EnumToInt);
        assert_eq!(c.to, HirType::I32);
    }

    /// `child as Parent` (upcast) is a safe `Reinterpret`.
    #[test]
    fn classify_user_cast_upcast_is_reinterpret() {
        let mut ctx = LowerCtx::new();
        let parent = push_class(&mut ctx, "Animal", None);
        let child = push_class(&mut ctx, "Dog", Some(parent));
        let verdict = classify_user_cast(&ctx, &HirType::User(child), &HirType::User(parent));
        assert!(
            matches!(
                verdict,
                Some(UserCastVerdict::Accept(CastKind::Reinterpret))
            ),
            "child as Parent must be an accepted Reinterpret"
        );
    }

    /// `Parent as Child` (downcast) is rejected — sound only after an `is`
    /// narrowing, which would make it an identity Reinterpret, so a
    /// downcast reaching the classifier is by definition unproven.
    #[test]
    fn classify_user_cast_downcast_is_rejected() {
        let mut ctx = LowerCtx::new();
        let parent = push_class(&mut ctx, "Animal", None);
        let child = push_class(&mut ctx, "Dog", Some(parent));
        let verdict = classify_user_cast(&ctx, &HirType::User(parent), &HirType::User(child));
        assert!(
            matches!(
                verdict,
                Some(UserCastVerdict::Reject(UserCastReject::Downcast))
            ),
            "Parent as Child must be rejected as an unproven downcast"
        );
    }

    /// Two classes with no ancestor relationship — the cast can never
    /// succeed at runtime, so it is rejected statically as `Unrelated`.
    #[test]
    fn classify_user_cast_unrelated_is_rejected() {
        let mut ctx = LowerCtx::new();
        let a = push_class(&mut ctx, "Cat", None);
        let b = push_class(&mut ctx, "Car", None);
        let verdict = classify_user_cast(&ctx, &HirType::User(a), &HirType::User(b));
        assert!(
            matches!(
                verdict,
                Some(UserCastVerdict::Reject(UserCastReject::Unrelated))
            ),
            "two unrelated classes must be rejected as Unrelated"
        );
    }

    /// Bind `p : i64` so a `p as ptr<i32>` source classifies as the
    /// `i64 → ptr` reinterpret (only `i64` is the accepted int side).
    fn declare_i64(ctx: &mut LowerCtx, name: &str) -> Expression {
        use crate::hir_builder::scope::{Symbol, SymbolKind};
        use axle_hir::LocalId;
        ctx.fn_ctx.scope.declare(
            name.into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(0)),
                ty: HirType::I64,
                mutability: axle_ast::Mutability::Mutable,
            },
        );
        Expression::new(
            ExpressionKind::Identifier(name.into()),
            sp(),
            NodeId::new(0),
        )
    }

    /// A `ptr` cast outside `unsafe` is rejected — fabricating or
    /// reinterpreting an address defeats provenance / bounds tracking and
    /// is only legal in an `unsafe` block.
    #[test]
    fn ptr_cast_outside_unsafe_is_rejected() {
        let mut ctx = LowerCtx::new(); // in_unsafe() == false
                                       // `p as ptr<i32>` with `p : i64` — a classifiable `i64 → ptr`
                                       // reinterpret whose raw-`ptr` target trips the unsafe gate.
        let src = declare_i64(&mut ctx, "p");
        let to_ty = AxleType::Pointer(Some(Box::new(AxleType::I32)));
        let e = cast(&mut ctx, &src, &to_ty, sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert!(
            ctx.errors.iter().any(|d| d.message.contains("unsafe")),
            "a ptr cast outside unsafe must emit the raw-ptr-op diagnostic, got {:?}",
            ctx.errors
        );
    }

    /// The dual: the same `i64 → ptr` cast inside `unsafe` is accepted as
    /// a `Reinterpret`.
    #[test]
    fn ptr_cast_inside_unsafe_is_reinterpret() {
        let mut ctx = LowerCtx::new();
        let src = declare_i64(&mut ctx, "p");
        let to_ty = AxleType::Pointer(Some(Box::new(AxleType::I32)));
        let e = ctx.with_unsafe(|ctx| cast(ctx, &src, &to_ty, sp()));
        let HirExprKind::Cast(c) = e.kind else {
            panic!("expected a Cast node inside unsafe");
        };
        assert_eq!(c.kind, CastKind::Reinterpret);
    }

    /// `p as i64` (pointer → integer) classifies as `Reinterpret`, and the
    /// round-trip `i64 → ptr` does too — the explicit pointer-arithmetic
    /// seam. `i32 as ptr` must NOT classify (would truncate an address on
    /// a 64-bit host).
    #[test]
    fn ptr_to_i64_roundtrip_is_reinterpret() {
        let mut ctx = LowerCtx::new();
        use crate::hir_builder::types::resolve_type;
        let ptr = resolve_type(
            &mut ctx,
            &AxleType::Pointer(Some(Box::new(AxleType::I32))),
            sp(),
        );
        // ptr → i64
        assert_eq!(
            super::classify_cast(&ptr, &HirType::I64),
            Some(CastKind::Reinterpret),
            "ptr as i64 must be a Reinterpret"
        );
        // i64 → ptr
        assert_eq!(
            super::classify_cast(&HirType::I64, &ptr),
            Some(CastKind::Reinterpret),
            "i64 as ptr must be a Reinterpret"
        );
        // i32 → ptr must NOT classify — only i64 is the accepted int side.
        assert_eq!(
            super::classify_cast(&HirType::I32, &ptr),
            None,
            "i32 as ptr must be rejected (would truncate an address)"
        );
    }

    /// `undefinedVar is Animal` must not cascade either — the source
    /// miss is the only diagnostic and the node stays `Bool`-typed.
    #[test]
    fn test_type_check_errored_source_does_not_cascade() {
        let mut ctx = LowerCtx::new();
        ctx.naming
            .ids
            .insert_type("Animal".into(), axle_hir::TypeId::new(0));
        let bad = Expression::new(
            ExpressionKind::Identifier("undefinedVar".into()),
            sp(),
            NodeId::new(0),
        );
        let ty = AxleType::Named {
            name: "Animal".into(),
            generic_args: vec![],
            is_dyn: false,
        };
        let e = type_check(&mut ctx, &bad, &ty, sp());
        assert_eq!(e.ty, HirType::Bool);
        assert_eq!(
            ctx.errors.len(),
            1,
            "errored type-check source must not cascade, got {:?}",
            ctx.errors
        );
    }
}
