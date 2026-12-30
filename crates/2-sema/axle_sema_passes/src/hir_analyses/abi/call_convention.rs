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
//!
//! Every function that holds a body files the edge that earned it `fastcc` or
//! kept it on C ([`verdict`], [`journal`]); a native or unreached function is
//! stamped and files nothing.

use axle_hir_core::verdict::FunctionAddress;

use axle_hir::program::HirProgram;

use verdict::ConventionVerdict;

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// Stamp every function's [`CallConvention`].
pub(crate) fn run(program: &mut HirProgram) {
    let taken = &program.address_taken;
    let verdicts: Vec<ConventionVerdict> = program
        .functions
        .iter()
        .map(|f| ConventionVerdict::of(f, FunctionAddress::of(f.id, taken)))
        .collect();
    for (f, verdict) in program.functions.iter_mut().zip(verdicts) {
        f.set_call_convention(verdict.convention());
        if f.holds_a_body() {
            verdict.file(f.id, &f.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
    use axle_hir_core::verdict::{CallConvention, HirFunctionKind};

    use axle_hir::program::HirFunction;

    use super::*;

    const CLASS: TypeId = TypeId::new(1);
    const SELF_PARAM: ParamId = ParamId::new(0);

    /// A free function only direct calls reach, the shape `fastcc` exists for.
    fn free() -> HirFunction {
        HirFunction {
            name: "work".into(),
            ..Default::default()
        }
    }

    /// The verdict `run` reaches for `f`, with its address taken or not.
    fn verdict_of(f: HirFunction, address: FunctionAddress) -> CallConvention {
        let mut program = HirProgram::new();
        let id: FunctionId = program.push_function(f);
        if address == FunctionAddress::Taken {
            program.set_address_taken([id].into_iter().collect());
        }
        run(&mut program);
        program.functions[id.index()].call_convention
    }

    #[test]
    fn test_call_convention_free_function_called_directly_is_fast() {
        assert_eq!(
            verdict_of(free(), FunctionAddress::NotTaken),
            CallConvention::Fast
        );
    }

    /// A C caller outside the program calls an export with the C convention; a
    /// definition declared `fastcc` would disagree with every one of them.
    #[test]
    fn test_call_convention_extern_export_keeps_c() {
        let export = HirFunction {
            c_export: true,
            ..free()
        };
        assert_eq!(
            verdict_of(export, FunctionAddress::NotTaken),
            CallConvention::C
        );
    }

    #[test]
    fn test_call_convention_native_entry_and_address_taken_keep_c() {
        let native = HirFunction {
            is_native: true,
            ..free()
        };
        assert_eq!(
            verdict_of(native, FunctionAddress::NotTaken),
            CallConvention::C
        );
        let entry = HirFunction {
            name: "main".into(),
            ..free()
        };
        assert_eq!(
            verdict_of(entry, FunctionAddress::NotTaken),
            CallConvention::C
        );
        assert_eq!(
            verdict_of(free(), FunctionAddress::Taken),
            CallConvention::C
        );
    }

    #[test]
    fn test_call_convention_methods_and_constructors_keep_c() {
        let method = HirFunction {
            kind: HirFunctionKind::Method {
                class: CLASS,
                self_param: SELF_PARAM,
            },
            ..free()
        };
        assert_eq!(
            verdict_of(method, FunctionAddress::NotTaken),
            CallConvention::C
        );
        let ctor = HirFunction {
            kind: HirFunctionKind::Constructor {
                class: CLASS,
                self_param: SELF_PARAM,
            },
            ..free()
        };
        assert_eq!(
            verdict_of(ctor, FunctionAddress::NotTaken),
            CallConvention::C
        );
    }
}
