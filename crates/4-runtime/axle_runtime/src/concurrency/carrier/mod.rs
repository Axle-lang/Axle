//! The carrier — the thread-side loop that runs stackful tasks.
//!
//! A task owns a stack and suspends by saving registers into its [`TaskContext`];
//! something has to switch back into it. That is the carrier: one per thread,
//! holding the context a task hands back, its idle stacks, and the tasks it spawned.
//!
//! # One verb, two sides of the switch
//!
//! [`axle_await`] is what a program calls, and the thread it is called on
//! decides which side answers. A frame running on a task's own stack parks:
//! [`crate::task_side`] owns that route. A frame running on the thread's own
//! stack has no context to park, so it drives the loop in place until the handle
//! resolves; it is the carrier of every task it runs, which is what leaves
//! `main` a carrier without the runtime taking the entry point over — `main`
//! calls `axle_await`.
//!
//! The two nest with no second mechanism. A task that awaits a task parks like
//! any other; a task that reaches the coroutine engine's own wait
//! (`axle_coro_await`, `axle_coro_wait_until`) parks the same way — on the handle,
//! and on the deadline for `wait_until` — so no loop ever runs on a task's stack.
//!
//! # A task is entered only from the loop
//!
//! `RESUMING` is what chooses the machine a pending handle parks, so a task
//! entered under an enclosing coroutine's id would have the task's own
//! `axle_coro_is_done` park that machine on a handle it never awaited. A task
//! therefore carries its own `RESUMING` / `PARK_DEP` on its block, traded with
//! the thread's cells at the switch — zero for a fresh task, its own machine id
//! for one resumed mid-resume — so [`step::run_one_task`], called only by
//! [`run_step`], is entered under the task's state and not the enclosure's
//! ([`crate::task::context_state::ContextState`]).
//!
//! # The block leaves the table while its task runs
//!
//! The context the switch is suspended in must not be reachable through any
//! `&mut` the task can take, and a task takes one on every call into the
//! runtime: [`LazySlot::with`](crate::lazy_slot::LazySlot) hands out a `&mut`
//! over the table, the table owns every block, and a `&mut` over the table
//! therefore covers the block whose context is live — which invalidates the
//! pointer the switch is suspended in, silently, under an optimiser that trusts
//! the aliasing rule. So the carrier takes the [`Box`] out and holds it for the
//! whole time the task is on its stack, and the table gets it back when the
//! task parks or finishes.
//!
//! The window is one task wide on one thread: no other task of *this* carrier
//! runs while this one does, because the only loop that runs one is the carrier
//! frame below it, suspended in the switch. A second carrier is
//! a second thread with its own table and its own window; what it never does is
//! touch this table, so the rule holds thread by thread rather than process by
//! process.
//!
//! # A task minted here may run there
//!
//! A carrier mints the handle and owns its row; it may then hand the block to
//! [`crate::injector`] for a peer to run, keeping a marker row
//! ([`TaskEntry::OnLoan`](crate::task_table::TaskEntry::OnLoan)) where the block
//! was. The peer is a **borrower**: it runs the task against its own table, and
//! at the end it posts the result to the owner's inbox
//! ([`crate::loan`]) rather than writing a row of a table it does not own. The
//! dispatch happens inside [`axle_task_spawn`], so neither the spawn site nor
//! the generated code knows of it.
//!
//! One limit is deliberate. A borrowed task that **parks** stays in the
//! borrower's table, because everything that can wake it — a timer, an armed fd,
//! a handoff slot, a channel — is the borrower's; see [`crate::settle`]. What
//! makes that limit survivable is that a wake **carries**: a waiter names the
//! inbox of the thread that parked it, and the primitive that fires on another
//! carrier posts the wake there
//! ([`crate::thread::wake_task_homed`]), so a task parked anywhere is reachable
//! from anywhere, and a finished task's result comes home as a loan. A spawn from inside a task distributes like any other, on the same
//! mechanism: the await parks on the handle, and the handle is resolved wherever
//! the block ended up.
//!
//! # The arena, the exception state and the scheduler travel
//!
//! They belong to whoever runs, not to the thread it happens to run on, so every
//! switch parks one context's arena and its state and installs the other's —
//! see [`crate::arena::slot`] and [`crate::task::context_state::ContextState`],
//! the one value both sides of the switch trade. A carrier frame is a context
//! like any other: [`switch_in`] puts its slot on the throwaway context it offers
//! the task as a way back, so a task that parks or finishes restores the arena
//! of the frame that drove it rather than a fresh one, and
//! [`step::run_one_task`] hands a finished task's own back.
//!
//! # Files
//!
//! [`step`] is the loop and the switch into a task, [`spawn`] mints one with a
//! stack of its own and [`launch`] one whose body is a state machine,
//! [`drive`] is every consuming wait on a handle — `await`, and the coroutine
//! engine's `axle_coro_await` / `axle_coro_wait_until` — from either side of the
//! switch, and [`drain`] is what a step takes off this carrier's inbox.
//!
//! [`serve`] is the loop a peer runs, handed to the registry by the first spawn
//! rather than named by it. Three more files of the folder are crate-level
//! modules of their own, wired in `lib.rs`: [`crate::carrier_id`] (which
//! carrier), [`crate::carrier_registry`] (which carriers exist) and
//! [`crate::carrier_deference`] (which carrier a published task is for).

mod drain;
mod drive;
mod launch;
mod serve;
mod spawn;
mod step;

#[cfg(test)]
mod launch_tests;
#[cfg(test)]
mod tests;

/// Named here for the runtime's own tests, which drive a drain on its own.
#[cfg(test)]
pub(crate) use drain::settle_round;
pub use drive::axle_await;
#[cfg(test)]
pub(crate) use drive::{axle_coro_await, axle_coro_wait_until};
pub(crate) use drive::{drive_until, frame_has_work};
/// Named here for the runtime's own tests; programs reach the symbols through
/// the linker, by their `#[no_mangle]` names.
#[cfg(test)]
pub(crate) use launch::axle_coro_launch;
pub(crate) use spawn::arm_once;
#[cfg(test)]
pub(crate) use spawn::{axle_task_spawn, axle_task_spawn_releasing};
pub(crate) use step::run_step;
