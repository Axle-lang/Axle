//! Which functions may take the `fastcc` calling convention.
//!
//! A convention other than the C one is sound only when every caller is a
//! direct call this program emits, because the declaration and each call site
//! must agree and nothing outside the program knows the private one. The
//! verdict names the edges that keep a function on the C convention: a native
//! symbol the linker resolves, an `extern "C"` export something outside calls,
//! the entry point the C runtime calls, any function whose address is taken (a
//! dispatch row, a spawn target, a first-class value), and every kind but a
//! free function — constructors, destructors and methods are also called
//! through C-convention paths outside the call lowerer (`new`, `super(…)`, a
//! scope-exit destructor, the dispatch switch).
//!
//! Entry: `address_taken` filled [`HirProgram::address_taken`]. Exit: every
//! function carries a [`CallConvention`].
//!
//! The build's linkage is deliberately not an input: a relocatable blob (the
//! stdlib and runtime build) owns bodies a linker declares elsewhere, which is
//! a property of the build, so codegen asks it beside this verdict, as it does
//! for `failure_record`.
//!
//! An un-run pass leaves every function [`CallConvention::C`]: the convention
//! every caller agrees on.

use axle_hir::{CallConvention, HirFunction, HirFunctionKind, HirProgram};

/// Stamp every function's [`CallConvention`].
pub(crate) fn run(program: &mut HirProgram) {
    let taken = &program.address_taken;
    let verdicts: Vec<CallConvention> = program
        .functions
        .iter()
        .map(|f| verdict(f, taken.contains(&f.id)))
        .collect();
    for (f, verdict) in program.functions.iter_mut().zip(verdicts) {
        f.set_call_convention(verdict);
    }
}

/// The verdict for one function, given whether its address is taken.
fn verdict(f: &HirFunction, address_taken: bool) -> CallConvention {
    let reachable_only_by_direct_calls =
        !f.is_native && !f.c_export && !f.is_program_entry() && !address_taken;
    let called_only_through_the_call_lowerer = match f.kind {
        HirFunctionKind::Free => true,
        HirFunctionKind::Constructor { .. }
        | HirFunctionKind::Destructor { .. }
        | HirFunctionKind::Method { .. }
        | HirFunctionKind::StaticMethod { .. } => false,
    };
    if reachable_only_by_direct_calls && called_only_through_the_call_lowerer {
        CallConvention::Fast
    } else {
        CallConvention::C
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{FunctionId, ParamId, TypeId};

    use super::*;

    const CLASS: u32 = 1;
    const SELF_PARAM: u32 = 0;

    /// A free function only direct calls reach, the shape `fastcc` exists for.
    fn free() -> HirFunction {
        HirFunction {
            name: "work".into(),
            ..Default::default()
        }
    }

    /// The verdict `run` reaches for `f`, with its address taken or not.
    fn verdict_of(f: HirFunction, address_taken: bool) -> CallConvention {
        let mut program = HirProgram::new();
        let id: FunctionId = program.push_function(f);
        if address_taken {
            program.set_address_taken([id].into_iter().collect());
        }
        run(&mut program);
        program.functions[id.0 as usize].call_convention
    }

    #[test]
    fn test_call_convention_free_function_called_directly_is_fast() {
        assert_eq!(verdict_of(free(), false), CallConvention::Fast);
    }

    /// A C caller outside the program calls an export with the C convention; a
    /// definition declared `fastcc` would disagree with every one of them.
    #[test]
    fn test_call_convention_extern_export_keeps_c() {
        let export = HirFunction {
            c_export: true,
            ..free()
        };
        assert_eq!(verdict_of(export, false), CallConvention::C);
    }

    #[test]
    fn test_call_convention_native_entry_and_address_taken_keep_c() {
        let native = HirFunction {
            is_native: true,
            ..free()
        };
        assert_eq!(verdict_of(native, false), CallConvention::C);
        let entry = HirFunction {
            name: "main".into(),
            ..free()
        };
        assert_eq!(verdict_of(entry, false), CallConvention::C);
        assert_eq!(verdict_of(free(), true), CallConvention::C);
    }

    #[test]
    fn test_call_convention_methods_and_constructors_keep_c() {
        let class = TypeId::new(CLASS);
        let self_param = ParamId::new(SELF_PARAM);
        let method = HirFunction {
            kind: HirFunctionKind::Method { class, self_param },
            ..free()
        };
        assert_eq!(verdict_of(method, false), CallConvention::C);
        let ctor = HirFunction {
            kind: HirFunctionKind::Constructor { class, self_param },
            ..free()
        };
        assert_eq!(verdict_of(ctor, false), CallConvention::C);
    }
}
