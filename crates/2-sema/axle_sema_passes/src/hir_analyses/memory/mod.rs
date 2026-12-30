//! Where an object lives and when it is released — the tier an allocation
//! lands in, the shape of a constructor, the aliasing of a `Shared<T>`.
//!
//! A fact here feeds `drop_insertion`, the allocator tiers, or codegen's
//! teardown: whether every field was initialised before a throw, whether a
//! pointer's address escaped, whether a class's objects ever cross a thread,
//! whether a local's buffer was re-bound.

pub(crate) mod abandoned_release;
pub(crate) mod address_taken;
pub(crate) mod alloc_routing;
pub(crate) mod ctor_base;
pub(crate) mod ctor_init;
pub(crate) mod ctor_reads;
pub(crate) mod enum_teardown;
pub(crate) mod ffi_string_ownership;
pub(crate) mod join_release;
pub(crate) mod launch_result;
pub(crate) mod loop_arena_scope;
pub(crate) mod monitor_exclusion;
pub(crate) mod object_sharing;
pub(crate) mod returns_owned_string;
pub(crate) mod shared_weak_usage;
pub(crate) mod string_accumulator;
pub(crate) mod thread_locality;
pub(crate) mod thread_result_release;
pub(crate) mod zero_init;

/// The call verdicts `drop_insertion` owns, for the analyses that read them
/// ahead of its walks: a reader resolves no callee on its own.
pub(crate) use crate::hir_passes::memory::drop_insertion::{CalleeReturns, ProgramCallees};

pub(in crate::hir_analyses) mod array_count_check_downgrade;
