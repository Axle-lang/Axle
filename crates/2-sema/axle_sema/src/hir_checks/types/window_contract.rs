//! A bounded integer is a contract the compiler proves — **E0820**.
//!
//! Pipeline role: a blocking check, run right after the window proof
//! (`hir_analyses::range::window`) has withdrawn every store check the interval
//! interpreter shows to hold. Entry: the lowered HIR, where each store of a value
//! into a bounded slot that lowering could not prove is a checked narrowing into
//! the bounded type ([`axle_hir::HirCastExpr::window_check`]). Exit: one E0820 per
//! store left, spanning the stored value; the program is otherwise untouched.
//!
//! Two sibling refusals keep the contract closed: **E0821** refuses an `as` cast
//! into a bounded type, which would skip the proof every store owes, and **E0822**
//! refuses a bounded integer on an `extern` boundary, where a foreign caller is
//! not held to the window.
//!
//! Why a refusal and not a run-time check: a function taking `v : i32<0..28>` is
//! guaranteed to receive `0` through `27`, so a store that is not proven cannot
//! be allowed to compile and trap later. The proof runs in every configuration —
//! at `-O0`, under `axle check`, in the editor — because it reads nothing an
//! optional pass produces, which is also what keeps a program accepted at one
//! optimisation level accepted at every other.

use axle_hir::HirProgram;

use crate::error::SemanticError;
use axle_hir::pretty::pretty_type;

/// Refuse every store into a bounded slot the window proof left unproven.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in program
        .functions
        .iter()
        .filter(|f| f.is_window_judged_body())
    {
        for site in f.window_checks() {
            let slot = pretty_type(&program.types, &site.slot);
            errors.push(SemanticError::value_not_proven_inside_window(
                &slot, site.span,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    /// A guard fixture: the body `stores` runs with `x` unknown, so the verdict is
    /// the guard's alone.
    fn with_body(body: &str) -> String {
        format!("fn probe(x : i32) : i32 {{\n{body}\n}}\nfn main() : i32 {{ return probe(3); }}\n")
    }

    #[test]
    fn test_check_unknown_value_into_a_bounded_local_is_refused() {
        let source = with_body("let a : i32<0..28> = x;\nreturn a;");
        assert_eq!(refusals(&source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_conjunction_guard_proves_the_store() {
        let source =
            with_body("if (x >= 0 && x < 28) {\nlet a : i32<0..28> = x;\nreturn a;\n}\nreturn 0;");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_check_early_return_guard_proves_the_store() {
        let source =
            with_body("if (x < 0 || x >= 28) {\nreturn 0;\n}\nlet a : i32<0..28> = x;\nreturn a;");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_check_half_guard_does_not_prove_the_store() {
        let source = with_body("if (x >= 0) {\nlet a : i32<0..28> = x;\nreturn a;\n}\nreturn 0;");
        assert_eq!(refusals(&source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_remainder_of_a_guarded_non_negative_value_is_proven() {
        let source =
            with_body("if (x >= 0) {\nlet a : i32<0..28> = x % 28;\nreturn a;\n}\nreturn 0;");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_check_remainder_of_an_unknown_value_is_refused() {
        let source = with_body("let a : i32<0..28> = x % 28;\nreturn a;");
        assert_eq!(refusals(&source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_value_read_from_another_bounded_slot_is_proven() {
        let source = "fn probe(day : i32<0..7>) : i32 {\n\
                      let wide : i32<0..28> = day;\n\
                      return wide;\n}\n\
                      fn main() : i32 { return probe(3); }\n";
        assert!(accepts(source), "{:?}", refusals(source));
    }

    #[test]
    fn test_check_value_read_from_a_bounded_field_is_proven() {
        let source = "struct Cell { v : i32<0..4>; }\n\
                      fn probe(c : Cell) : i32 {\n\
                      var a : i32<0..4> = c.v;\n\
                      return a;\n}\n\
                      fn main() : i32 { return probe(Cell { v: 2 }); }\n";
        assert!(accepts(source), "{:?}", refusals(source));
    }

    #[test]
    fn test_check_value_read_from_a_wider_bounded_field_is_refused() {
        let source = "struct Cell { v : i32<0..8>; }\n\
                      fn probe(c : Cell) : i32 {\n\
                      var a : i32<0..4> = c.v;\n\
                      return a;\n}\n\
                      fn main() : i32 { return probe(Cell { v: 2 }); }\n";
        assert_eq!(refusals(source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_value_read_from_a_plain_field_is_refused() {
        let source = "struct Cell { v : i32; }\n\
                      fn probe(c : Cell) : i32 {\n\
                      var a : i32<0..4> = c.v;\n\
                      return a;\n}\n\
                      fn main() : i32 { return probe(Cell { v: 2 }); }\n";
        assert_eq!(refusals(source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_unknown_argument_into_a_bounded_parameter_is_refused() {
        let source = "fn take(c : i32<0..28>) : i32 { return c; }\n\
                      fn probe(x : i32) : i32 { return take(x); }\n\
                      fn main() : i32 { return probe(3); }\n";
        assert_eq!(refusals(source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_bounded_parameter_passed_on_to_another_is_proven() {
        let source = "fn take(c : i32<0..28>) : i32 { return c; }\n\
                      fn pass(c : i32<0..28>) : i32 { return take(c); }\n\
                      fn main() : i32 { return pass(3); }\n";
        assert!(accepts(source), "{:?}", refusals(source));
    }

    #[test]
    fn test_check_unknown_return_value_into_a_bounded_result_is_refused() {
        let source = "fn pick(x : i32) : i32<0..28> { return x; }\n\
                      fn main() : i32 { return pick(3); }\n";
        assert_eq!(refusals(source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_widened_tail_of_another_integer_type_into_a_bounded_result_is_refused() {
        let source = "fn pick(x : u8) : i32<0..28> { x; }\n\
                      fn main() : i32 { return pick(3); }\n";
        assert_eq!(refusals(source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_widened_return_of_another_integer_type_into_a_bounded_result_is_refused() {
        let source = "fn pick(x : u8) : i32<0..28> { return x; }\n\
                      fn main() : i32 { return pick(3); }\n";
        assert_eq!(refusals(source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_ternary_guard_proves_the_store() {
        let source = with_body("let a : i32<0..28> = (x >= 0 && x < 28) ? x : 0;\nreturn a;");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_check_result_of_a_function_declaring_a_window_is_proven() {
        let source = "fn next(c : i32<0..28>) : i32<0..28> { return c; }\n\
                      fn probe(c : i32<0..28>) : i32 {\n\
                      let d : i32<0..28> = next(c);\n\
                      return d;\n}\n\
                      fn main() : i32 { return probe(3); }\n";
        assert!(accepts(source), "{:?}", refusals(source));
    }

    #[test]
    fn test_check_value_through_a_function_value_is_held_to_the_window() {
        let source = "fn take(c : i32<0..28>) : i32 { return c; }\n\
                      fn probe(x : i32) : i32 {\n\
                      let g = take;\n\
                      return g(x);\n}\n\
                      fn main() : i32 { return probe(3); }\n";
        assert_eq!(refusals(source), vec![ErrorCode::E0820]);
    }

    #[test]
    fn test_check_cast_into_a_bounded_type_is_refused() {
        let source = with_body("let a : i32 = x as i32<0..28>;\nreturn a;");
        assert_eq!(refusals(&source), vec![ErrorCode::E0821]);
    }

    #[test]
    fn test_check_clamped_value_is_proven() {
        let source = with_body("let a : i32<0..28> = x.min(27).max(0);\nreturn a;");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_check_clamped_value_in_the_other_order_is_proven() {
        let source = with_body("let a : i32<0..28> = x.max(0).min(27);\nreturn a;");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_check_clamp_that_reaches_the_window_end_is_refused() {
        let source = with_body("let a : i32<0..28> = x.min(28).max(0);\nreturn a;");
        assert_eq!(refusals(&source), vec![ErrorCode::E0820]);
    }
}
