//! Per-function "effective return type" analysis.
//!
//! Iterates the program, applying
//! [`axle_hir::program::HirFunction::promote_main_signature`] to every
//! function. The promotion rule itself lives on the HIR type so
//! codegen-side test fixtures can reach it without depending on
//! sema — "codegen reads, sema decides".

use axle_hir::program::HirProgram;

/// Run the main-signature promotion over every function in
/// `program`, writing the result to each
/// [`axle_hir::program::HirFunction::effective_return_type`].
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        f.promote_main_signature();
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::FunctionId;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn func(name: &str, ret: HirType, id: u32) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: name.into(),
            kind: HirFunctionKind::Free,
            return_type: ret,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// The pass stamps every function: a `void main` promotes to `i32`
    /// (the C entry-point ABI) while a plain function keeps its declared
    /// return type. Verifies `run` drives the promotion across the whole
    /// program, not just one function.
    #[test]
    fn test_main_signature_run_stamps_every_function() {
        let mut p = HirProgram::new();
        p.push_function(func(fn_name::MAIN, HirType::Unit, 0));
        p.push_function(func("helper", HirType::F64, 1));
        run(&mut p);
        assert_eq!(p.functions[0].effective_return_type, HirType::I32);
        assert_eq!(p.functions[1].effective_return_type, HirType::F64);
    }

    /// A non-void `main` keeps its declared return type — only `void`
    /// `main` is promoted, so a `fn main() : i32` is left untouched.
    #[test]
    fn test_main_signature_run_non_void_main_untouched() {
        let mut p = HirProgram::new();
        p.push_function(func(fn_name::MAIN, HirType::I32, 0));
        run(&mut p);
        assert_eq!(p.functions[0].effective_return_type, HirType::I32);
    }
}
