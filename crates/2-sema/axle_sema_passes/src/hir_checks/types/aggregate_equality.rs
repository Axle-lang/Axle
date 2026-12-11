//! `==` / `!=` on an operand no comparison lowering can consume (E0761).
//!
//! # Pipeline role
//!
//! A read-only check over the lowered HIR.
//!
//! Equality lowers to a comparison of two *words*: a numeric compare, a pointer
//! identity on a handle, `__stringEquals` on a `string`, a payload-free enum's
//! tag — or a call of the type's own `equals`, which `binary::cmp` writes in
//! place of the comparison when the type has one (`@derive(Eq)` or by hand).
//! What reaches this check is a comparison that was not rewritten: a `struct`,
//! an enum with a payload or a class **without** `equals`, or a tuple, a
//! fixed-size `T[N]`, a SIMD vector, a function value. What "equal" means for a
//! field the author never put in the identity is a decision, not a derivation.
//!
//! `binary::cmp` accepts the pair (the types are compatible) but cannot ask
//! whether a *lowering* exists: a `User(id)` declared later in the file is still
//! a placeholder while an earlier body lowers, and asking there would refuse
//! `b == Button::Right` for an `enum` declared below its use. So it is asked
//! here, once the type table is complete, as for `extern_layout` and
//! `type_circuit`.
//!
//! Entry: the type table is final and every `CmpBinary` carries resolved
//! operand types.
//!
//! Exit: unchanged program; one E0761 per refused comparison. An
//! aggregate reaching codegen's scalar core is then an internal breach.
//!
//! Still accepted: `x == null` over a `T | null` aggregate, a present-flag test
//! `cmp::nullable` answers without the payload, and a function value tested
//! against the `null` literal, which types as the function itself.
//!
//! Ordering needs no arm: `binary::cmp` refuses every non-numeric operand at
//! lowering.

use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::pretty;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Walk every user function and refuse each aggregate equality.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        // A stdlib generic body carried into the program compares its element
        // type parameter; the instance names the user's type but the author of
        // the comparison is the library, not the program being checked.
        if f.carried_body {
            return;
        }
        let mut visitor = AggregateEquality { program, errors };
        walk_hir_block(&mut visitor, &f.body);
    });
}

struct AggregateEquality<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for AggregateEquality<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::CmpBinary(cb) = &expr.kind {
            let tests_null = matches!(cb.lhs.kind, HirExprKind::NullLiteral)
                || matches!(cb.rhs.kind, HirExprKind::NullLiteral);
            if matches!(cb.op, CmpOp::Eq | CmpOp::NotEq) && !tests_null && !cb.compares_addresses()
            {
                self.check_operands(&cb.lhs.ty, &cb.rhs.ty, expr.span);
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl AggregateEquality<'_> {
    /// Refuse the pair when either side is an aggregate and neither is the
    /// bare `null` literal.
    fn check_operands(&mut self, lhs: &HirType, rhs: &HirType, span: axle_diagnostics::Span) {
        if is_bare_null(lhs) || is_bare_null(rhs) {
            return;
        }
        // The left operand names the type; both are aggregates in practice.
        let offender = [lhs, rhs].into_iter().find(|ty| self.is_aggregate(ty));
        if let Some(ty) = offender {
            let pretty = pretty::pretty_type(&self.program.types, ty);
            self.errors
                .push(SemanticError::equality_on_aggregate(&pretty, span));
        }
    }

    /// `true` when a value of `ty` is an aggregate the comparison core cannot
    /// take.
    ///
    /// Exhaustive over [`HirType`]: a new variant must be answered here before it
    /// can be compared. The `false` arms are grouped by *why* (a word, an address,
    /// a shape lowering already refuses).
    fn is_aggregate(&self, ty: &HirType) -> bool {
        match ty {
            // A struct, an enum with a payload and a class are compared by their
            // declared `equals`; a comparison that reaches this check was not
            // rewritten into that call, so no `equals` exists. Traits, aliases and
            // payload-free enums are not asked.
            HirType::User(_) | HirType::HeapOwned(_) => self.program.needs_declared_equality(ty),

            // Inline storage versus a pointer to a buffer.
            HirType::Array {
                size: ArraySize::Static(_),
                ..
            } => true,

            // A function value is a code address paired with its captured
            // environment: two lambdas of one body differ by environment, and
            // no comparison lowering reads the pair.
            HirType::Tuple(_) | HirType::Vec { .. } | HirType::Function(_) => true,

            // Comparable exactly when its payload is (`cmp::nullable` folds in the
            // present flag); the bare `null` literal never reaches here.
            HirType::Nullable(inner) => self.is_aggregate(inner),

            // Words: compared numerically.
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

            // Addresses: compared by identity, or by content for a `string`.
            | HirType::String
            | HirType::Array {
                size: ArraySize::Dynamic,
                ..
            }
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::ArenaRef(..)

            // An applied trait object is an address like the bare one.
            | HirType::TraitObject { .. }

            // Already refused or never compared: `Unit` is an errored operand,
            // `Range` / `Future` are not `==`-able, `TypeParam` is gone, `Error` reported.
            | HirType::Unit
            | HirType::Range(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
}

/// The bare `null` literal, `Nullable<Unit>`; against a nullable aggregate it is
/// a present-flag test and lowers.
fn is_bare_null(ty: &HirType) -> bool {
    matches!(ty, HirType::Nullable(inner) if matches!(**inner, HirType::Unit))
}

#[cfg(test)]
mod tests {
    use crate::error::{ErrorCode, SemanticError};
    use crate::tests::analyze_code_recovering;

    /// Every diagnostic `source` draws. The fixture must lex and parse, so an
    /// accepted program is never an empty list born of a broken fixture.
    fn refusals(source: &str) -> Vec<SemanticError> {
        analyze_code_recovering(source).1
    }

    fn count(errors: &[SemanticError], code: ErrorCode) -> usize {
        errors.iter().filter(|e| e.code == code).count()
    }

    /// Byte offset of the first `needle` in `source`, in the form a span reports.
    fn offset(source: &str, needle: &str) -> u32 {
        source
            .find(needle)
            .expect("the fixture contains the needle") as u32
    }

    #[test]
    fn test_aggregate_equality_struct_eq_refused_once_at_the_comparison() {
        let source = r#"struct Point { pub x : i32; pub y : i32; }
fn main() : i32 {
    let a = Point { x: 1, y: 2 };
    let b = Point { x: 1, y: 2 };
    if (a == b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0761);
        assert_eq!(errors[0].span.start(), offset(source, "a == b"));
    }

    #[test]
    fn test_aggregate_equality_struct_not_eq_refused_once() {
        let source = r#"struct Point { pub x : i32; pub y : i32; }
fn main() : i32 {
    let a = Point { x: 1, y: 2 };
    let b = Point { x: 1, y: 2 };
    if (a != b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0761);
    }

    #[test]
    fn test_aggregate_equality_tuple_eq_refused_once() {
        let source = r#"fn main() : i32 {
    let a = (1, 2);
    let b = (1, 2);
    if (a == b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0761);
    }

    /// A fixed-size array is inline storage, so it is an aggregate even
    /// though its element is a word.
    #[test]
    fn test_aggregate_equality_static_array_eq_refused_once() {
        let source = r#"fn main() : i32 {
    let a : i32[3] = i32[3](1);
    let b : i32[3] = i32[3](1);
    if (a == b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0761), 1, "{errors:?}");
    }

    /// `x == null` is a present-flag test on a nullable aggregate; the payload
    /// is never compared, so the aggregate rule must stay silent.
    #[test]
    fn test_aggregate_equality_nullable_struct_against_null_is_accepted() {
        let source = r#"struct Point { pub x : i32; pub y : i32; }
fn main() : i32 {
    let here : Point | null = Point { x: 3, y: 4 };
    let gone : Point | null = null;
    if (here == null) { return 1; }
    if (gone != null) { return 2; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0761), 0, "{errors:?}");
    }

    /// A dynamic array is the pointer to its buffer and compares by identity,
    /// so it is a word for this rule.
    #[test]
    fn test_aggregate_equality_dynamic_array_identity_is_accepted() {
        let source = r#"fn main() : i32 {
    let a : i32[] = new i32[2];
    let b : i32[] = new i32[2];
    if (a == b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0761), 0, "{errors:?}");
    }

    /// A tag-only enum is its tag: an address-free word the comparison core takes.
    #[test]
    fn test_aggregate_equality_enum_tag_eq_is_accepted() {
        let source = r#"enum Color { Red, Green }
fn main() : i32 {
    let a : Color = Color::Red;
    let b : Color = Color::Green;
    if (a == b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0761), 0, "{errors:?}");
    }

    /// A struct that derives `Eq` is compared through its `equals`, so the
    /// comparison is no aggregate compare left for this check to refuse.
    #[test]
    fn test_aggregate_equality_derived_struct_is_accepted() {
        let source = r#"@derive(Eq)
struct Point { pub x : i32; pub y : i32; }
fn main() : i32 {
    let a = Point { x: 1, y: 2 };
    let b = Point { x: 1, y: 2 };
    if (a == b) { return 0; }
    return 1;
}
"#;
        let errors = refusals(source);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// An enum with a payload and no `equals` was compared by tag alone, so
    /// `Circle(1) == Circle(2)` answered true; it is refused instead.
    #[test]
    fn test_aggregate_equality_payload_enum_without_eq_refused_once() {
        let source = r#"enum Shape { Circle(i32), Dot }
fn main() : i32 {
    let a : Shape = Shape::Circle(1);
    let b : Shape = Shape::Circle(2);
    if (a == b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0761), 1, "{errors:?}");
    }

    #[test]
    fn test_aggregate_equality_derived_payload_enum_is_accepted() {
        let source = r#"@derive(Eq)
enum Shape { Circle(i32), Dot }
fn main() : i32 {
    let a : Shape = Shape::Circle(1);
    let b : Shape = Shape::Circle(2);
    if (a != b) { return 0; }
    return 1;
}
"#;
        let errors = refusals(source);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// Two objects of a class without `equals` have no content equality: `==`
    /// is refused and `===` is the spelling for identity.
    #[test]
    fn test_aggregate_equality_class_without_eq_refused_and_identity_accepted() {
        let refused = r#"class Tag { n : i32; constructor(v : i32) { self.n = v; } }
fn main() : i32 {
    let a : Tag = new Tag(1);
    let b : Tag = new Tag(1);
    if (a == b) { return 1; }
    return 0;
}
"#;
        assert_eq!(count(&refusals(refused), ErrorCode::E0761), 1);
        let identity = refused.replace("a == b", "a === b");
        let errors = refusals(&identity);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// A class that derives `Eq` is compared by `equals`.
    #[test]
    fn test_aggregate_equality_derived_class_is_accepted() {
        let source = r#"@derive(Eq)
class Tag { n : i32; constructor(v : i32) { self.n = v; } }
fn main() : i32 {
    let a : Tag = new Tag(1);
    let b : Tag = new Tag(1);
    if (a == b) { return 0; }
    return 1;
}
"#;
        let errors = refusals(source);
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The `while` condition is walked at the loop's own position, so an
    /// aggregate comparison there is refused as it is in a plain `if`.
    #[test]
    fn test_aggregate_equality_in_while_condition_refused_once() {
        let source = r#"struct Point { pub x : i32; pub y : i32; }
fn main() : i32 {
    let a = Point { x: 1, y: 2 };
    let b = Point { x: 1, y: 2 };
    while (a == b) { return 1; }
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0761), 1, "{errors:?}");
        assert_eq!(errors[0].span.start(), offset(source, "a == b"));
    }
}
