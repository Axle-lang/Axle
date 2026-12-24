//! Unit tests of `failure_record`: which function shapes may carry the failure
//! transport, and that each edge which bars it does.

use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::verdict::{
    ErrorMask, FailureRecord, FunctionAddress, HirFunctionKind, MachineForm,
};

use axle_hir::program::{HirFunction, HirProgram};

use super::run;

const CLASS: u32 = 1;
const SELF_PARAM: u32 = 0;

/// A free function that can raise, the shape the transport exists for.
fn raising() -> HirFunction {
    let mut f = HirFunction {
        name: "work".into(),
        ..Default::default()
    };
    f.set_escapes(ErrorMask::unnamed());
    f
}

/// The verdict `run` reaches for `f`, with its address taken or not.
fn verdict(f: HirFunction, address: FunctionAddress) -> FailureRecord {
    let mut program = HirProgram::new();
    let id = program.push_function(f);
    if address == FunctionAddress::Taken {
        program.set_address_taken([id].into_iter().collect());
    }
    run(&mut program);
    program.functions[id.0 as usize].failure_record
}

fn class_kind(kind: fn(TypeId, ParamId) -> HirFunctionKind) -> HirFunctionKind {
    kind(TypeId::new(CLASS), ParamId::new(SELF_PARAM))
}

#[test]
fn test_failure_record_admits_a_raising_free_function_called_directly() {
    assert_eq!(
        verdict(raising(), FunctionAddress::NotTaken),
        FailureRecord::Admitted
    );
}

#[test]
fn test_failure_record_admits_a_raising_method() {
    let method = HirFunction {
        kind: HirFunctionKind::Method {
            class: TypeId::new(CLASS),
            self_param: ParamId::new(SELF_PARAM),
        },
        ..raising()
    };
    assert_eq!(
        verdict(method, FunctionAddress::NotTaken),
        FailureRecord::Admitted
    );
}

#[test]
fn test_failure_record_bars_a_function_that_cannot_raise() {
    let quiet = HirFunction {
        name: "work".into(),
        ..Default::default()
    };
    assert_eq!(
        verdict(quiet, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
}

/// A dispatch row, a spawn target and a first-class value are called by a path
/// that holds no record to hand over.
#[test]
fn test_failure_record_bars_a_function_whose_address_is_taken() {
    assert_eq!(
        verdict(raising(), FunctionAddress::Taken),
        FailureRecord::Barred
    );
}

#[test]
fn test_failure_record_bars_a_native_symbol_an_export_and_the_entry_point() {
    let native = HirFunction {
        is_native: true,
        ..raising()
    };
    let export = HirFunction {
        c_export: true,
        ..raising()
    };
    let entry = HirFunction {
        name: "main".into(),
        ..raising()
    };
    assert_eq!(
        verdict(native, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
    assert_eq!(
        verdict(export, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
    assert_eq!(
        verdict(entry, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
}

#[test]
fn test_failure_record_bars_a_coroutine_machine() {
    let coroutine = HirFunction {
        machine: MachineForm::Unlowered,
        ..raising()
    };
    let resume = HirFunction {
        machine: MachineForm::Resume {
            frame: TypeId::new(CLASS),
        },
        ..raising()
    };
    assert_eq!(
        verdict(coroutine, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
    assert_eq!(
        verdict(resume, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
}

#[test]
fn test_failure_record_bars_a_constructor_and_a_destructor() {
    let constructor = HirFunction {
        kind: class_kind(|class, self_param| HirFunctionKind::Constructor { class, self_param }),
        ..raising()
    };
    let destructor = HirFunction {
        kind: class_kind(|class, self_param| HirFunctionKind::Destructor { class, self_param }),
        ..raising()
    };
    assert_eq!(
        verdict(constructor, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
    assert_eq!(
        verdict(destructor, FunctionAddress::NotTaken),
        FailureRecord::Barred
    );
}

/// The verdict is stamped on the function the id names, so one barred function
/// does not bar its neighbour.
#[test]
fn test_failure_record_is_stamped_per_function() {
    let mut program = HirProgram::new();
    let barred = program.push_function(HirFunction {
        is_native: true,
        ..raising()
    });
    let admitted = program.push_function(raising());
    run(&mut program);
    let record = |id: FunctionId| program.functions[id.0 as usize].failure_record;
    assert_eq!(record(barred), FailureRecord::Barred);
    assert_eq!(record(admitted), FailureRecord::Admitted);
}
