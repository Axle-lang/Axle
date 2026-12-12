//! **E0775** — a `print` / `println` argument whose type has no rendering.
//!
//! Each argument of a rendering builtin reaches the typed `axle_printf_*`
//! family, which knows the scalar and pointer shapes and nothing else. Without
//! this rule a value-type `struct`, an `enum`, a tuple or a fixed-size array is
//! accepted and stops codegen with an internal error naming a `HirType` — a
//! message no author can act on, on a program sema accepted.
//!
//! A **check**, not a rule at the call: an argument's type is settled by the
//! end of lowering, and refusing one *during* lowering would abort the pass
//! before the checks that report the real fault run — a `for … of` over an
//! integer left its binding untyped, and the print of that binding reported
//! itself instead of the loop head.
//!
//! `HirType::print_rendering` carries the set: this check refuses its `None`,
//! and codegen transcribes the `PrintRendering` it returns.

use axle_hir_core::tables::builtins;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::pretty;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::error::SemanticError;
use crate::hir_checks::harness;

/// Walk every user function and refuse each argument of a rendering builtin
/// whose type has no rendering.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        let mut visitor = PrintArgs { program, errors };
        walk_hir_block(&mut visitor, &f.body);
    });
}

struct PrintArgs<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for PrintArgs<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::Builtin(id) = call.target {
                if builtins::is_print_family(id) {
                    self.refuse_unrenderable(&call.args);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

impl PrintArgs<'_> {
    /// Report every argument of `call` whose type has no rendering.
    fn refuse_unrenderable(&mut self, args: &[HirExpr]) {
        for arg in args {
            if arg.ty.print_rendering().is_none() {
                let found = pretty::pretty_type(&self.program.types, &arg.ty);
                self.errors
                    .push(SemanticError::print_unrenderable_type(&found, arg.span));
            }
        }
    }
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

    #[test]
    fn test_print_args_struct_value_refused_once_at_the_argument() {
        let source = r#"struct P { pub x : i32; }
fn main() : i32 {
    let p = P { x: 1 };
    println(p);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0775);
        let argument = source.find("p);").expect("the fixture prints p") as u32;
        assert_eq!(errors[0].span.start(), argument);
    }

    #[test]
    fn test_print_args_enum_value_refused_once() {
        let source = r#"enum Color { Red, Green }
fn main() : i32 {
    println(Color::Red);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 1, "{errors:?}");
    }

    #[test]
    fn test_print_args_tuple_refused_once() {
        let source = r#"fn main() : i32 {
    let t = (1, 2);
    println(t);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 1, "{errors:?}");
    }

    /// A `T | null` renders exactly when `T` does: the present flag adds no
    /// text form for the payload.
    #[test]
    fn test_print_args_nullable_struct_refused_once() {
        let source = r#"struct P { pub x : i32; }
fn main() : i32 {
    let p : P | null = P { x: 1 };
    println(p);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 1, "{errors:?}");
    }

    /// Printing a field of a struct prints the field's scalar type, so the
    /// aggregate parent is not what the rule looks at.
    #[test]
    fn test_print_args_struct_field_read_is_accepted() {
        let source = r#"struct P { pub x : i32; }
fn main() : i32 {
    let p = P { x: 1 };
    println(p.x);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 0, "{errors:?}");
    }

    /// A class instance is a pointer, which the printf family renders as an
    /// address.
    #[test]
    fn test_print_args_class_instance_is_accepted() {
        let source = r#"class Cell {
    pub(file) n : i32;
    constructor(v : i32) { self.n = v; }
}
fn main() : i32 {
    let c = new Cell(3);
    println(c);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 0, "{errors:?}");
    }

    #[test]
    fn test_print_args_string_and_bool_are_accepted() {
        let source = r#"fn main() : i32 {
    println("hi");
    println(true);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 0, "{errors:?}");
    }

    /// A dynamic array is a pointer to a buffer, but the rendering set has
    /// no entry for an array of any size.
    #[test]
    fn test_print_args_dynamic_array_refused_once() {
        let source = r#"fn main() : i32 {
    let a : i32[] = new i32[2];
    println(a);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 1, "{errors:?}");
    }

    #[test]
    fn test_print_args_static_array_refused_once() {
        let source = r#"fn main() : i32 {
    let a : i32[3] = i32[3](1);
    println(a);
    return 0;
}
"#;
        let errors = refusals(source);
        assert_eq!(count(&errors, ErrorCode::E0775), 1, "{errors:?}");
    }
}
