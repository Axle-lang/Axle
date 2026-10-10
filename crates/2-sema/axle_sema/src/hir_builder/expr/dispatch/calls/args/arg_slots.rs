//! Expected-type propagation for an argument whose shape has no type of its
//! own until the parameter gives it one.
//!
//! Pipeline role: between resolving a callee and lowering its arguments.
//! Entry: the resolved target and the AST arguments. Exit: the lowered
//! arguments, the ones that needed the parameter's type built against it.
//!
//! Two shapes need it. An untyped lambda parameter (`(a, b) => …`) infers
//! from the callee's function-typed parameter, so the call reads
//! `list.sortBy((a, b) => a - b)`. An array literal takes both its element
//! type and its *shape* from the parameter: `f([0, 7, 64])` into an `i64[]`
//! is three `i64`s in a headered heap array, where its own reading is three
//! `i32`s in a headerless inline one — neither the width the slot stores nor
//! the header its bounds check reads.
//!
//! Only those two pay the lookup, and only when one is present. Everything
//! else keeps the type it has and meets the parameter at
//! `signature::coerce_call_args`, which widens and boxes it — retyping a
//! literal argument that already flows would hand the later passes a
//! different HIR for the same value.

use axle_ast::{Expression as AstExpression, ExpressionKind};
use axle_hir::{HirCallTarget, HirExpr, HirType, HirTypeDef, TypeId};

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::into_slot;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::resolution::resolve_method;
use crate::hir_builder::stdlib_class;

/// `true` when the argument's shape has no type of its own — a lambda, whose
/// parameters infer, or an array literal, whose element type and header come
/// from the slot.
pub(crate) fn wants_the_slot_type(a: &AstExpression) -> bool {
    matches!(
        a.kind,
        ExpressionKind::Lambda { .. }
            | ExpressionKind::ArrayInit(_)
            | ExpressionKind::ArrayRepeat { .. }
    )
}

/// Convert method-call arguments, threading each parameter's declared type
/// into the arguments that need it.
pub(crate) fn convert_method_args(
    ctx: &mut LowerCtx,
    receiver_class: Option<TypeId>,
    method: &str,
    args: &[AstExpression],
) -> Vec<HirExpr> {
    let expected = if args.iter().any(wants_the_slot_type) {
        method_param_types(ctx, receiver_class, method, args.len())
    } else {
        Vec::new()
    };
    convert_with_expected(ctx, args, &expected)
}

/// Convert free-call arguments, threading each parameter's declared type into
/// the arguments that need it.
///
/// Only a direct, non-generic `Function` target pays the lookup, and only when
/// one of those arguments is present. A generic callee's `fid` is not yet
/// monomorphised — its parameter types are still the template's — so its
/// arguments keep their own, and a lambda there falls back to annotated
/// parameters.
pub(crate) fn convert_fn_args(
    ctx: &mut LowerCtx,
    target: &HirCallTarget,
    args: &[AstExpression],
) -> Vec<HirExpr> {
    let expected: Vec<Option<HirType>> = match target {
        HirCallTarget::Function(fid) if args.iter().any(wants_the_slot_type) => {
            match ctx.program.functions.get(fid.0 as usize) {
                Some(f) if f.type_params.is_empty() => (0..args.len())
                    .map(|i| f.params.get(i).map(|p| p.ty.clone()))
                    .collect(),
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    convert_with_expected(ctx, args, &expected)
}

/// Lower each argument, building the two shapes above against their
/// parameter's type and every other argument as it stands.
fn convert_with_expected(
    ctx: &mut LowerCtx,
    args: &[AstExpression],
    expected: &[Option<HirType>],
) -> Vec<HirExpr> {
    args.iter()
        .enumerate()
        .map(|(i, a)| {
            let slot = expected.get(i).and_then(|o| o.as_ref());
            match (&a.kind, slot) {
                // The array literal goes through the same door a `let`, a
                // field store and a `return` take, so the four answer alike.
                (ExpressionKind::ArrayInit(_) | ExpressionKind::ArrayRepeat { .. }, Some(_)) => {
                    into_slot::lower_into_slot(ctx, a, slot, into_slot::SlotKind::Place)
                }
                (ExpressionKind::Lambda { .. }, Some(HirType::Function(sig))) => {
                    // Consumed immediately by the very next `convert_expression`
                    // — the lambda arg — which reaches `ctrl::lambda::check` and
                    // `.take()`s it before lowering any other argument. So the
                    // signature never leaks from one arg slot into another.
                    ctx.fn_ctx.expected_lambda_sig = Some(sig.clone());
                    convert_expression(ctx, a)
                }
                _ => convert_expression(ctx, a),
            }
        })
        .collect()
}

/// The substituted user-visible parameter types of `method` on
/// `receiver_class` (the implicit `self` offset removed by aligning the
/// declared parameter count to `arg_count`). `None` per slot when the method
/// or class is unresolvable — the lambda then falls back to typed parameters.
fn method_param_types(
    ctx: &LowerCtx,
    receiver_class: Option<TypeId>,
    method: &str,
    arg_count: usize,
) -> Vec<Option<HirType>> {
    let none = || vec![None; arg_count];
    let Some(class) = receiver_class else {
        return none();
    };
    let Some(resolved) = resolve_method(ctx, class, method) else {
        return none();
    };
    let Some(func) = ctx.program.functions.get(resolved.function.0 as usize) else {
        return none();
    };
    // Best-effort receiver-prefix alignment: the leading receiver params
    // (`self`) are the difference between the declared and the user-supplied
    // arity, so skip them. When trailing optional params were dropped at the
    // call site this over-skips, landing an untyped lambda param on a
    // non-`Function` slot — which simply falls back to requiring an annotation
    // (E0001 on the lambda body), never a miscompile.
    let off = func.params.len().saturating_sub(arg_count);
    let subst = match ctx.program.type_def(class) {
        HirTypeDef::Class { type_args, .. } => type_args.clone(),
        _ => Vec::new(),
    };
    (0..arg_count)
        .map(|i| {
            func.params.get(off + i).map(|p| {
                if subst.is_empty() {
                    p.ty.clone()
                } else {
                    stdlib_class::substitute(&p.ty, &subst)
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_hir::HirType;

    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    /// A hoisted (non-capturing) lambda's `HirFunction` — every lowered
    /// lambda argument lands on `HirProgram.functions` with a name
    /// starting `__lambda_` (`ctrl::lambda::hoist_to_function`).
    fn hoisted_lambda(hir: &axle_hir::HirProgram) -> &axle_hir::HirFunction {
        hir.functions
            .iter()
            .find(|f| f.name.starts_with("__lambda_"))
            .expect("a hoisted lambda function must exist in the lowered program")
    }

    /// `apply(f : (i32, i32) => i32, …)` called with an untyped lambda arg
    /// `(x, y) => x - y` — `convert_fn_args` threads `apply`'s declared
    /// `Function` param type into `ctx.fn_ctx.expected_lambda_sig`, so
    /// both untyped params infer `i32` rather than poisoning to `Error`
    /// (which would reject the program with E0730).
    #[test]
    fn test_convert_fn_args_infers_untyped_lambda_params_from_function_target() {
        let src = "\
pub fn apply(f : (i32, i32) => i32, a : i32, b : i32) : i32 {\n\
    return f(a, b);\n\
}\n\
fn use_it() : i32 {\n\
    return apply((x, y) => x - y, 5, 2);\n\
}\n\
";
        let hir = analyze_code(src).expect("lambda-arg-inference program compiles");
        let lambda_fn = hoisted_lambda(&hir);
        assert_eq!(
            lambda_fn
                .params
                .iter()
                .map(|p| p.ty.clone())
                .collect::<Vec<_>>(),
            vec![HirType::I32, HirType::I32],
            "both untyped lambda params must infer i32 from apply's declared Function param"
        );
    }

    /// A lambda argument passed to a **constructor** call is not one of
    /// the shapes `convert_fn_args` threads an expected signature for
    /// (only a direct, non-generic `HirCallTarget::Function` is) — its
    /// untyped params get no expected type, poison to `Error`, and the
    /// lambda is rejected with E0730 rather than silently mistyped. This
    /// is the conservative-fallback edge case the module doc calls out.
    #[test]
    fn test_convert_fn_args_constructor_target_lambda_param_unresolved_errors() {
        let src = "\
class Box {\n\
    f : (i32, i32) => i32;\n\
    constructor(cb : (i32, i32) => i32) { self.f = cb; }\n\
}\n\
fn use_it() : i32 {\n\
    let mut b : Box = new Box((x, y) => x - y);\n\
    return 0;\n\
}\n\
";
        let errs =
            analyze_code(src).expect_err("an untyped lambda arg to a constructor must be rejected");
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0730),
            "expected E0730 (lambda_param_type_unresolved), got {errs:#?}"
        );
    }

    /// `r.apply(f : (i32, i32) => i32, a, b)` called on a class instance
    /// with an untyped lambda arg — `convert_method_args` /
    /// `method_param_types` must align the declared method params against
    /// the call's user-supplied arity by skipping the leading `self` slot
    /// (`off = func.params.len() - arg_count`), so the lambda still infers
    /// `i32` from the SECOND declared param, not the first (`self`).
    #[test]
    fn test_convert_method_args_infers_untyped_lambda_params_with_self_offset() {
        let src = "\
class Runner {\n\
    constructor() {}\n\
    pub fn apply(self, f : (i32, i32) => i32, a : i32, b : i32) : i32 {\n\
        return f(a, b);\n\
    }\n\
}\n\
fn use_it() : i32 {\n\
    let r : Runner = new Runner();\n\
    return r.apply((x, y) => x - y, 5, 2);\n\
}\n\
";
        let hir = analyze_code(src).expect("method-lambda-arg-inference program compiles");
        let lambda_fn = hoisted_lambda(&hir);
        assert_eq!(
            lambda_fn
                .params
                .iter()
                .map(|p| p.ty.clone())
                .collect::<Vec<_>>(),
            vec![HirType::I32, HirType::I32],
            "the self-offset alignment must land the lambda's inference on the \
             SECOND declared method param (`f`), not `self`"
        );
    }
}
