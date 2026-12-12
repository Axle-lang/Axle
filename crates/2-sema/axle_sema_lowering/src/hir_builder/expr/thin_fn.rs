//! Degrading a function value to a thin C function pointer.
//!
//! Pipeline role: called at the boundaries where a value meets a declared
//! type — a call argument, a variable's declared type, a field store.
//!
//! Entry: an expression and the type the slot wants. Exit: `true` when the
//! expression was retyped to the thin shape, `false` when the target was
//! not a thin function type at all — and a diagnostic when it *was* and
//! the value could not become one.
//!
//! # Why this is a retyping and not a cast
//!
//! An Axle function value is the fat `{ code, env }`; a C one is the
//! function's own address. Between a named function and its thin form
//! there is nothing to convert: the address was always there, and the fat
//! shape is what codegen would have *built* around it. So the node keeps
//! its identity and changes its type, and codegen emits whichever shape
//! the type asks for. A cast node would say a conversion happened at
//! runtime, and none does.
//!
//! The bare `null` literal is retyped the same way — "no function" is the zero
//! word, not a conversion — and is the one value that takes a thin slot without
//! naming a function.
//!
//! # The three refusals, and why each is its own message
//!
//! A thin pointer is one word called with exactly the declared
//! parameters. Three things a function can be make that impossible, and
//! they are unrelated problems with unrelated fixes:
//!
//! * it **captures** — there is an environment and nowhere to put it. A
//!   lambda that captures nothing is *not* refused: sema hoists it to a
//!   top-level function during lowering, and its address is then as good
//!   as any other's;
//! * it **can throw** — the unwind would cross a frame the foreign caller
//!   owns, which has no landing pad for it;
//! * it is **async** — the body is a state machine, not something a
//!   caller can invoke and wait on.
//!
//! One code (E0748), three messages. Told only "this cannot be a C
//! function pointer", a reader has to guess which of the three they hit —
//! and the fix for each is a different edit.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// Retype `expr` to the thin function type `target` asks for, if it can.
///
/// Answers `false` — silently, having done nothing — when `target` is not
/// a thin function type. That is the ordinary case at every boundary this
/// is called from, so it must stay free of diagnostics: the caller goes
/// on to its normal assignability rules.
pub(crate) enum Adoption {
    /// The target was not a thin function type. Nothing was done and
    /// nothing was said — the caller goes on to its ordinary rules.
    NotApplicable,
    /// The expression now carries the thin type.
    Adopted,
    /// The target *was* a thin function type and this value cannot take
    /// it. A diagnostic naming the reason has been pushed, so the caller
    /// must not also run its ordinary rules — "expected `extern "C"` fn,
    /// found fn" beside the real reason is one cause reported twice, and
    /// the generic half is the one that reads first.
    Refused,
}

pub(crate) fn adopt_thin_fn_type(
    ctx: &mut LowerCtx,
    expr: &mut HirExpr,
    target: &HirType,
) -> Adoption {
    let HirType::Function(want) = target else {
        return Adoption::NotApplicable;
    };
    if !want.abi.is_thin() {
        return Adoption::NotApplicable;
    }

    // The bare `null` literal takes the thin slot directly: one word, whose
    // zero is "no function". It is the one value that crosses without naming
    // a function, so it is settled before the function-shaped refusals below,
    // none of which can say anything about a value that names no function.
    if null_takes_thin_fn_type(expr, target) {
        return Adoption::Adopted;
    }

    // A lambda still a lambda here is capturing: non-capturing ones are hoisted
    // to a top-level function and arrive as `FnValue`. Refused **before** the
    // "already this type" shortcut: a lambda argument is lowered against the
    // parameter's signature, so it arrives already *typed* thin — handed the
    // type, not earning it. Shortcutting would let a two-word value into a
    // one-word slot with nothing left to notice.
    if matches!(expr.kind, HirExprKind::Lambda(_) | HirExprKind::Closure(_)) {
        ctx.err(SemanticError::not_a_c_function_pointer_captures(expr.span));
        return Adoption::Refused;
    }

    // Already thin, and already this shape: nothing to do. Answering
    // `Adopted` is what lets a thin value flow through a second boundary
    // without being re-examined — a parameter holding one, a field read.
    if expr.ty == *target {
        return Adoption::Adopted;
    }
    let HirType::Function(have) = &expr.ty else {
        return Adoption::NotApplicable;
    };

    // The signatures must match on everything but the ABI — that is the
    // one thing this changes, and a mismatched parameter list is an
    // ordinary type error the caller reports better than this could.
    if have.params != want.params || have.return_type != want.return_type {
        return Adoption::NotApplicable;
    }

    match &expr.kind {
        // A capturing lambda (`Lambda` before the hoist, `Closure` after) is refused — the fix
        // is to give it a name. A non-capturing one *could* become one word and is refused too:
        // answering otherwise means running the capture analysis inside a type coercion.
        HirExprKind::FnValue(fid) => {
            if let Some(why) = refusal(ctx, *fid, expr.span) {
                ctx.err(why);
                return Adoption::Refused;
            }
            expr.ty = target.clone();
            Adoption::Adopted
        }

        // A binding, a field, a call result — something holding a function
        // value rather than naming one. Its address is not a constant this
        // program can hand over, and the fat pair it does hold is not one
        // word.
        _ => {
            ctx.err(SemanticError::not_a_c_function_pointer_not_named(expr.span));
            Adoption::Refused
        }
    }
}

/// Retype a bare `null` literal to `target` when `target` is a thin C
/// function pointer, answering whether it did.
///
/// A thin pointer is one machine word and "no function" is the zero word, so
/// the null literal *is* a value of that type: nothing converts at runtime and
/// no `unsafe` is owed — the cast that re-spells a loader's address is where
/// `unsafe` belongs, and there is no address here. Reading this in a slot the
/// author left nothing in is what a C callback field is for.
///
/// Shared with comparison (`f == null`), where the two sides must meet on one
/// type before the ordinary equality rules look at them.
pub(crate) fn null_takes_thin_fn_type(expr: &mut HirExpr, target: &HirType) -> bool {
    if !matches!(expr.kind, HirExprKind::NullLiteral) {
        return false;
    }
    if !matches!(target, HirType::Function(sig) if sig.abi.is_thin()) {
        return false;
    }
    expr.ty = target.clone();
    true
}

/// The reason `fid` cannot be handed out as a C function pointer, or
/// `None` when it can.
///
/// Reads the function's **declared** contract rather than an analysis
/// result, because this runs while bodies are still being lowered. The
/// declared `throws` set is the contract a caller on the other side would
/// have to honour, and it is the thing the author can see and change; a
/// body that throws past its declaration is already a separate
/// diagnostic.
fn refusal(
    ctx: &LowerCtx,
    fid: axle_hir_core::ids::FunctionId,
    span: Span,
) -> Option<SemanticError> {
    let f = ctx.program.functions.get(fid.0 as usize)?;
    if f.is_async {
        return Some(SemanticError::not_a_c_function_pointer_async(&f.name, span));
    }
    if !f.throws.is_empty() {
        return Some(SemanticError::not_a_c_function_pointer_throws(
            &f.name, span,
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code_recovering;

    const QSORT: &str = r#"extern "C" fn qsort(base : ptr, n : i64, size : i64, cmp : extern "C" (ptr, ptr) => i32) : void;"#;

    fn errors_of(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn count_code(errors: &[SemanticError], code: ErrorCode) -> usize {
        errors.iter().filter(|e| e.code == code).count()
    }

    // A binding holds the fat `{ code, env }` pair, which has no single address to hand over.
    #[test]
    fn test_function_value_held_in_a_binding_is_refused_as_a_c_pointer_e0748() {
        let source = format!(
            "{QSORT} fn cmpI32(a : ptr, b : ptr) : i32 {{ return 0; }} \
             fn main() : i32 {{ let xs : i32[1] = [1]; let held = cmpI32; \
             unsafe {{ qsort((&xs[0]) as ptr, 1, 4, held); }} return 0; }}"
        );
        let errors = errors_of(&source);
        assert_eq!(count_code(&errors, ErrorCode::E0748), 1, "{errors:?}");
    }

    // A function that can throw would unwind across a frame with no landing pad for it.
    #[test]
    fn test_throwing_named_function_as_a_c_pointer_is_refused_e0748() {
        let source = format!(
            "exception Boom {{ }} {QSORT} \
             fn cmpI32(a : ptr, b : ptr) : i32 ! Boom {{ throw Boom(\"nope\"); }} \
             fn main() : i32 {{ let xs : i32[1] = [1]; \
             unsafe {{ qsort((&xs[0]) as ptr, 1, 4, cmpI32); }} return 0; }}"
        );
        let errors = errors_of(&source);
        assert_eq!(count_code(&errors, ErrorCode::E0748), 1, "{errors:?}");
    }

    // A capturing lambda has an environment, and one word cannot carry it.
    #[test]
    fn test_capturing_lambda_as_a_c_pointer_is_refused_e0748() {
        let source = format!(
            "{QSORT} fn main() : i32 {{ let xs : i32[1] = [1]; let bias : i32 = 3; \
             unsafe {{ qsort((&xs[0]) as ptr, 1, 4, (a : ptr, b : ptr) => bias); }} return 0; }}"
        );
        let errors = errors_of(&source);
        assert_eq!(count_code(&errors, ErrorCode::E0748), 1, "{errors:?}");
    }

    #[test]
    fn test_named_function_passed_as_a_c_callback_is_silent() {
        let source = format!(
            "{QSORT} fn cmpI32(a : ptr, b : ptr) : i32 {{ \
             unsafe {{ let pa : ptr<i32> = a as ptr<i32>; let pb : ptr<i32> = b as ptr<i32>; \
             if (*pa < *pb) {{ return -1; }} if (*pa > *pb) {{ return 1; }} return 0; }} }} \
             fn main() : i32 {{ let xs : i32[4] = [5, 2, 9, 1]; \
             unsafe {{ qsort((&xs[0]) as ptr, 4, 4, cmpI32); }} return xs[0]; }}"
        );
        let errors = errors_of(&source);
        assert!(errors.is_empty(), "{errors:?}");
    }

    // "No function" is the zero word, so the null literal fits a thin slot without a cast.
    #[test]
    fn test_null_literal_takes_a_thin_function_slot_silently() {
        let errors = errors_of(r#"fn main() : void { let g : extern "C" (i32) => i32 = null; }"#);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
