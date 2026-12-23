//! Which bounded integers a function may state to the back end as a value range.
//!
//! A window is proven at every store into a bounded slot — an argument at each
//! call this program emits, a `return`, the tail of a body — so a bounded
//! parameter enters inside its window and a bounded result leaves inside it. That
//! holds only for the callers and the returns the proof saw: a caller outside the
//! program, or a lowerer that calls through a switch or a thunk, hands the
//! callee a value no check read. Stating the range to LLVM turns such a value
//! into poison, so the claim is made only where [`HirFunction::windows_are_kept`]
//! answers for the whole function, and a function that may raise claims no
//! result (its unwind edge returns a value nothing stored).
//!
//! Entry: `address_taken` and the exception sets are final, and `param_abi_attrs`
//! and `param_ref_attrs` have stamped the parameter attributes this pass adds to.
//! Exit: every parameter carries [`axle_hir_core::verdict::ParamAbiAttrs::window`] and every
//! function a [`HirFunction::result_window`], both `None` unless claimed. An
//! un-run pass leaves every slot unclaimed, which costs LLVM a fact and no more.

use axle_hir_core::ty::SlotWindow;
use axle_hir_core::verdict::{FunctionAddress, ParamPassing};

use axle_hir::program::{HirFunction, HirParameter, HirProgram};

/// Whether a function's windows are proven for every caller and every return it
/// has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowAdmission {
    /// Every caller and return was seen by the proof.
    Kept,
    /// A caller or a return the proof did not see: no window is stated.
    Withheld,
}

impl WindowAdmission {
    /// The admission [`HirFunction::windows_are_kept`] answers.
    fn of(kept: bool) -> Self {
        match kept {
            true => WindowAdmission::Kept,
            false => WindowAdmission::Withheld,
        }
    }
}

/// Stamp the entry window of every parameter and the result window of every
/// function.
pub(crate) fn run(program: &mut HirProgram) {
    let taken = &program.address_taken;
    for f in program.functions.iter_mut() {
        let admission = WindowAdmission::of(f.windows_are_kept(FunctionAddress::of(f.id, taken)));
        f.set_result_window(result_window(f, admission));
        for p in f.params.iter_mut() {
            p.set_entry_window(entry_window(p, admission));
        }
    }
}

/// The window a parameter is promised, when its function's callers are all
/// checked and the argument is the value itself rather than the address of the
/// caller's storage.
fn entry_window(p: &HirParameter, admission: WindowAdmission) -> Option<SlotWindow> {
    match (admission, p.passing) {
        (WindowAdmission::Kept, ParamPassing::ByValue) => p.ty.slot_window(),
        (WindowAdmission::Kept, ParamPassing::ByAddress | ParamPassing::ByReadOnlyAddress)
        | (WindowAdmission::Withheld, _) => None,
    }
}

/// The window a result is promised, when every return is checked and the
/// function cannot leave by raising.
fn result_window(f: &HirFunction, admission: WindowAdmission) -> Option<SlotWindow> {
    match (admission, f.may_throw()) {
        (WindowAdmission::Kept, false) => f.effective_return_type.slot_window(),
        (WindowAdmission::Kept, true) | (WindowAdmission::Withheld, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_common::IntKind;
    use axle_hir_core::ids::{FunctionId, ParamId};
    use axle_hir_core::ty::{BoundedWindow, HirType};
    use axle_hir_core::verdict::{ErrorMask, MachineForm};

    use super::*;
    use crate::tests::analyze_code_uninlined;

    const LOW: i128 = 0;
    const HIGH: i128 = 27;

    fn window() -> BoundedWindow {
        BoundedWindow { lo: LOW, hi: HIGH }
    }

    fn promised() -> SlotWindow {
        SlotWindow {
            kind: IntKind::I32,
            window: window(),
        }
    }

    fn bounded_i32() -> HirType {
        HirType::bounded(HirType::I32, window())
    }

    fn bounded_param(id: u32) -> HirParameter {
        HirParameter {
            id: ParamId::new(id),
            ty: bounded_i32(),
            ..Default::default()
        }
    }

    fn function(name: &str, params: Vec<HirParameter>, result: HirType) -> HirFunction {
        HirFunction {
            name: name.into(),
            params,
            return_type: result.clone(),
            effective_return_type: result,
            ..Default::default()
        }
    }

    /// The program's one function after the pass, with its address taken or not.
    fn stamped(f: HirFunction, address: FunctionAddress) -> HirFunction {
        let mut program = HirProgram::new();
        let id: FunctionId = program.push_function(f);
        if address == FunctionAddress::Taken {
            program.set_address_taken([id].into_iter().collect());
        }
        run(&mut program);
        program.functions[id.0 as usize].clone()
    }

    fn direct(f: HirFunction) -> HirFunction {
        stamped(f, FunctionAddress::NotTaken)
    }

    #[test]
    fn test_run_bounded_parameter_of_a_direct_function_is_claimed() {
        let f = direct(function("pick", vec![bounded_param(0)], HirType::I32));
        assert_eq!(f.params[0].abi_attrs.window, Some(promised()));
    }

    #[test]
    fn test_run_bounded_result_of_a_direct_function_is_claimed() {
        let f = direct(function("five", vec![], bounded_i32()));
        assert_eq!(f.result_window, Some(promised()));
    }

    #[test]
    fn test_run_plain_integer_slots_claim_nothing() {
        let plain = HirParameter {
            ty: HirType::I32,
            ..Default::default()
        };
        let f = direct(function("plain", vec![plain], HirType::I32));
        assert_eq!(f.params[0].abi_attrs.window, None);
        assert_eq!(f.result_window, None);
    }

    /// A window over a non-integer base is no value range; the type door refuses
    /// it and so does the stamp.
    #[test]
    fn test_run_bounded_non_integer_claims_nothing() {
        let ty = HirType::Bounded {
            base: Box::new(HirType::F64),
            window: window(),
        };
        let param = HirParameter {
            ty: ty.clone(),
            ..Default::default()
        };
        let f = direct(function("float", vec![param], ty));
        assert_eq!(f.params[0].abi_attrs.window, None);
        assert_eq!(f.result_window, None);
    }

    /// The caller of each of these is not one the window proof saw.
    #[test]
    fn test_run_function_a_foreign_caller_or_the_runtime_reaches_claims_nothing() {
        let shape = |f: HirFunction| HirFunction {
            params: vec![bounded_param(0)],
            return_type: bounded_i32(),
            effective_return_type: bounded_i32(),
            ..f
        };
        let export = shape(HirFunction {
            c_export: true,
            ..Default::default()
        });
        let native = shape(HirFunction {
            is_native: true,
            ..Default::default()
        });
        let entry = shape(HirFunction {
            name: fn_name::MAIN.to_string(),
            ..Default::default()
        });
        let coroutine = shape(HirFunction {
            machine: MachineForm::Unlowered,
            ..Default::default()
        });
        for f in [export, native, entry, coroutine] {
            let name = f.name.clone();
            let f = direct(f);
            assert_eq!(f.params[0].abi_attrs.window, None, "param of `{name}`");
            assert_eq!(f.result_window, None, "result of `{name}`");
        }
    }

    /// A dispatch row, a spawn target and a function value are called by code
    /// that never ran the argument coercion.
    #[test]
    fn test_run_function_whose_address_is_taken_claims_nothing() {
        let f = stamped(
            function("pick", vec![bounded_param(0)], bounded_i32()),
            FunctionAddress::Taken,
        );
        assert_eq!(f.params[0].abi_attrs.window, None);
        assert_eq!(f.result_window, None);
    }

    /// The unwind edge of a raising function returns a value nothing stored.
    #[test]
    fn test_run_raising_function_claims_its_parameter_but_not_its_result() {
        let mut raising = function("fail", vec![bounded_param(0)], bounded_i32());
        raising.set_escapes(ErrorMask::unnamed());
        let f = direct(raising);
        assert_eq!(f.params[0].abi_attrs.window, Some(promised()));
        assert_eq!(f.result_window, None);
    }

    /// A `mut` struct parameter is the address of the caller's storage, never an
    /// integer value.
    #[test]
    fn test_run_parameter_passed_by_address_claims_nothing() {
        let mut p = bounded_param(0);
        p.set_passing(ParamPassing::ByAddress);
        let f = direct(function("by_address", vec![p], HirType::I32));
        assert_eq!(f.params[0].abi_attrs.window, None);
    }

    /// The pass overwrites: a claim a previous run made about a function whose
    /// address has since been taken does not survive.
    #[test]
    fn test_run_withdraws_a_claim_the_function_no_longer_earns() {
        let mut program = HirProgram::new();
        let id = program.push_function(function("pick", vec![bounded_param(0)], HirType::I32));
        run(&mut program);
        assert_eq!(
            program.functions[id.0 as usize].params[0].abi_attrs.window,
            Some(promised())
        );
        program.set_address_taken([id].into_iter().collect());
        run(&mut program);
        assert_eq!(
            program.functions[id.0 as usize].params[0].abi_attrs.window,
            None
        );
    }

    fn func_named<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function")
    }

    /// The real front end: `pick` and `five` are only ever called directly, so
    /// their windows are claimed. Pairs the hand-built fixtures above with the
    /// HIR the builder really produces, where the tail of a body sits in
    /// `body.result` rather than in `stmts`.
    #[test]
    fn test_run_front_end_program_claims_the_direct_functions() {
        let source = "fn pick(c : i32<0..28>) : i32 { return c; }\n\
                      fn five() : i32<0..28> { return 5; }\n\
                      fn main() : i32 { return pick(3) + five(); }\n";
        let program = analyze_code_uninlined(source);
        assert_eq!(
            func_named(&program, "pick").params[0].abi_attrs.window,
            Some(promised())
        );
        assert_eq!(func_named(&program, "five").result_window, Some(promised()));
    }
}
