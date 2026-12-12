//! Stamp the hardware-atomic lowering on the stdlib atomic-cell methods.
//!
//! This pass writes no body: it walks every function and, for each native stub
//! whose `link_symbol` [`AtomicLowering::for_symbol`] recognises, stamps
//! [`HirFunction::atomic_lowering`] — which symbols qualify is that table's
//! decision. Codegen's call lowerer reads the field off the resolved callee and
//! emits the instruction at the call site instead of a `call` into the native
//! shim, so codegen never inspects a symbol name itself.
//!
//! Entry/exit invariant: on exit every native function whose `link_symbol` names
//! a stdlib atomic method carries `atomic_lowering = Some(_)`; every other
//! function carries `None`. The pass is idempotent and order-independent: it
//! reads only `link_symbol`, a fact settled when the stub was synthesised.

use axle_hir_core::tables::atomics::AtomicLowering;

use axle_hir::program::HirProgram;

/// Stamp `atomic_lowering` on every stdlib atomic-method stub in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    for f in &mut program.functions {
        // Only a native stub binds a shim symbol; a function with a body never
        // maps to a cell instruction, whatever it is named.
        if !f.is_native {
            continue;
        }
        let lowering = f
            .link_symbol
            .as_deref()
            .and_then(AtomicLowering::for_symbol);
        f.set_atomic_lowering(lowering);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::atomic_symbol;
    use axle_hir_core::tables::atomics::{AtomicCell, AtomicOperation, AtomicOrdering};

    use axle_hir::program::HirFunction;

    use super::*;

    fn stub(link: &str, is_native: bool) -> HirFunction {
        HirFunction {
            name: link.to_string(),
            is_native,
            link_symbol: Some(link.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn test_run_atomic_stub_stamps_its_cell_operation_and_ordering() {
        let mut p = HirProgram::new();
        p.push_function(stub(atomic_symbol::I32_INCREMENT_AND_GET, true));
        run(&mut p);
        assert_eq!(
            p.functions[0].atomic_lowering,
            Some(AtomicLowering {
                cell: AtomicCell::I32,
                operation: AtomicOperation::Increment,
                ordering: AtomicOrdering::SequentiallyConsistent,
            })
        );
    }

    #[test]
    fn test_run_ordering_variant_stamps_its_ordering() {
        let mut p = HirProgram::new();
        p.push_function(stub(atomic_symbol::I32_GET_ACQUIRE, true));
        p.push_function(stub(atomic_symbol::I64_COMPARE_AND_SET_ACQ_REL, true));
        run(&mut p);
        let orderings: Vec<_> = p
            .functions
            .iter()
            .map(|f| f.atomic_lowering.map(|l| l.ordering))
            .collect();
        assert_eq!(
            orderings,
            vec![
                Some(AtomicOrdering::Acquire),
                Some(AtomicOrdering::AcquireRelease)
            ]
        );
    }

    #[test]
    fn test_run_non_native_function_with_an_atomic_symbol_stays_none() {
        let mut p = HirProgram::new();
        p.push_function(stub(atomic_symbol::I64_GET, false));
        run(&mut p);
        assert_eq!(p.functions[0].atomic_lowering, None);
    }

    #[test]
    fn test_run_foreign_native_symbol_stays_none() {
        let mut p = HirProgram::new();
        p.push_function(stub("__axle_stdlib_concurrent_AtomicI32_new", true));
        p.push_function(stub("sqrt", true));
        run(&mut p);
        assert!(p.functions.iter().all(|f| f.atomic_lowering.is_none()));
    }
}
