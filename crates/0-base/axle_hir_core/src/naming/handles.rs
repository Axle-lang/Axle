//! The compiler-recognised method names of stdlib handle classes.
//!
//! # Pipeline role
//!
//! These are not ordinary method names: the compiler matches each by spelling,
//! because what the operation does to ownership or to a pending exception is
//! something no signature states — so each is a contract with the runtime
//! rather than a string a library chose. A rename on one side only goes quiet:
//! the matcher stops firing and the site lowers as an ordinary call.
//!
//! # Entry / exit invariants
//!
//! Re-exported from the parent by name, so every caller reaches each of them
//! through `naming`; nothing names this module directly.

use super::{FUTURE_TYPE_NAME, THREAD_TYPE_NAME};

/// The trait name the language reserves for a releasable resource, and the
/// method name its contract reserves for the release.
///
/// Reserved, the way `AutoCloseable` is in Java: a `Closeable` must be released
/// before its binding leaves scope (E0511), and a stdlib handle class gets its
/// scope-exit teardown from the same pair. Pinned against the declaration by
/// `the_reserved_closeable_contract_is_declared_as_written` in
/// `axle_stdlib/tests/ffi_symbols.rs`.
pub const CLOSEABLE_TRAIT_NAME: &str = "Closeable";

/// The method name [`CLOSEABLE_TRAIT_NAME`]'s contract reserves for the
/// release. See that constant for why the pair is reserved and what pins it.
pub const CLOSEABLE_RELEASE_METHOD: &str = "close";

/// The method name a stdlib **handle class** reserves for handing its
/// boxed value back — the `Box` address the instance *is*.
///
/// Distinct from [`CLOSEABLE_RELEASE_METHOD`]: `close()` releases the
/// *resource*, is idempotent, and source calls it. This one releases the
/// *boxed value*, is not idempotent — `handles::release` reconstructs a
/// `Box` — and is stamped exactly once, on the sole owner, by
/// `hir_passes::drop_insertion`. Folding the two would make a second `close()`
/// a double free. The `__` prefix keeps it off the surface a program can name.
pub const HANDLE_RELEASE_METHOD: &str = "__release";

/// The method a stdlib handle class declares to hand its box address out as
/// a bare `i64` (`SocketInputStream.rawHandle()`).
///
/// Past this call the address is a number nothing in the HIR follows, and a
/// `Wire` built from one outlives its binding. `drop_insertion` therefore
/// withholds the scope-exit release of a handle whose address is read out here:
/// releasing it would free a box a reader still names by number.
pub const HANDLE_RAW_INDEX_METHOD: &str = "rawHandle";

/// The method a [`THREAD_TYPE_NAME`] instance reserves for consuming the
/// platform thread it owns.
///
/// `join(self) : void` declares only `! IllegalStateException`, the runtime's
/// own refusal, yet the runtime re-stashes onto the joining thread whatever the
/// body threw — a class no declaration can name — so `may_throw::compute` seeds
/// on this verb rather than reading the declared set as the whole answer. A
/// one-sided rename leaves every `t.join()`'s poll resting on that declaration;
/// `the_reserved_thread_join_verb_is_declared_as_written` in
/// `axle_stdlib/tests/ffi_symbols.rs` holds the pair.
pub const THREAD_JOIN_METHOD: &str = "join";

/// The method a `Future<T>` carries for bounding the wait on its backing.
///
/// The compiler lowers a call to it into
/// `HirAwaitTimeout`, not an ordinary method call.
pub const TIMEOUT_METHOD: &str = "timeout";

/// The `std/sys` native that answers the instant a wait bounded by
/// [`TIMEOUT_METHOD`] ends at. Its reserved name keeps it out of user code.
pub const DEADLINE_FN: &str = "__deadline";

/// The non-consuming liveness peek, carried by `Future<T>` and by the `Thread`
/// class.
///
/// It answers whether a handle is alive, not whether it is ready: the machine
/// machine's re-entry guard is the other question, and the two disagree on a
/// handle this carrier's table does not hold.
pub const IS_ALIVE_METHOD: &str = "isAlive";

/// The static [`THREAD_TYPE_NAME`] carries for launching a named function on a
/// platform thread.
///
/// The static is the compiler's, not the class's: the stdlib declares no
/// static on `Thread` (its `run` is the instance method starting a thread
/// [`THREAD_CREATE_METHOD`] prepared), and
/// `axle_sema_lowering::hir_builder::expr::dispatch::calls::thread_call` lowers the
/// launch into the spawn node `spawn f(args)` mints.
pub const THREAD_RUN_METHOD: &str = "run";

/// The static [`THREAD_TYPE_NAME`] carries for preparing a named function on a
/// platform thread without starting it — the thread runs at its handle's
/// [`THREAD_RUN_METHOD`].
pub const THREAD_CREATE_METHOD: &str = "create";

/// The static [`FUTURE_TYPE_NAME`] carries for joining an array of futures
/// into one storable `Future<T[]>`.
pub const FUTURE_ALL_METHOD: &str = "all";

/// A static the compiler lowers itself: no native and no Axle body stand behind
/// it, so no stdlib export describes it either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompilerStatic {
    /// The class the static is spelled on (`Thread`).
    pub receiver: &'static str,
    /// Its name after the `::` (`run`).
    pub method: &'static str,
    /// Its parameters, as an editor offers them.
    pub params: &'static [&'static str],
    /// The one line an editor shows for it.
    pub doc: &'static str,
}

/// Every static the compiler lowers itself — the declaration a tool reads where
/// a stdlib export would stand for any other static, so completion offers these
/// beside the class's exported ones.
pub const COMPILER_STATICS: &[CompilerStatic] = &[
    CompilerStatic {
        receiver: THREAD_TYPE_NAME,
        method: THREAD_RUN_METHOD,
        params: &["entry", "args"],
        doc: "Thread::run(entry, args…) — run a named function on a platform thread of its own",
    },
    CompilerStatic {
        receiver: THREAD_TYPE_NAME,
        method: THREAD_CREATE_METHOD,
        params: &["entry", "args"],
        doc: "Thread::create(entry, args…) — prepare a platform thread; t.run() starts it",
    },
    CompilerStatic {
        receiver: FUTURE_TYPE_NAME,
        method: FUTURE_ALL_METHOD,
        params: &["futures"],
        doc: "Future::all(futures) — join a Future<T>[] into one storable Future<T[]>",
    },
];
