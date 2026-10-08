//! The task half of the stackful model: what the runtime knows about a task
//! besides the stack it runs on.
//!
//! A task is a stack ([`crate::stack`]) plus the state that outlives any one
//! switch into it — its saved [`tcb::TaskContext`], its parked exception state and
//! the identity a diagnostic names. [`tcb::TaskControlBlock`] is the whole of
//! that, and [`tcb::TaskControlBlock::prepare`] is what turns a reserved stack
//! into something the switch can enter.
//!
//! This module owns no scheduler and no carrier: which task runs next, on which
//! thread, and what wakes it are the scheduler's questions, and it holds the
//! blocks it runs. What lives here is only what a block cannot answer for
//! itself — the binding of "the task this thread is inside", which the fault
//! path needs and which therefore cannot be a registry lookup.

pub mod context_state;
pub mod fault;
pub mod tcb;
