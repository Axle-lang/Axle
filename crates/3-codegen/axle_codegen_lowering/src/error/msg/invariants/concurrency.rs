//! Invariants of the lowerings that move a body off its own stack: closures,
//! coroutines, `spawn` / `await` / join, and the unwind edge.
//!
//! What these share is a *frame* — an environment, a coroutine frame, a spawn
//! argument struct — laid out by a sema pass and addressed by field index in
//! codegen. Two layouts that drift name different fields under one index, so
//! an out-of-range index is refused rather than clamped: the store would land
//! on a neighbouring field of a frame another thread is reading.
//!
//! The guard-fold messages are the other half. A pending-status test and a
//! post-call exception poll are both reads of a runtime call's return, so
//! neither condition can be constant. One that folds says the call stopped
//! being a call — and the guard it was protecting is gone from the binary.

use std::fmt::Debug;

use axle_hir_core::positions::FieldIndex;

/// A closure environment was stamped with the `Shared` tier, which Stage 1
/// never emits (a refcounted environment is a later stage).
pub const UNSUPPORTED_CLOSURE_SHARED_ENV: &str =
    "internal: a closure environment carries the Shared tier — Stage 1 emits only Stack / Heap";
/// An `EnvCapture` / `DropClosureEnv` was lowered outside an active
/// closure body — sema mints these only inside a hoisted closure body /
/// for a registered closure binding.
pub const ENV_CAPTURE_OUTSIDE_CLOSURE: &str =
    "internal: closure environment access outside a closure context — sema stamps EnvCapture \
     only inside a hoisted closure body";

/// A `CoroCreate` names the resume function of the machine it starts. A module
/// that does not hold that function was lowered from a program machine lowering
/// left half written.
pub const CORO_CREATE_WITHOUT_ITS_MACHINE: &str =
    "internal: a CoroCreate names a resume function the module does not hold";

/// The frame-drop table found no byte offset for an owned frame field index:
/// the index is out of range for the LLVM frame struct, so sema's machine-frame
/// layout and codegen's have drifted. Distinct from
/// [`CORO_CREATE_WITHOUT_ITS_MACHINE`], which marks the whole coroutine lowering as
/// unwired rather than a bad field index.
pub const CORO_FRAME_DROP_FIELD_OUT_OF_RANGE: &str =
    "coro_create: owned frame-field index out of range for the frame struct — \
     sema and codegen frame layouts have drifted";

/// An owned frame field resolved to byte offset 0 — the coroutine state word.
/// A release descriptor naming it would free the state as if it were a payload
/// on every teardown, so the entry is refused rather than emitted.
pub const CORO_FRAME_DROP_FIELD_IS_STATE_WORD: &str =
    "coro_create: an owned frame field resolves to the state word's offset — \
     sema's machine-frame layout has an owned field at index 0";

/// The teardown descriptor's entries could not be assembled into one constant
/// array — an entry's struct type and the array's element type disagree.
pub const CORO_FRAME_DROP_TABLE_NOT_CONSTANT: &str =
    "coro_create: the frame-drop descriptor entries do not form a constant array";

/// Two entries name the same frame field. Sema deduplicates each list against
/// itself but not across `frame_drops` and `frame_array_drops`, so a slot
/// owned both ways would be released twice on every teardown. The descriptor is
/// refused rather than emitted with the double entry.
pub fn coro_frame_drop_duplicate_field(field: FieldIndex) -> String {
    format!(
        "coro_create: frame field {field} is released by two teardown entries — \
         the value and array drop lists overlap"
    )
}

/// The descriptor entry the target lays out is not the one the runtime walks
/// (`FRAME_DROP_*`), so a teardown would read the wrong bytes.
pub const CORO_FRAME_DROP_ENTRY_LAYOUT_DRIFT: &str =
    "coro_create: the frame-drop descriptor entry does not match the runtime's \
     FRAME_DROP_* stride and field offsets";

/// A catch clause carried a `frame_field` stamp (its binding was promoted
/// to the coroutine frame by machine lowering) but the enclosing function
/// has no machine frame — the two must agree, since only a resume
/// function has a frame to store the caught exception into.
pub const CATCH_FRAME_FIELD_OUTSIDE_A_MACHINE: &str =
    "catch binding stamped with a frame field, but the enclosing function has no \
     machine frame — sema's machine lowering and codegen have drifted";

/// `guard_split` folds a guard whose condition is the constant `false`. The
/// join step's status is the return of a runtime call, so its
/// pending-comparison is never constant — a fold here means the step stopped
/// being a call.
pub const JOIN_STEP_GUARD_FOLDED: &str =
    "internal: the join step's pending guard folded to a constant";

/// The same fold, for the post-call poll: its condition is a runtime call's
/// return, so a constant there means the call stopped being one.
pub const POST_CALL_GUARD_FOLDED: &str =
    "internal: the post-call exception poll folded to a constant guard";

/// `join_create`'s `{ state, children, count }` frame struct must have a
/// compile-time size (all three fields are fixed-width scalars) — an
/// unsized `size_of` here is a struct-layout invariant break upstream.
pub const JOIN_FRAME_NO_SIZE: &str = "internal: join frame struct has no computable size";

/// The unwind path's `return undef` propagation reached a function
/// returning a scalable vector (ARM SVE) — a return type no Axle function
/// has. Emitting an `undef` of it would make the unwind edge depend on an
/// unsupported target, so the terminator refuses instead.
pub const UNWIND_SCALABLE_VECTOR_RETURN: &str =
    "unwind terminator: function returns an unsupported scalable vector type";

pub const AWAIT_HANDLE_NOT_INT: &str =
    "internal: await/join handle lowered to a non-integer LLVM value — \
     concurrency handles are i64 by ABI contract; sema ↔ codegen type drift";
pub const CANCEL_HANDLE_NOT_INT: &str =
    "internal: cancelled task handle lowered to a non-integer LLVM value —      concurrency handles are i64 by ABI contract; sema ↔ codegen type drift";
pub const AWAIT_COMPOSITE_NO_SIZEOF: &str = "await composite result has no computable size_of";
pub const SPAWN_ARGS_NO_SIZE: &str = "spawn args struct has no computable size";
pub const CORO_FRAME_NO_SIZE: &str = "coroutine frame struct has no computable size";
pub const SPAWN_RETURN_NO_SIZEOF: &str = "spawn return composite has no computable size_of";
/// The thunk unpacked fewer values than the coroutine it launches takes.
pub const SPAWN_THUNK_ARGS_SHORTER_THAN_TARGET: &str =
    "spawn thunk: the args block unpacked fewer values than the launched \
     coroutine takes — the spawn args plan and its argument list drifted";
/// The spawn thunk's composite box path found `result == None` — the
/// target returned void, yet the HIR result type is composite. Distinct
/// from [`SPAWN_RETURN_NO_SIZEOF`] (a composite type with no static
/// size): here the returned value itself is absent. Sema's machine
/// return-type gate (E0729) should prevent a void target carrying a
/// composite handle type.
pub const SPAWN_COMPOSITE_RESULT_NONE: &str =
    "spawn thunk: composite result is None on the box path — target returned \
     void but the HIR type is composite; sema's launch return-type gate (E0729) \
     should prevent this";

/// `widen_value_to_i64` (spawn thunk return widening) was handed a result type
/// the uniform `i64` slot carries no encoding for.
///
/// The type is the whole of it: the encoding is a projection of `HirType` alone
/// (`concurrency::abi64_map`), so the lowered value's own shape plays no part in
/// the refusal and naming it would name the same thing at every site.
pub fn spawn_widen_value_unmatched(fut_ty: impl Debug) -> String {
    format!(
        "spawn thunk: widen_value_to_i64 has no i64 encoding for the result \
         type {:?}",
        fut_ty
    )
}
