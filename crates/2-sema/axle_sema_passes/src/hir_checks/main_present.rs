//! E0001 — program contains no top-level `main` function.
//!
//! The CLI compiles every `.axle` source as an executable. Without a top-level
//! `fn main(): i32` (or `void`), the linker fails late with an undefined-symbol
//! error that gives users no line / hint.
//!
//! Surface the missing entry point at sema time instead, with a span anchored
//! at the start of the source so the diagnostic renderer still highlights
//! *something* even when the program is otherwise empty.
//!
//! A `main` that is declared with another shape — parameters, or a result
//! other than `i32` / `void` — is the likelier mistake, and is reported at
//! its own declaration with the shape it has, rather than as a missing one.

use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::pretty;
use axle_hir::program::{HirFunction, HirProgram};

use crate::error::{program_start_span, SemanticError};

/// `true` when `f` is a free, non-native function named `main` — a candidate
/// for the entry point, whatever its shape.
fn is_main_candidate(f: &HirFunction) -> bool {
    matches!(f.kind, HirFunctionKind::Free) && !f.is_native && f.is_program_entry()
}

/// Returns `true` when `f` is a free function named `main` with
/// the executable-entry shape (no parameters, returns `i32` or
/// `void`/`Unit`).
fn is_main_entry(f: &HirFunction) -> bool {
    is_main_candidate(f)
        && f.params.is_empty()
        && matches!(f.return_type, HirType::I32 | HirType::Unit)
}

/// Emit `E0001` when the program declares no executable entry
/// point. Anchored at the file-start span (byte offset 0..0) so
/// the renderer always has something to point at — even on an
/// empty source — without reaching for a synthetic span.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    if program.functions.iter().any(is_main_entry) {
        return;
    }
    let misshapen: Vec<&HirFunction> = program
        .functions
        .iter()
        .filter(|f| is_main_candidate(f))
        .collect();
    if misshapen.is_empty() {
        errors.push(SemanticError::no_main_function(program_start_span()));
        return;
    }
    for f in misshapen {
        let params = f
            .params
            .iter()
            .map(|p| pretty::pretty_type(&program.types, &p.ty))
            .collect::<Vec<_>>()
            .join(", ");
        let ret = pretty::pretty_type(&program.types, &f.return_type);
        errors.push(SemanticError::main_wrong_signature(&params, &ret, f.span));
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::FunctionId;
    use axle_hir_core::ty::HirType;

    use axle_hir::program::{HirFunction, HirParameter};
    use axle_hir::stmt::HirBlock;

    use super::*;
    use crate::error::ErrorCode;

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
        assert!(errors[0].message.contains("no `main` function defined"));
    }

    /// A program whose only `main` takes parameters has no entry, and the
    /// diagnostic says what the declared `main` looks like rather than that
    /// none exists.
    #[test]
    fn test_main_present_main_with_params_reports_its_shape() {
        let mut program = HirProgram::new();
        program.push_function(main_fn(HirType::I32, vec![param(HirType::String)]));
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0001);
        assert!(
            errors[0].message.contains("fn main(string) : i32"),
            "{}",
            errors[0].message
        );
        assert!(!errors[0].message.contains("no `main` function defined"));
    }

    /// A `main` returning `bool` is reported with its own shape, not as a missing
    /// entry point, the same way a `main` with parameters is.
    #[test]
    fn test_main_present_main_returning_bool_reports_its_shape() {
        let mut program = HirProgram::new();
        program.push_function(main_fn(HirType::Bool, vec![]));
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0001);
        assert!(
            errors[0].message.contains("fn main() : bool"),
            "{}",
            errors[0].message
        );
    }

    /// A native declaration named `main` is not the program's entry, so a program
    /// with only such a declaration has no entry point.
    #[test]
    fn test_main_present_native_main_is_not_an_entry_point() {
        let mut native = main_fn(HirType::I32, vec![]);
        native.is_native = true;
        let mut program = HirProgram::new();
        program.push_function(native);
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].message.contains("no `main` function defined"),
            "{}",
            errors[0].message
        );
    }

    /// Every misshapen `main` is reported, so a second declaration is not hidden
    /// behind the first one.
    #[test]
    fn test_main_present_every_misshapen_main_is_reported() {
        let mut program = HirProgram::new();
        program.push_function(main_fn(HirType::I32, vec![param(HirType::I32)]));
        program.push_function(main_fn(HirType::I32, vec![param(HirType::String)]));
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors.iter().all(|e| e.code == ErrorCode::E0001));
    }

    /// A well-shaped `main` beside a misshapen one is the entry point, so the
    /// check stays silent.
    #[test]
    fn test_main_present_valid_main_beside_a_misshapen_one_is_silent() {
        let mut program = HirProgram::new();
        program.push_function(main_fn(HirType::I32, vec![param(HirType::I32)]));
        program.push_function(main_fn(HirType::I32, vec![]));
        let mut errors = Vec::new();
        check(&program, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }
}
