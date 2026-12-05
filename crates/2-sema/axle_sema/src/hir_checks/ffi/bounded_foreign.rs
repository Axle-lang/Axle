//! A bounded integer on a function a foreign caller reaches — **E0822**.
//!
//! Pipeline role: a blocking check over the finished function table. Entry: a
//! `HirProgram` whose natives (`extern` declarations) and exports
//! (`extern "C"` definitions) carry their declared parameter and result types.
//! Exit: one E0822 per bounded parameter or result, spanning the function; the
//! program is otherwise untouched.
//!
//! Why: an Axle call into a bounded parameter is proven at the call
//! (`E0820`), but a caller outside Axle is not, so the guarantee the window states
//! would be one nobody holds. The result of an import is the same hole in the
//! other direction: the foreign body stores into nothing the compiler checks.

use axle_hir::HirProgram;

use crate::error::SemanticError;
use axle_hir::pretty::pretty_type;

/// Refuse every bounded parameter or result on an `extern` declaration or an
/// `extern "C"` export.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in program
        .functions
        .iter()
        .filter(|f| f.is_native || f.c_export)
    {
        let result = std::iter::once(&f.return_type);
        let slots = f.params.iter().map(|p| &p.ty).chain(result);
        for ty in slots.filter(|ty| ty.declared_window().is_some()) {
            let rendered = pretty_type(&program.types, ty);
            errors.push(SemanticError::bounded_across_the_foreign_boundary(
                &rendered, f.span,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    #[test]
    fn test_check_export_with_a_bounded_parameter_is_refused() {
        let source = "extern \"C\" fn show(c : i32<0..28>) : i32 { return c; }\n\
                      fn main() : i32 { return 0; }\n";
        assert!(refusals(source).contains(&ErrorCode::E0822));
    }

    #[test]
    fn test_check_import_with_a_bounded_parameter_is_refused() {
        let source = "extern \"C\" fn show(c : i32<0..28>) : i32;\n\
                      fn main() : i32 { return 0; }\n";
        assert!(refusals(source).contains(&ErrorCode::E0822));
    }

    #[test]
    fn test_check_export_with_a_plain_parameter_is_accepted() {
        let source = "extern \"C\" fn show(c : i32) : i32 { return c; }\n\
                      fn main() : i32 { return 0; }\n";
        assert!(accepts(source), "{:?}", refusals(source));
    }
}
