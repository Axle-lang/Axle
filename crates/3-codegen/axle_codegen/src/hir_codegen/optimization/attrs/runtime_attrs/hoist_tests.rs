//! What LLVM's `-O2` pipeline concludes from a row, asked of its output.
//!
//! `plan`'s suite holds each row to the table and to the declaration. These
//! hold a row to what the optimiser *does* with it, for the one fault a row can
//! cause that no column comparison sees: a summary that reads as "nothing in
//! this loop can change the answer" lets LICM lift a poll out of the loop that
//! exists to repeat it. Each test builds `fn spin() { while (poll()) {} }`
//! around one catalogued symbol, runs the real pipeline, and asks whether the
//! call still sits in a block the loop branches back to.

use axle_common::abi::symbol as sym;
use axle_common::IntBits;

use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Context};
use axle_codegen_kernel::machine;

use super::plan::apply;

/// The spinning function every fixture defines.
const SPIN_FN: &str = "spin";

/// What the polled symbol is handed.
#[derive(Debug, Clone, Copy)]
enum Polled {
    /// `(i64 handle) -> i1` — the shape of the task-table peeks.
    ByHandle,
    /// `() -> i1` — the shape of the exception poll.
    Nullary,
}

/// `fn spin(h : i64) { while (poll(…)) {} }`, with `poll` declared and
/// attributed through [`apply`], run through LLVM's `default<O2>`. Returns the
/// optimised module's IR.
fn optimised_spin_on(poll: &str, polled: Polled) -> String {
    let ctx = Context::new();
    let module = ctx.open_module("spin");
    let i64_ty = ctx.types().int(IntBits::B64);
    let poll_params = match polled {
        Polled::ByHandle => FnParams::new().and(i64_ty),
        Polled::Nullary => FnParams::new(),
    };
    let poll_fn = module.declare_function(poll, poll_params.fn_type(ctx.types().bool()), None);
    apply(ctx.types(), poll, poll_fn)
        .expect("the row must apply to the signature it is declared with");
    let spin = module.declare_function(
        SPIN_FN,
        FnParams::new().and(i64_ty).fn_type_void(ctx.types()),
        None,
    );

    let builder = ctx.open_builder();
    let ir = builder.ir();
    let entry = ir.append_in(spin, "entry");
    let header = ir.append_in(spin, "spin.header");
    let exit = ir.append_in(spin, "spin.exit");
    ir.position(entry);
    ir.br(header).expect("the entry falls into the loop");
    ir.position(header);
    let handle = spin
        .param(0)
        .and_then(|v| v.as_int())
        .expect("spin takes an i64 handle");
    let args = match polled {
        Polled::ByHandle => CallArgs::new().and(handle),
        Polled::Nullary => CallArgs::new(),
    };
    let site = ir.call(poll_fn, &args, "poll").expect("the poll call");
    let answer = downcast::call_site_basic(site)
        .and_then(|v| v.as_int())
        .expect("the poll answers an i1");
    ir.cond_br(Cond::assume(answer), header, exit)
        .expect("the loop's back edge");
    ir.position(exit);
    ir.ret(None).expect("a void return");
    module.verify().expect("the spin fixture verifies");

    let host = machine::build_machine(
        machine::host_triple(),
        "generic",
        "",
        machine::OptLevel::None,
        machine::DEFAULT_RELOC,
    )
    .expect("the host triple must yield a machine");
    machine::run_pipeline(&module, &host, machine::PassPipeline::plain("default<O2>"))
        .expect("the O2 pipeline runs");
    module.ir_text()
}

/// One block of a printed function: its label, the `; preds =` list LLVM
/// prints beside it, and whether it calls the callee asked about.
struct PrintedBlock {
    label: String,
    preds: Vec<String>,
    calls: bool,
}

/// `function`'s blocks, in the order LLVM prints them.
fn printed_blocks(ir: &str, function: &str, callee: &str) -> Vec<PrintedBlock> {
    let header = format!("@{function}(");
    let call = format!("@{callee}(");
    let mut blocks: Vec<PrintedBlock> = Vec::new();
    let body = ir
        .lines()
        .skip_while(|line| !(line.starts_with("define") && line.contains(&header)))
        .skip(1)
        .take_while(|line| !line.starts_with('}'));
    for line in body {
        if line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            let (label, rest) = line.split_once(':').unwrap_or((line, ""));
            let preds = rest
                .split_once("preds =")
                .map(|(_, list)| {
                    list.split(',')
                        .map(|p| p.trim().trim_start_matches('%').to_string())
                        .collect()
                })
                .unwrap_or_default();
            blocks.push(PrintedBlock {
                label: label.trim().to_string(),
                preds,
                calls: false,
            });
            continue;
        }
        // An unlabelled entry block prints its instructions with no label line.
        if blocks.is_empty() {
            blocks.push(PrintedBlock {
                label: String::new(),
                preds: Vec::new(),
                calls: false,
            });
        }
        if line.contains("call") && line.contains(&call) {
            if let Some(last) = blocks.last_mut() {
                last.calls = true;
            }
        }
    }
    blocks
}

/// Whether `callee` is called from a block that the same block or a later one
/// branches back to — the body of a loop, run on every turn. A call lifted to
/// the preheader runs once and answers `false`.
fn called_inside_a_loop(ir: &str, function: &str, callee: &str) -> bool {
    let blocks = printed_blocks(ir, function, callee);
    blocks.iter().enumerate().any(|(i, block)| {
        block.calls
            && block
                .preds
                .iter()
                .any(|pred| blocks.iter().skip(i).any(|later| &later.label == pred))
    })
}

/// `fn dead(n : i64) { allocator(n); }` with `allocator` declared and
/// attributed through [`apply`], run through `default<O2>`. Returns the
/// optimised module's IR.
fn optimised_dead_allocation(allocator: &str) -> String {
    let ctx = Context::new();
    let module = ctx.open_module("dead");
    let i64_ty = ctx.types().int(IntBits::B64);
    let allocator_fn = module.declare_function(
        allocator,
        FnParams::new().and(i64_ty).fn_type(ctx.types().pointer()),
        None,
    );
    apply(ctx.types(), allocator, allocator_fn)
        .expect("the row must apply to the signature it is declared with");
    let dead = module.declare_function(
        "dead",
        FnParams::new().and(i64_ty).fn_type_void(ctx.types()),
        None,
    );
    let builder = ctx.open_builder();
    let ir = builder.ir();
    ir.position(ir.append_in(dead, "entry"));
    let size = dead
        .param(0)
        .and_then(|v| v.as_int())
        .expect("dead takes an i64 size");
    ir.call(allocator_fn, &CallArgs::new().and(size), "block")
        .expect("the allocation call");
    ir.ret(None).expect("a void return");
    module
        .verify()
        .expect("the dead-allocation fixture verifies");

    let host = machine::build_machine(
        machine::host_triple(),
        "generic",
        "",
        machine::OptLevel::None,
        machine::DEFAULT_RELOC,
    )
    .expect("the host triple must yield a machine");
    machine::run_pipeline(&module, &host, machine::PassPipeline::plain("default<O2>"))
        .expect("the O2 pipeline runs");
    module.ir_text()
}

/// An allocation whose block nothing reads is deleted at `-O2`, which is the
/// consequence of marking the row with LLVM's integer `allockind`. Under the
/// inert string spelling the call stayed: LLVM never consulted it. The huge
/// tier is the probe because LLVM's library-function table knows `malloc` by
/// name and would delete that call whatever the row said.
#[test]
fn test_an_unused_huge_allocation_is_deleted_at_o2() {
    let ir = optimised_dead_allocation(sym::HUGE_ALLOC);
    let body: String = ir
        .lines()
        .skip_while(|line| !(line.starts_with("define") && line.contains("@dead(")))
        .take_while(|line| !line.starts_with('}'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !body.contains(&format!("@{}(", sym::HUGE_ALLOC)),
        "an unused allocation must be deleted; got:\n{ir}"
    );
}

/// The contrast: a freeing-capable helper with no allocator model keeps its
/// call even when the result is unused, so the deletion above comes from the
/// `allockind` marking and not from the probe.
#[test]
fn test_an_unused_call_without_the_allocator_model_is_kept_at_o2() {
    let ir = optimised_dead_allocation(sym::SHARED_ALLOC);
    assert!(
        ir.contains(&format!("@{}(", sym::SHARED_ALLOC)),
        "a call with no allocator model must survive; got:\n{ir}"
    );
}

/// **The spin-loop miscompile.** `while (t.isAlive()) {}` must ask the runtime
/// on every turn: the answer is state another thread writes, so the peek's
/// summary must not let LICM lift it out of a loop that writes nothing. With a
/// `read` summary it did, and the loop spun forever on its first answer.
#[test]
fn test_readiness_peeks_stay_inside_the_loop_polling_them_at_o2() {
    for peek in [sym::TASK_IS_ALIVE, sym::CORO_IS_DONE] {
        let ir = optimised_spin_on(peek, Polled::ByHandle);
        assert!(
            called_inside_a_loop(&ir, SPIN_FN, peek),
            "{peek} was lifted out of the loop polling it; got:\n{ir}"
        );
    }
}

/// The contrast that gives the test above its meaning: a row that truly
/// writes nothing a loop could change (`axle_has_exception`, a thread-local
/// slot only this thread writes) *is* lifted out of the same loop, so the probe
/// sees a hoist when there is one.
#[test]
fn test_a_read_only_poll_is_lifted_out_of_the_same_loop_at_o2() {
    let ir = optimised_spin_on(sym::HAS_EXCEPTION, Polled::Nullary);
    assert!(
        !called_inside_a_loop(&ir, SPIN_FN, sym::HAS_EXCEPTION),
        "a read-only poll in a loop that writes nothing is loop-invariant; got:\n{ir}"
    );
}
