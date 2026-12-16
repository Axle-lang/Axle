//! The decision-journal lines `call_convention` files: the edge each function
//! was kept on C by, or the direct-call proof that earned `fastcc`, and the
//! guarantee that recording moves no stamp.

use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{CallConvention, FunctionAddress, HirFunctionKind, Reach};

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::run;

const CLASS: u32 = 1;
const SELF_PARAM: u32 = 0;

fn free() -> HirFunction {
    HirFunction {
        name: "work".into(),
        ..Default::default()
    }
}

/// What `run` files over one function, with its address taken or not.
fn log_of(function: HirFunction, address: FunctionAddress) -> Vec<Decision> {
    let mut program = HirProgram::new();
    let id = program.push_function(function);
    if address == FunctionAddress::Taken {
        program.set_address_taken([id].into_iter().collect());
    }
    let recording = recorder().expect("a fresh thread is not recording");
    run(&mut program);
    recording.take()
}

fn only(log: Vec<Decision>) -> Decision {
    assert_eq!(log.len(), 1, "one function files one line: {log:?}");
    let line = log
        .into_iter()
        .next()
        .expect("the length was just asserted");
    assert_eq!(line.subject, Subject::CallingConvention);
    assert_eq!(line.pass, "call_convention");
    assert_eq!(line.function, Some(FunctionId::new(0)));
    line
}

#[test]
fn test_journal_direct_calls_only_earns_the_fast_convention() {
    let line = only(log_of(free(), FunctionAddress::NotTaken));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::EveryCallerIsADirectCall)
    );
}

#[test]
fn test_journal_taken_address_names_the_address() {
    let line = only(log_of(free(), FunctionAddress::Taken));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::FunctionAddressTaken)
    );
}

#[test]
fn test_journal_export_names_the_foreign_caller() {
    let export = HirFunction {
        c_export: true,
        ..free()
    };
    let line = only(log_of(export, FunctionAddress::NotTaken));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::CalledFromOutsideTheProgram)
    );
}

#[test]
fn test_journal_program_entry_names_the_foreign_caller() {
    let entry = HirFunction {
        name: "main".into(),
        ..free()
    };
    let line = only(log_of(entry, FunctionAddress::NotTaken));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::CalledFromOutsideTheProgram)
    );
}

#[test]
fn test_journal_method_names_the_other_lowerers() {
    let method = HirFunction {
        kind: HirFunctionKind::Method {
            class: TypeId::new(CLASS),
            self_param: ParamId::new(SELF_PARAM),
        },
        ..free()
    };
    let line = only(log_of(method, FunctionAddress::NotTaken));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::CalledThroughOtherLowerers)
    );
}

#[test]
fn test_journal_taken_address_is_named_before_the_kind() {
    let method = HirFunction {
        kind: HirFunctionKind::Method {
            class: TypeId::new(CLASS),
            self_param: ParamId::new(SELF_PARAM),
        },
        ..free()
    };
    let line = only(log_of(method, FunctionAddress::Taken));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::FunctionAddressTaken)
    );
}

#[test]
fn test_journal_native_and_unreached_functions_file_nothing() {
    let native = HirFunction {
        is_native: true,
        ..free()
    };
    assert!(log_of(native, FunctionAddress::NotTaken).is_empty());
    let unreached = HirFunction {
        reach: Reach::Unreached,
        ..free()
    };
    assert!(log_of(unreached, FunctionAddress::NotTaken).is_empty());
}

/// The stamp is the same with a recorder open or not.
#[test]
fn test_journal_stamp_is_unchanged_by_recording() {
    let convention_of = |program: &HirProgram| program.functions[0].call_convention;
    let mut silent = HirProgram::new();
    silent.push_function(free());
    run(&mut silent);

    let mut recorded = HirProgram::new();
    recorded.push_function(free());
    let recording = recorder().expect("a fresh thread is not recording");
    run(&mut recorded);
    assert_eq!(recording.take().len(), 1);

    assert_eq!(convention_of(&silent), convention_of(&recorded));
    assert_eq!(convention_of(&silent), CallConvention::Fast);
}
