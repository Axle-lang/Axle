//! [`TypeAliasDecl`] → [`HirTypeDef::Alias`] lowering.

use axle_diagnostics::Span;

use axle_ast::declaration::TypeAliasDecl;
use axle_hir::program::HirTypeDef;

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_slot_type;

pub(in crate::hir_builder) fn alias_def(
    ctx: &mut LowerCtx,
    decl: &TypeAliasDecl,
    span: Span,
) -> HirTypeDef {
    HirTypeDef::Alias {
        name: decl.name.clone(),
        target: resolve_slot_type(ctx, &decl.target, span),
        span,
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    #[test]
    fn test_type_alias_to_an_undeclared_type_is_e0014() {
        let (_program, errors) =
            analyze_code_recovering("type Word = Inconnu; fn main() : void {}");
        assert!(
            errors.iter().any(|e| e.code == ErrorCode::E0014),
            "{errors:?}"
        );
    }

    #[test]
    fn test_type_alias_to_a_scalar_is_a_distinct_type_not_a_synonym() {
        let (_program, errors) =
            analyze_code_recovering("type Word = i32; fn main() : void { let w : Word = 7; }");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0001);
    }
}
