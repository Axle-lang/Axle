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

use axle_ast::Mutability;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirProgram, LocalId};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

impl LowerCtx {
    /// Refuse a write at `at` that changes the value `place` names, when a
    /// `let` keeps that value or a `var` holds it as a silent copy.
    pub(crate) fn refuse_write_into_a_held_value(&mut self, place: &HirExpr, at: Span) {
        let Some(local) = value_held_by(&self.program, place) else {
            return;
        };
        let Some(binding) = self.fn_ctx.scope.binding_of_local(local) else {
            return;
        };
        let refusal = match (&binding.mutability, binding.copied_from_place) {
            (Mutability::Immutable, _) => SemanticError::let_value_written(&binding.name, at),
            (Mutability::Mutable, Some(from)) => {
                SemanticError::write_into_a_silent_copy(&binding.name, at)
                    .with_label(from, "copied here, without `copy`")
            }
            (Mutability::Mutable, None) => return,
        };
        self.err(refusal);
    }
}

/// The local whose value a write into `place` changes: `place` is a value
/// (a struct, a tuple, a `T[N]`) reached from a local through fields and
/// elements of values only. A step through an object or a `T[]` is a handle,
/// and what it designates is not the binding's value.
#[allow(clippy::wildcard_enum_match_arm)]
fn value_held_by(program: &HirProgram, place: &HirExpr) -> Option<LocalId> {
    let place = match &place.kind {
        HirExprKind::AddrOf(inner) => inner,
        HirExprKind::Cast(cast) => &cast.expr,
        _ => place,
    };
    if !program.is_aggregate_value(&place.ty) {
        return None;
    }
    match &place.kind {
        HirExprKind::Local(id) => Some(*id),
        HirExprKind::Field(field) => value_held_by(program, &field.receiver),
        HirExprKind::Index(index) => value_held_by(program, &index.receiver),
        // A temporary, a parameter, `self`, a global: no local keeps it, and
        // the parameter and receiver rules (E0283) answer for those.
        _ => None,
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
