//! `sizeof<T>()` / `offsetof(T, field)` — deciding what may be measured.
//!
//! Pipeline role: lowers the two AST measurement forms to
//! `HirExprKind::LayoutQuery`. Entry: a resolved type and, for
//! `offsetof`, a field name. Exit: a node typed `i64` carrying the type
//! and the field's **declaration** index — or a diagnostic.
//!
//! The number itself is not computed here and cannot be: the struct is
//! laid out by LLVM from the target's datalayout, and a second
//! computation on this side would be a table to keep in step with the one
//! that decides.
//!
//! What sema owns is the question one step up — *may this type be measured at
//! all* — and that is a question about promises, not about bytes.
//!
//! # The rule, and which way it is conservative
//!
//! A number a program can write down has to be a number the compiler is
//! bound to keep.
//!
//! An ordinary record is packed by a heuristic that is free to improve, so its
//! size is a decision, not a contract — measuring it would hand the program a
//! value that a later release is entitled to change. So:
//!
//! * **`sizeof<T>()`** accepts what has a fixed footprint on every
//!   supported target: the scalars, `ptr`, a static array of those, and a
//!   record that declared its layout.
//! * **`offsetof(T, f)`** accepts only the last of those. A scalar has no
//!   fields, and an ordinary record's field *positions* are exactly what
//!   the packing rearranges.
//!
//! The refusal (E0752) is the conservative direction here: it costs a
//! program that has to add `extern "C"` to a declaration, where accepting
//! would cost a file format written against a number the next release
//! moves.

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_ast::types::AxleType;
use axle_hir::expr::{HirExpr, HirExprKind, HirLayoutQuery};
use axle_hir::pretty;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;

/// Lower `sizeof<T>()`.
pub(in crate::hir_builder) fn size_of(
    ctx: &mut LowerCtx,
    target: &AxleType,
    span: Span,
) -> HirExpr {
    let ty = resolve_type(ctx, target, span);
    if !is_measurable(ctx, &ty) {
        ctx.err(SemanticError::layout_not_promised(
            "sizeof",
            &pretty::pretty_type(&ctx.program.types, &ty),
            span,
        ));
    }
    query(ctx, span, ty, None)
}

/// Lower `offsetof(T, field)`.
pub(in crate::hir_builder) fn offset_of(
    ctx: &mut LowerCtx,
    target: &AxleType,
    field: &str,
    span: Span,
) -> HirExpr {
    let ty = resolve_type(ctx, target, span);
    let rendered = pretty::pretty_type(&ctx.program.types, &ty);

    // A promised record is the only thing with an offset worth naming, so
    // that is checked before the field: told "no such field `x`" about a
    // type whose fields could not be measured anyway, a reader would go
    // looking for a typo.
    let Some(id) = promised_record(ctx, &ty) else {
        ctx.err(SemanticError::layout_not_promised(
            "offsetof", &rendered, span,
        ));
        return query(ctx, span, ty, Some(FieldIndex::new(0)));
    };
    let index = match field_index(ctx, id, field) {
        Some(i) => i,
        None => {
            ctx.err_unknown_field(&ty, field, span);
            FieldIndex::new(0)
        }
    };
    query(ctx, span, ty, Some(index))
}

/// Build the node. Typed `i64` in both forms: a byte count and a byte
/// offset are the same kind of number, and giving them one type keeps a
/// mixed expression (`base + offsetof(…)`) from needing a cast.
fn query(ctx: &mut LowerCtx, span: Span, ty: HirType, field: Option<FieldIndex>) -> HirExpr {
    ctx.make_expr(
        span,
        HirType::I64,
        HirExprKind::LayoutQuery(HirLayoutQuery { ty, field }),
    )
}

/// Whether `ty` has a size that is fixed on every supported target.
///
/// Deliberately the same set `hir_checks::ffi::extern_layout` admits inside a
/// promised record, and for the same reason: a shape C has a declaration
/// for is a shape whose footprint does not depend on a decision the
/// compiler is free to revisit.
fn is_measurable(ctx: &LowerCtx, ty: &HirType) -> bool {
    match ty {
        HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Ptr(_) => true,
        // A thin C function pointer is one machine word on every target
        // this compiler emits for; the fat Axle value is two, and its
        // shape is the compiler's to change.
        HirType::Function(sig) if sig.abi.is_thin() => true,
        HirType::Array { elem, size } => {
            !matches!(size, ArraySize::Dynamic) && is_measurable(ctx, elem)
        }
        HirType::User(_) => promised_record(ctx, ty).is_some(),
        _ => false,
    }
}

/// The type id of `ty` when it is a record that declared its layout.
fn promised_record(ctx: &LowerCtx, ty: &HirType) -> Option<TypeId> {
    let HirType::User(id) = ty else {
        return None;
    };
    ctx.program.layout_repr.contains_key(id).then_some(*id)
}

/// The declaration index of `field` within `id`, read off the same layout
/// table every `obj.field` access resolves through — so a measurement and
/// a read cannot disagree about which field is meant.
fn field_index(ctx: &LowerCtx, id: TypeId, field: &str) -> Option<FieldIndex> {
    ctx.naming
        .sigs
        .field_layouts
        .get(&id)?
        .iter()
        .position(|e| e.name == field)
        .map(FieldIndex::at)
}

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code_recovering;

    fn errors_of(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn count_code(errors: &[SemanticError], code: ErrorCode) -> usize {
        errors.iter().filter(|e| e.code == code).count()
    }

    // An ordinary record is arranged by a heuristic the compiler may change, so
    // measuring it is refused: the number would become a promise it cannot keep.
    #[test]
    fn test_sizeof_ordinary_struct_is_refused_e0752() {
        let errors = errors_of(
            r#"struct Point { x : i32; y : i32; }
               fn main() : void { let size : i64 = sizeof<Point>(); }"#,
        );
        assert_eq!(count_code(&errors, ErrorCode::E0752), 1, "{errors:?}");
    }

    // The promised-layout check comes before the field lookup, so the reader is
    // told about the layout and not sent to hunt for a misspelt field.
    #[test]
    fn test_offsetof_ordinary_struct_is_refused_before_the_field_is_looked_up() {
        let errors = errors_of(
            r#"struct Point { x : i32; y : i32; }
               fn main() : void { let off : i64 = offsetof(Point, y); }"#,
        );
        assert_eq!(count_code(&errors, ErrorCode::E0752), 1, "{errors:?}");
        assert_eq!(count_code(&errors, ErrorCode::E0016), 0, "{errors:?}");
    }

    #[test]
    fn test_sizeof_extern_struct_is_silent() {
        let errors = errors_of(
            r#"extern "C" struct Point { x : i32; y : i32; }
               fn main() : void { let size : i64 = sizeof<Point>(); }"#,
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn test_offsetof_extern_struct_declared_field_is_silent() {
        let errors = errors_of(
            r#"extern "C" struct Point { x : i32; y : i32; }
               fn main() : void { let off : i64 = offsetof(Point, y); }"#,
        );
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn test_offsetof_unknown_field_on_extern_struct_is_e0016() {
        let errors = errors_of(
            r#"extern "C" struct Point { x : i32; y : i32; }
               fn main() : void { let off : i64 = offsetof(Point, z); }"#,
        );
        assert_eq!(count_code(&errors, ErrorCode::E0016), 1, "{errors:?}");
    }

    // The factory takes `(type_name, field)`. `offset_of` passes `(field, rendered)`,
    // so the message renders the field where the type belongs; this asserts the
    // correct text and fails while the arguments stay in that order.
    #[test]
    fn test_offsetof_unknown_field_message_names_the_field_then_the_type() {
        let errors = errors_of(
            r#"extern "C" struct Point { x : i32; y : i32; }
               fn main() : void { let off : i64 = offsetof(Point, z); }"#,
        );
        let missing = errors
            .iter()
            .find(|e| e.code == ErrorCode::E0016)
            .expect("an undeclared field must be reported as E0016");
        assert_eq!(missing.message, "`Point` has no field `z`");
    }

    #[test]
    fn test_sizeof_string_is_refused_e0752() {
        let errors = errors_of("fn main() : void { let size : i64 = sizeof<string>(); }");
        assert_eq!(count_code(&errors, ErrorCode::E0752), 1, "{errors:?}");
    }

    // A dynamic array's length is decided at run time, so it has no fixed footprint.
    #[test]
    fn test_sizeof_dynamic_array_is_refused_e0752() {
        let errors = errors_of("fn main() : void { let size : i64 = sizeof<i32[]>(); }");
        assert_eq!(count_code(&errors, ErrorCode::E0752), 1, "{errors:?}");
    }

    #[test]
    fn test_sizeof_scalar_i32_is_silent() {
        let errors = errors_of("fn main() : void { let size : i64 = sizeof<i32>(); }");
        assert!(errors.is_empty(), "{errors:?}");
    }
}
