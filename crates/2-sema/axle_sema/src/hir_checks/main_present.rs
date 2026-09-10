//! E0001 — program contains no top-level `main` function.
//!
//! The CLI compiles every `.axle` source as an executable today.
//! Without a top-level `fn main(): i32` (or `void`), the linker
//! fails late with an undefined-symbol error that gives users no
//! line / hint. Surface the missing entry point at sema time
//! instead, with a span anchored at the start of the source so
//! the diagnostic renderer still highlights *something* even when
//! the program is otherwise empty.

use axle_diagnostics::Span;
use axle_hir::{HirFunctionKind, HirProgram, HirType};

use crate::error::SemanticError;

/// Returns `true` when `f` is a free function named `main` with
/// the executable-entry shape (no parameters, returns `i32` or
/// `void`/`Unit`).
fn is_main_entry(f: &axle_hir::HirFunction) -> bool {
    if !matches!(f.kind, HirFunctionKind::Free) {
        return false;
    }
    if f.is_native || !f.is_program_entry() || !f.params.is_empty() {
        return false;
    }
    matches!(f.return_type, HirType::I32 | HirType::Unit)
}

/// Emit `E0001` when the program declares no executable entry
/// point. Anchored at the file-start span (byte offset 0..0) so
/// the renderer always has something to point at — even on an
/// empty source — without reaching for a synthetic span.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let has_main = program.functions.iter().any(is_main_entry);
    if !has_main {
        errors.push(SemanticError::no_main_function(Span::new(0, 0)));
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use axle_hir::HirBlock;

    use super::*;
    use axle_hir::{FunctionId, HirFunction, HirParameter, HirType};

    fn main_fn(return_type: HirType, params: Vec<HirParameter>) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "main".into(),
            params,
            return_type,
            body: HirBlock::new(vec![], Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn param(ty: HirType) -> HirParameter {
        HirParameter {
            name: "p".into(),
            ty,
            ..Default::default()
        }
    }

    /// A free `fn main(): i32` with no params is the canonical entry.
    #[test]
    fn test_is_main_entry_canonical_i32_main_is_entry() {
        assert!(is_main_entry(&main_fn(HirType::I32, vec![])));
    }

    /// A free `fn main(): void` is equally a valid entry.
    #[test]
    fn test_is_main_entry_void_main_is_entry() {
        assert!(is_main_entry(&main_fn(HirType::Unit, vec![])));
    }

    /// `main` taking parameters is not the executable entry shape.
    #[test]
    fn test_is_main_entry_main_with_params_is_not_entry() {
        assert!(!is_main_entry(&main_fn(
            HirType::I32,
            vec![param(HirType::I32)]
        )));
    }

    /// `main` returning a non-`i32`/`void` type is not the entry shape.
    #[test]
    fn test_is_main_entry_main_wrong_return_is_not_entry() {
        assert!(!is_main_entry(&main_fn(HirType::String, vec![])));
    }

    /// A program declaring a valid `main` is silent.
    #[test]
    fn test_main_present_with_main_is_silent() {
        let mut program = HirProgram::new();
        program.push_function(main_fn(HirType::I32, vec![]));
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert!(errors.is_empty(), "valid main must pass, got {:?}", errors);
    }

    /// A program with no `main` fires the no-main E0001-class diagnostic.
    #[test]
    fn test_main_present_missing_main_reports_e0001() {
        let program = HirProgram::new();
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0001);
    }

    /// A program whose only `main` takes parameters is still treated as
    /// missing — the wrong-shape `main` doesn't satisfy the entry check.
    #[test]
    fn test_main_present_main_with_params_still_missing() {
        let mut program = HirProgram::new();
        program.push_function(main_fn(HirType::I32, vec![param(HirType::I32)]));
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, ErrorCode::E0001);
    }
}
