//! What a call is and does: the callable a site resolves to, the effect facts
//! sema stamps on it, how its arguments reach memory, the cleanup an exception
//! edge replays, what a closure captures, which function a value stands for, and where
//! another task may run.

pub mod arg_mem;
pub mod argument_reach;
pub mod call_effect;
pub mod call_target;
pub mod closure;
pub mod function_value;
pub mod hand_off;
pub mod unwind_edge;
