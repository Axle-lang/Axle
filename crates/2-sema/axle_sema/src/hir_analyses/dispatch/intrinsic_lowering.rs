//! Stamp the direct-`@llvm`-intrinsic lowering on faithful libm
//! `extern "C" fn` bindings.
//!
//! This read-only pass walks every function and, for each whose `link_symbol`
//! [`IntrinsicLowering::for_symbol`] recognises, stamps
//! [`HirFunction::intrinsic`] with the matching variant — the criterion for
//! which symbols qualify is that table's — provided the binding declares the
//! variant's width: one parameter and a return type that are both `f32` for the
//! single-precision variants, both `f64` for the others. A binding that names a
//! faithful symbol with another signature stays a plain libm call. Codegen's
//! function-call lowerer reads the field off the resolved callee and emits
//! `@llvm.<op>.{f32,f64}` instead of a `call @<sym>` into libm, so codegen never
//! inspects the symbol name itself.
//!
//! Entry/exit invariant: on exit every `HirFunction` whose `link_symbol` is a
//! whitelisted faithful symbol and whose declared signature matches that
//! symbol's width carries `intrinsic = Some(_)`; every other function carries
//! `intrinsic = None`. The pass is idempotent and order-independent (it reads
//! only the link symbol and the declared signature, source facts settled at
//! HIR-build time).

use axle_hir::{HirFunction, HirProgram, HirType, IntrinsicLowering};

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
            .and_then(IntrinsicLowering::for_symbol)
            .filter(|kind| declares_width_of(f, *kind));
        f.set_intrinsic(intrinsic);
    }
}

/// Whether `f` is declared `(float) -> float` in the width `kind` computes in.
/// Anything else cannot take the intrinsic: codegen would hand it an operand of
/// the wrong width.
fn declares_width_of(f: &HirFunction, kind: IntrinsicLowering) -> bool {
    let float = match kind.is_single_precision() {
        true => HirType::F32,
        false => HirType::F64,
    };
    matches!(f.params.as_slice(), [only] if only.ty == float) && f.return_type == float
}

#[cfg(test)]
mod tests {
    use axle_hir::HirParameter;

    use super::*;

    /// A native `(float) -> float` binding of `link`, in the width the symbol
    /// computes in (`…f` symbols are single precision).
    fn native_with_link(link: &str) -> HirFunction {
        let float = match link.ends_with('f') {
            true => HirType::F32,
            false => HirType::F64,
        };
        native_with_signature(link, float.clone(), float)
    }

    fn native_with_signature(link: &str, operand: HirType, result: HirType) -> HirFunction {
        HirFunction {
            name: link.to_string(),
            is_native: true,
            link_symbol: Some(link.to_string()),
            params: vec![HirParameter {
                ty: operand,
                ..Default::default()
            }],
            return_type: result,
            ..Default::default()
        }
    }

    #[test]
    fn test_run_single_precision_symbol_with_f64_signature_stays_none() {
        let mut p = HirProgram::new();
        p.push_function(native_with_signature("floorf", HirType::F64, HirType::F64));
        p.push_function(native_with_signature("ceilf", HirType::F32, HirType::F64));
        run(&mut p);
        assert_eq!(p.functions[0].intrinsic, None);
        assert_eq!(p.functions[1].intrinsic, None);
    }

    #[test]
    fn test_run_double_precision_symbol_with_f32_signature_stays_none() {
        let mut p = HirProgram::new();
        p.push_function(native_with_signature("floor", HirType::F32, HirType::F32));
        p.push_function(native_with_signature("sqrt", HirType::F64, HirType::F32));
        run(&mut p);
        assert_eq!(p.functions[0].intrinsic, None);
        assert_eq!(p.functions[1].intrinsic, None);
    }

    #[test]
    fn test_run_faithful_symbol_with_wrong_arity_stays_none() {
        let mut p = HirProgram::new();
        let mut f = native_with_link("sqrt");
        f.params.clear();
        p.push_function(f);
        run(&mut p);
        assert_eq!(p.functions[0].intrinsic, None);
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
