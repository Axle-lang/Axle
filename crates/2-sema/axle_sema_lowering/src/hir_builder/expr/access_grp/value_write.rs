//! A write that changes a value a local holds: `p.x = …`, `a[0] = …` on a
//! `T[N]`, a `mut self` method called on it, a `mut p` grant.
//!
//! A struct, a tuple or a `T[N]` is a value: its name is the value, so writing
//! it in part changes the binding, where writing through an object or a `T[]`
//! leaves the handle as it was. Two bindings make such a write a mistake the
//! language refuses:
//!
//! | The value is held by | The write | Diagnostic |
//! |---|---|---|
//! | a `let` | changes what the `let` keeps whole | E0004 (`let_value_written`) |
//! | a `var` read out of a place without `copy` (`var it = items[i];`) | changes a copy the author may take for the place | E0799 (`write_into_a_silent_copy`) |
//!
//! Replacing the whole value (`it = other`) is neither: it changes the name, as
//! with a number, and nobody reads it as a write to the place.
//!
//! Entry: the written place, as lowered. Exit: at most one refusal, as data.

use axle_diagnostics::Span;

use axle_ast::declaration::Mutability;
use axle_hir::expr::HirExpr;

use crate::error::msg::ownership::copy_label;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

impl LowerCtx {
    /// Refuse a write at `at` that changes the value `place` names, when a
    /// `let` keeps that value or a `var` holds it as a silent copy.
    pub(crate) fn refuse_write_into_a_held_value(&mut self, place: &HirExpr, at: Span) {
        let Some(local) = self.program.local_holding_the_value(place) else {
            return;
        };
        let Some(binding) = self.fn_ctx.scope.binding_of_local(local) else {
            return;
        };
        let refusal = match (&binding.mutability, binding.copied_from_place) {
            (Mutability::Immutable, _) => SemanticError::let_value_written(&binding.name, at),
            (Mutability::Mutable, Some(from)) => {
                SemanticError::write_into_a_silent_copy(&binding.name, at)
                    .with_label(from, copy_label::COPIED_WITHOUT_COPY)
            }
            (Mutability::Mutable, None) => return,
        };
        self.err(refusal);
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code;

    const POINT: &str = "struct P { pub x : i32; pub y : i32;
    pub fn bump(mut self) : void { self.x = self.x + 1; }
    pub fn len(self) : i32 { return self.x; }
}
class Box { pub at : P; constructor() { self.at = P { x: 0, y: 0 }; } }
";

    fn codes_of(body: &str) -> Vec<ErrorCode> {
        let source = format!("{POINT}fn main() : i32 {{ {body} }}");
        analyze_code(&source)
            .err()
            .unwrap_or_default()
            .iter()
            .map(|e| e.code)
            .collect()
    }

    #[test]
    fn test_value_write_field_of_a_let_struct_is_e0004() {
        assert_eq!(
            codes_of("let p = P { x: 1, y: 2 }; p.x = 9; return p.x;"),
            vec![ErrorCode::E0004]
        );
    }

    #[test]
    fn test_value_write_mut_self_call_on_a_let_struct_is_e0004() {
        assert_eq!(
            codes_of("let p = P { x: 1, y: 2 }; p.bump(); return p.x;"),
            vec![ErrorCode::E0004]
        );
    }

    #[test]
    fn test_value_write_reading_method_on_a_let_struct_is_accepted() {
        assert_eq!(
            codes_of("let p = P { x: 1, y: 2 }; return p.len();"),
            Vec::new()
        );
    }

    #[test]
    fn test_value_write_field_of_a_var_struct_is_accepted() {
        assert_eq!(
            codes_of("var p = P { x: 1, y: 2 }; p.x = 9; p.bump(); return p.x;"),
            Vec::new()
        );
    }

    #[test]
    fn test_value_write_mut_self_on_a_struct_in_a_let_tuple_is_e0004() {
        assert_eq!(
            codes_of("let t = (P { x: 1, y: 2 }, 3); t.0.bump(); return t.0.x;"),
            vec![ErrorCode::E0004]
        );
    }

    #[test]
    fn test_value_write_through_a_let_object_is_accepted() {
        assert_eq!(
            codes_of("let b = new Box(); b.at.x = 3; b.at.bump(); return b.at.x;"),
            Vec::new()
        );
    }

    #[test]
    fn test_value_write_element_of_a_let_array_of_structs_is_accepted() {
        assert_eq!(
            codes_of("let ps : P[] = new P[2]; ps[0].x = 3; ps[1].bump(); return ps[0].x;"),
            Vec::new()
        );
    }

    #[test]
    fn test_value_write_into_a_var_copied_from_an_element_is_e0799() {
        assert_eq!(
            codes_of("let ps : P[] = new P[2]; var q = ps[0]; q.x = 9; return ps[0].x;"),
            vec![ErrorCode::E0799]
        );
    }

    #[test]
    fn test_value_write_mut_self_on_a_var_copied_from_a_field_is_e0799() {
        assert_eq!(
            codes_of("let b = new Box(); var q = b.at; q.bump(); return b.at.x;"),
            vec![ErrorCode::E0799]
        );
    }

    #[test]
    fn test_value_write_into_a_var_written_copy_is_accepted() {
        assert_eq!(
            codes_of("let ps : P[] = new P[2]; var q = copy ps[0]; q.x = 9; return q.x;"),
            Vec::new()
        );
    }

    #[test]
    fn test_value_write_whole_replacement_of_a_var_copied_from_a_place_is_accepted() {
        assert_eq!(
            codes_of("let ps : P[] = new P[2]; var q = ps[0]; q = P { x: 4, y: 4 }; return q.x;"),
            Vec::new()
        );
    }
}
