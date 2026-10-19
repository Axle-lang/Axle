//! The stack substrate of the stackful task model: a stack reserved, committed
//! at the top, and grown by the pages it actually touches.
//!
//! A task runs on its own stack, so the carrier that hosts it can suspend it
//! mid-frame and resume it later. Two halves make that work, and they meet here:
//!
//! * **the stack** — [`block::Stack`] reserves its address space up front and
//!   [`grow`] commits pages as the task descends, so the resident set follows
//!   the depth reached rather than the depth allowed;
//! * **the switch** — [`switch`] swaps the callee-saved registers between two
//!   [`switch::TaskContext`]s, a record it defines and nothing above it shapes,
//!   and it knows nothing about a task being
//!   fresh: [`block::Stack::prepare_resume`] lays a resume frame whose shape the
//!   restore sequence already consumes.
//!
//! [`pool::StackPool`] keeps the idle stacks of one carrier behind, so a
//! spawn/join loop reuses a mapping instead of re-mapping one per task.
//!
//! Invariants the whole folder rests on:
//!
//! * a [`block::Stack`] owns its address range exclusively, so a fault address
//!   names at most one task;
//! * the bottom page of a reservation is never committed — it is the guard that
//!   turns a spent stack into a diagnostic instead of a write into the
//!   neighbouring mapping;
//! * the switch interprets one field of a [`switch::TaskContext`], the
//!   activation-stack marker, and restores the rest, so anything that lays a
//!   context must lay exactly what [`switch`] expects;
//! * nothing in this folder names a task: the task layer embeds a context and a
//!   [`block::Stack`], and the dependency runs one way, downward.

pub mod block;
pub mod grow;
pub mod pool;
pub mod switch;
