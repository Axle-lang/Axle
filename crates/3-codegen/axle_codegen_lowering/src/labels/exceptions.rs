//! Labels of throwing, the post-call unwind probe, failure transport and try/catch dispatch.

// ── Memory ───────────────────────────────────────────────────────────────────
pub const LL_FREE_CALL: &str = "free.call";
pub const LL_THROW_CALL: &str = "throw.call";
pub const LL_THROW_MSG: &str = "throw.msg";
/// Call site freeing a caught exception object at a catch handler exit that
/// abandons it — its normal-completion edge, an abrupt `return` / `break` /
/// `continue`, or a `throw` that leaves it (`axle_exception_free`).
pub const LL_EXCEPTION_FREE_CALL: &str = "exc.free.call";

// ── post-call unwind probe (after a may-throw call returns) ─────────────────
pub const LL_POST_CALL_UNWIND: &str = "post_call.unwind";
pub const LL_POST_CALL_CONT: &str = "post_call.cont";
/// Result of `axle_has_exception()` — the i1 the post-call unwind/continue
/// branch tests, and the one a spawn thunk tests before boxing or releasing a
/// result a raising target left undefined.
pub const LL_HAS_EXCEPTION_CALL: &str = "has_exception.call";
/// Result of `axle_current_exception_class_id()` — the class id read
/// (non-clearing) before taking the exception into SSA.
pub const LL_CLASS_ID_LOAD_CALL: &str = "class_id.call";
/// Result of `axle_take_exception()` — the exception pointer taken out
/// of the runtime thread-local (clears both slots).
pub const LL_TAKE_EXCEPTION_CALL: &str = "take_exception.call";

// ── failure transport (`{ i64 tag, T }` in a fallible signature) ────────────
/// The tag field of a tagged return — field 0, `0` for a result and non-zero
/// when a failure left the callee.
pub const LL_FAIL_TAG: &str = "fail.tag";
/// The result field of a tagged return — field 1, undefined on the failure
/// path.
pub const LL_FAIL_VALUE: &str = "fail.value";
/// The failure record a fallible callee writes its payload into, owned by its
/// caller. One slot per calling function that was handed none of its own to
/// forward.
pub const LL_FAIL_RECORD: &str = "fail.record";
/// The payload field of a failure record.
pub const LL_FAIL_PAYLOAD: &str = "fail.payload";
/// The class-id field of a failure record.
pub const LL_FAIL_CLASS: &str = "fail.class";
/// The `tag != 0` test a site that reads the tag branches on, in place of the
/// runtime slot probe.
pub const LL_FAIL_GUARD: &str = "fail.guard";

// ── try / catch — compile-time class match ──────────────────────────────────
pub const LL_TRY_VALUE: &str = "try.value";
pub const LL_TRY_CLASS: &str = "try.class";
pub const LL_TRY_DISPATCH: &str = "try.dispatch";
pub const LL_TRY_RETHROW: &str = "try.rethrow";
pub const LL_TRY_FINALLY: &str = "try.finally";
pub const LL_TRY_EXIT: &str = "try.exit";
pub const LL_TRY_VALUE_LOAD: &str = "try.value.load";
pub const LL_TRY_CLASS_LOAD: &str = "try.class.load";
/// The slot naming which raising site's exit release an in-flight exception owes
/// when it leaves the frame.
pub const LL_TRY_EXIT_RELEASE: &str = "try.exit_release";
/// The load of the exit-release selector at the rethrow tail.
pub const LL_TRY_EXIT_RELEASE_LOAD: &str = "try.exit_release.load";
/// Where the paths of the exit release meet again before the exception leaves.
pub const LL_TRY_EXIT_RELEASE_JOIN: &str = "try.exit_release.join";

/// Base name of the blocks running a registered site's cleanups.
pub const LL_TRY_EXIT_RELEASE_SITE: &str = "try.exit_release.site";

/// The block running the cleanups of the site whose exit-release selector is
/// `selector`; named by selector so the IR reads the same whichever scope adopted
/// the list.
pub fn ll_try_exit_release_site(selector: u32) -> String {
    format!("{LL_TRY_EXIT_RELEASE_SITE}.{selector}")
}

pub fn ll_try_handler(i: usize) -> String {
    format!("try.handler.{}", i)
}
pub fn ll_try_dispatch_next(i: usize) -> String {
    format!("try.dispatch.next.{}", i)
}
/// Sub-indexed compare for the `j`-th id in catch `i`'s id set
/// (subclasses of the declared catch type). Both indices are in the name so a
/// chain of `icmp eq` + `or` does not share a base SSA name across
/// instructions in the same block.
pub fn ll_try_dispatch_cmp_sub(i: usize, j: usize) -> String {
    format!("try.dispatch.cmp.{}.{}", i, j)
}
/// Reduction node for the `j`-th `or` in catch `i`'s id chain.
pub fn ll_try_dispatch_or(i: usize, j: usize) -> String {
    format!("try.dispatch.or.{}.{}", i, j)
}
