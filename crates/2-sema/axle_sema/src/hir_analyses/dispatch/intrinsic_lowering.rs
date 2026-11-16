//! Stamp the direct-`@llvm`-intrinsic lowering on faithful libm
//! `extern "C" fn` bindings.
//!
//! This read-only pass walks every function and, for each whose `link_symbol`
//! [`IntrinsicLowering::for_symbol`] recognises, stamps
//! [`HirFunction::intrinsic`] with the matching variant — the criterion for
//! which symbols qualify is that table's. Codegen's function-call lowerer reads
//! the field off the resolved callee and emits `@llvm.<op>.f64` instead of a
//! `call @<sym>` into libm, so codegen never inspects the symbol name itself.
//!
//! Entry/exit invariant: on exit every `HirFunction` whose `link_symbol`
//! is a whitelisted faithful symbol carries `intrinsic = Some(_)`;
//! every other function carries `intrinsic = None`. The pass is
//! idempotent and order-independent (it reads only `link_symbol`, a
//! source fact settled at HIR-build time).

use axle_hir::{HirProgram, IntrinsicLowering};

/// Stamp `intrinsic` on every faithful-libm binding in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    for f in &mut program.functions {
        // Only `extern "C" fn`s carry a libm `@link(symbol = …)`; a non-native
        // function never maps to a libm intrinsic, so skip the symbol
        // classification entirely for the dominant case.
        if !f.is_native {
            continue;
        }
        let intrinsic = f
            .link_symbol
            .as_deref()
            .and_then(IntrinsicLowering::for_symbol);
        f.set_intrinsic(intrinsic);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{HirFunction, IntrinsicLowering};

    use super::*;

    fn native_with_link(link: &str) -> HirFunction {
        HirFunction {
            name: link.to_string(),
            is_native: true,
            link_symbol: Some(link.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn test_run_sqrt_native_stamps_sqrt_intrinsic() {
        let mut p = HirProgram::new();
        p.push_function(native_with_link("sqrt"));
        run(&mut p);
        assert_eq!(p.functions[0].intrinsic, Some(IntrinsicLowering::Sqrt));
    }

    #[test]
    fn test_run_faithful_set_each_stamps_its_kind() {
        let mut p = HirProgram::new();
        for s in ["sqrt", "fabs", "floor", "ceil", "trunc"] {
            p.push_function(native_with_link(s));
        }
        run(&mut p);
        let kinds: Vec<_> = p.functions.iter().map(|f| f.intrinsic).collect();
        assert_eq!(
            kinds,
            vec![
                Some(IntrinsicLowering::Sqrt),
                Some(IntrinsicLowering::Fabs),
                Some(IntrinsicLowering::Floor),
                Some(IntrinsicLowering::Ceil),
                Some(IntrinsicLowering::Trunc),
            ]
        );
    }

    #[test]
    fn test_run_single_precision_rounding_stamps_its_f32_kind() {
        let mut p = HirProgram::new();
        for s in ["floorf", "ceilf"] {
            p.push_function(native_with_link(s));
        }
        run(&mut p);
        assert_eq!(p.functions[0].intrinsic, Some(IntrinsicLowering::FloorF32));
        assert_eq!(p.functions[1].intrinsic, Some(IntrinsicLowering::CeilF32));
    }

    #[test]
    fn test_run_transcendental_native_stays_none() {
        // `sin` / `pow` are NOT faithful 1:1 identities — their libm
        // call path must be preserved (errno / precision contract).
        let mut p = HirProgram::new();
        p.push_function(native_with_link("sin"));
        p.push_function(native_with_link("pow"));
        run(&mut p);
        assert_eq!(p.functions[0].intrinsic, None);
        assert_eq!(p.functions[1].intrinsic, None);
    }

    #[test]
    fn test_run_non_native_with_matching_name_stays_none() {
        // A user-defined `fn sqrt(...)` (non-native, no link_symbol) must
        // never be redirected to the intrinsic.
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "sqrt".to_string(),
            is_native: false,
            ..Default::default()
        });
        run(&mut p);
        assert_eq!(p.functions[0].intrinsic, None);
    }
}
