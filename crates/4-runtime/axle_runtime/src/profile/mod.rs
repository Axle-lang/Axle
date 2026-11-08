//! Calling-context profiling — where a program's time and memory go, by the
//! path that got there.
//!
//! Entry: three hooks the compiler emits into a profiling build,
//! [`__axle_prof_enter`] and [`__axle_prof_exit`] around every function and
//! [`__axle_prof_catch`] where a handler takes control. Exit: a file naming
//! every call path the program took, with what each cost.
//!
//! # Why instrumentation and not sampling
//!
//! A sampler reads instruction pointers and needs something to turn them into
//! names. On this toolchain there is nothing: at `-O2` and above the optimiser
//! has folded most functions into their callers, so they have no symbol, and
//! the compiler emits no DWARF — deliberately, because a release binary is not
//! the place to carry a profiler's needs. `perf` also needs a kernel that
//! allows unprivileged sampling, which is not a given.
//!
//! The compiler, on the other hand, knows every function's name before the
//! optimiser touches anything. So the names come from it, and the hooks
//! survive inlining: an inlined body keeps the calls that were emitted into
//! it, and they still say which function they came from.
//!
//! What this costs is stated plainly rather than hidden: two clock reads and a
//! lock per call. A profiling build is slower than the program it measures,
//! and the *shape* it reports is the real one.
//!
//! # Present only when asked for — at run time, which is not the same as at
//! link time
//!
//! Nothing here *runs* in an ordinary build: codegen emits the hooks only
//! under the profiling flag, so an ordinary binary contains no call to them
//! and these statics are never touched.
//!
//! That says nothing about what the binary *carries*, and the difference is
//! the reason this module reaches for the runtime's own seams throughout —
//! `os_thread` and `os_time` rather than `std::thread` and `Instant`,
//! `os_env` and libc rather than `std::env` and `std::fs`,
//! [`crate::hash::FxBuildHasher`] rather than `RandomState`. A staticlib
//! fuses its codegen units into one object, so a symbol named here is a
//! symbol named in the object every compiled program links, and the linker
//! follows it whether or not the code that names it can ever run. Naming
//! `std::thread::Builder::spawn` in an unreachable function is enough to keep
//! `std`'s spawn hooks, its thread-name table and its backtrace printer in a
//! program whose `main` is `return 0`.

mod dump;
mod hooks;
mod interrupt;
mod registry;
mod tree;

pub use hooks::{__axle_prof_catch, __axle_prof_enter, __axle_prof_exit};
pub(crate) use hooks::{current_path, note_alloc, CallPath};
pub(crate) use registry::{snapshot, swap_frames};
pub(crate) use tree::ContextFrames;

/// Resolve everything this module reads from the environment, once, before a
/// second thread exists.
///
/// The sibling of [`crate::host::llc::prime`] and
/// [`crate::exception::verbose::prime`], called from the same place and for
/// the same reason: `os_env`'s reads are only sound while the process is
/// single-threaded, and the dump's destination is one of them.
pub(crate) fn prime() {
    dump::prime();
}

/// Whether the profiler's hooks have run in this process.
///
/// The one question another module needs to ask: `--alloc-stats`'s tally and
/// this profile are two readings of the same run, and printing both puts
/// noise on top of an answer.
pub(crate) fn is_active() -> bool {
    interrupt::armed()
}

#[cfg(test)]
mod tests {
    use super::registry::{has_tree, with_tree};
    use super::tree::{Frame, FunctionId};
    use super::*;
    use crate::os_time::Monotonic;

    /// Push one frame for `fn_id` onto this thread's live stack, the way the
    /// entry hook does, without arming the interrupt writer the hook arms.
    fn enter(fn_id: u32) {
        let fn_id = FunctionId(fn_id);
        with_tree(|tree| {
            let mut tree = tree.lock();
            let node = tree.child(fn_id);
            tree.stack.push(Frame {
                node,
                entered: Monotonic::now(),
                child_ns: 0,
            });
        });
    }

    fn live_depth() -> usize {
        with_tree(|tree| tree.lock().stack.len())
    }

    /// Each context keeps its own stack across a switch: the entering one
    /// starts from its own frames, and the leaving one finds its frames again
    /// when it comes back — none of them unwound or re-parented by the other.
    #[test]
    fn test_swap_frames_keeps_each_contexts_stack_its_own() {
        std::thread::spawn(|| {
            enter(1);
            let mut parked = ContextFrames::new();
            swap_frames(&mut parked);
            assert_eq!(
                live_depth(),
                0,
                "the entering context starts with its own, empty stack"
            );
            enter(2);
            enter(3);
            swap_frames(&mut parked);
            assert_eq!(live_depth(), 1, "the first context's one frame is back");
            assert_eq!(
                parked.frames.len(),
                2,
                "and the second context's two are parked"
            );
        })
        .join()
        .expect("the test thread ends");
    }

    /// A thread that never ran a hook has no tree, and a switch on it neither
    /// makes one nor touches what it is handed.
    #[test]
    fn test_swap_frames_on_a_thread_with_no_tree_changes_nothing() {
        std::thread::spawn(|| {
            let mut saved = ContextFrames::new();
            swap_frames(&mut saved);
            assert!(!has_tree(), "no tree was created");
            assert!(saved.frames.is_empty());
        })
        .join()
        .expect("the test thread ends");
    }

    /// A block freed on another thread is credited to the node, in the tree,
    /// that allocated it — not to whatever node of the freeing thread's tree
    /// has the same index.
    #[test]
    fn test_a_free_on_another_thread_credits_the_allocating_tree() {
        let charged = std::thread::spawn(|| {
            enter(7);
            note_alloc(64).expect("a frame is on the stack")
        })
        .join()
        .expect("the allocating thread ends");
        std::thread::spawn(move || {
            enter(9);
            let _ = note_alloc(64);
            charged.release(64);
            let mine = with_tree(|tree| tree.lock().nodes[0].live_bytes);
            assert_eq!(
                mine, 64,
                "the free was credited to the freeing thread's node"
            );
        })
        .join()
        .expect("the freeing thread ends");
        let origin = charged.tree.lock().nodes[charged.node.index()].live_bytes;
        assert_eq!(origin, 0, "the allocating node got its bytes back");
    }
}
