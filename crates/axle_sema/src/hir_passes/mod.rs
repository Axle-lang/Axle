//! HIR-mutating passes — phase 2 transforms that fold constants,
//! promote stack allocations, inline trivial helpers, classify
//! parameter / local slot kinds. Each pass mutates the `HirProgram`
//! in place and runs after the lower / sema-check phase.

pub mod abs_idiom;
pub mod array_idioms;
pub mod auto_vectorize;
pub mod const_fold;
pub mod cse;
pub mod dce;
pub mod drop_insertion;
pub mod escape;
pub mod inline_trivial;
pub mod licm;
pub mod monotonic_break;
pub mod peephole;
pub mod pipeline;
pub mod refcount_balance;
pub mod return_widening;
pub mod self_tail_call;
pub mod slot_class;
pub mod strength_reduce;
pub mod uninit_alloc;
