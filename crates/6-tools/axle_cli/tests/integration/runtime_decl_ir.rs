//! Every runtime symbol a program declares is declared with the signature the
//! catalogue holds — read off the emitted IR.
//!
//! `axle_common::abi::runtime_fn::RUNTIME_FUNCTIONS` is the single source of
//! truth for the runtime ABI, and the `RuntimeCall` door builds the LLVM
//! `FunctionType` from its row. This asserts against the IR anyway, because
//! the door is not the only way a runtime symbol reaches a module: a site that
//! calls `declare_runtime` and hands the result to a hand-built `FnParams`
//! states its own signature, and nothing compares that one to the row.
//!
//! A wrong signature links: LLVM matches a symbol by name, not by type. The
//! callee then reads arguments the caller never placed — an `i64` where the
//! runtime takes a pointer, or one argument where it takes two — and the fault
//! surfaces wherever that read lands, arbitrarily far from the declaration.
//!
//! Read raw (`emit_ir_raw`): the property is what codegen declared, and the
//! optimiser drops a `declare` nothing calls.

use std::collections::BTreeSet;

use axle_common::abi::runtime_fn::{def_for_symbol, ParamTy, ReturnTy};
use axle_common::abi::symbol;

use super::support::raw_ir;

/// The samples the scan compiles, chosen to reach every family of the table:
/// the allocators, the exception poll, the string cell, the reference counts,
/// and the four launch/await doors.
const CORPUS: [&str; 24] = [
    // The four launch doors, the coroutine, the join protocol and the waits.
    "tests/samples/compile_pass/concurrency/spawn_buffer_last_used_by_the_launch_is_the_tasks.axle",
    "tests/samples/compile_pass/concurrency/thread_create_then_run_then_join.axle",
    "tests/samples/compile_pass/concurrency/task_awaits_a_task.axle",
    "tests/samples/compile_pass/concurrency/spawn_waiting_worker.axle",
    "tests/samples/compile_pass/concurrency/spawn_of_a_ternary_wait_keeps_its_stack.axle",
    "tests/samples/compile_pass/concurrency/future_all_basic.axle",
    "tests/samples/compile_pass/concurrency/future_is_alive.axle",
    "tests/samples/compile_pass/concurrency/timeout_on_a_spawned_task_expires_and_the_task_runs_on.axle",
    "tests/samples/compile_pass/concurrency/thread_weak_upgrade_on_worker.axle",
    "tests/samples/compile_pass/concurrency/arena_across_suspend.axle",
    // Teardown: the two thread-result shapes, the huge tier, the arena.
    "tests/samples/compile_pass/memory/thread_result_struct_is_released.axle",
    "tests/samples/compile_pass/memory/thread_result_array_is_released.axle",
    "tests/samples/compile_pass/memory/array_local_huge_munmap.axle",
    // Exceptions, strings and the containers that grow and reference-count.
    "tests/samples/compile_pass/exceptions/caught_exception_message_reads_field_zero.axle",
    "tests/samples/compile_pass/strings/concat_inline_freed.axle",
    "tests/samples/compile_pass/strings/concat_with_primitives.axle",
    "tests/samples/compile_pass/classes/class_string_field_is_released_once.axle",
    "tests/samples/compile_pass/collections/arraylist_shared_many_grows_sum.axle",
    "tests/samples/compile_pass/collections/hashmap_int_survives_a_rehash.axle",
    "tests/samples/compile_pass/optimize/frontier/rc_atomic_shared_crosses_spawn.axle",
    // The wall clock, the vector builtins, and a program that only prints.
    "tests/samples/compile_pass/stdlib/system/sleep_blocks_and_the_wall_clock_measures_it.axle",
    "tests/samples/compile_pass/simd/load_store_reduce.axle",
    "tests/samples/compile_pass/hello.axle",
    "tests/samples/compile_pass/functions/user_function_shadows_a_prelude_builtin.axle",
];

/// Symbols the corpus is chosen to reach, one per family. Their presence is
/// what says the scan read real declarations rather than an empty module, and
/// a sample edited until it no longer reaches one of them is a sample that
/// stopped covering the family it was picked for.
const MUST_BE_REACHED: [&str; 12] = [
    symbol::MALLOC,
    symbol::HAS_EXCEPTION,
    symbol::UNHANDLED_EXCEPTION,
    symbol::TASK_SPAWN_RELEASING,
    symbol::AWAIT,
    symbol::CORO_CREATE,
    symbol::CORO_AWAIT,
    symbol::MUTEX_LOCK,
    symbol::STRING_FREE,
    symbol::JOIN_BEGIN,
    symbol::WEAK_UPGRADE,
    symbol::PRINTF_S,
];

/// How many catalogued symbols the corpus must reach. A sample that stops
/// declaring a family it was chosen for, or a table row renamed out from under
/// a call site, lowers this — the count is the coverage the corpus was built
/// for, not a property the scan proves by itself.
const REACHED_FLOOR: usize = 50;

/// One `declare` of a module.
#[derive(Debug, PartialEq, Eq)]
struct Declared {
    /// The return type as the textual IR spells it.
    ret: String,
    symbol: String,
    /// Each parameter's type, with its attributes stripped.
    params: Vec<String>,
}

/// Every `declare` in `ir`, in module order.
fn declarations(ir: &str) -> Vec<Declared> {
    ir.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("declare ")?;
            let at = rest.find('@')?;
            // The return type is the last token before the symbol: the ones
            // ahead of it are return-position attributes.
            let ret = rest[..at].split_whitespace().last()?.to_owned();
            let after = &rest[at + 1..];
            let open = after.find('(')?;
            let close = after[open..].find(')')? + open;
            let params = after[open + 1..close]
                .split(',')
                .filter_map(|param| param.split_whitespace().next())
                .filter(|ty| *ty != "...")
                .map(str::to_owned)
                .collect();
            Some(Declared {
                ret,
                symbol: after[..open].trim_matches('"').to_owned(),
                params,
            })
        })
        .collect()
}

/// The textual type a row's parameter is declared with.
fn param_ty(ty: ParamTy) -> &'static str {
    match ty {
        ParamTy::Ptr => "ptr",
        ParamTy::I32 => "i32",
        ParamTy::I64 => "i64",
        ParamTy::F64 => "double",
    }
}

/// The textual type a row's return is declared with.
fn return_ty(ty: ReturnTy) -> &'static str {
    match ty {
        ReturnTy::Void => "void",
        ReturnTy::Ptr => "ptr",
        ReturnTy::I32 => "i32",
        ReturnTy::I64 => "i64",
        ReturnTy::Bool => "i1",
    }
}

/// Every catalogued symbol the corpus declares, with the sample that declared
/// it — so a disagreement names the program a reader can reproduce it with.
fn catalogued_declarations() -> Vec<(String, &'static str, Declared)> {
    let mut found = Vec::new();
    for sample in CORPUS {
        let ir = raw_ir(sample);
        for declared in declarations(&ir) {
            if def_for_symbol(&declared.symbol).is_some() {
                found.push((declared.symbol.clone(), sample, declared));
            }
        }
    }
    found
}

/// The declaration and the row agree on the return type and on every parameter.
#[test]
fn test_every_declared_runtime_symbol_matches_its_catalogue_row() {
    let mut disagreements = Vec::new();
    for (symbol, sample, declared) in catalogued_declarations() {
        let row = def_for_symbol(&symbol).expect("kept only catalogued symbols");
        let want_ret = return_ty(row.ret);
        let want_params: Vec<&str> = row.params.iter().map(|p| param_ty(*p)).collect();
        let got_params: Vec<&str> = declared.params.iter().map(String::as_str).collect();
        if declared.ret != want_ret || got_params != want_params {
            disagreements.push(format!(
                "{symbol}: row says `{want_ret} ({})`, `{sample}` declares `{} ({})`",
                want_params.join(", "),
                declared.ret,
                got_params.join(", "),
            ));
        }
    }
    assert!(
        disagreements.is_empty(),
        "a declaration drifted from its catalogue row:\n{}",
        disagreements.join("\n")
    );
}

/// The scan is not passing over an empty set of declarations.
#[test]
fn test_the_corpus_reaches_every_runtime_family() {
    let reached: BTreeSet<String> = catalogued_declarations()
        .into_iter()
        .map(|(symbol, _, _)| symbol)
        .collect();
    let missing: Vec<&str> = MUST_BE_REACHED
        .into_iter()
        .filter(|symbol| !reached.contains(*symbol))
        .collect();
    assert!(
        missing.is_empty(),
        "the corpus reaches none of {missing:?}; it reached {reached:?}"
    );
    assert!(
        reached.len() >= REACHED_FLOOR,
        "the corpus declares {} catalogued symbols, under the {REACHED_FLOOR} it is \
         built to reach: {reached:?}",
        reached.len()
    );
}
