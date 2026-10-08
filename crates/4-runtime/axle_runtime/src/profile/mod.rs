//! Calling-context profiling — where a program's time and memory go, by the
//! path that got there.
//!
//! Entry: two hooks the compiler emits into every function of a profiling
//! build, [`__axle_prof_enter`] and [`__axle_prof_exit`]. Exit: a file naming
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
mod interrupt;

use core::cell::Cell;
use core::ptr;
use std::collections::HashMap;

use crate::hash::FxBuildHasher;
use crate::os_time::Monotonic;
use crate::sync::Mutex;

/// One node of the calling-context tree: a function reached by one path.
///
/// The path is the identity — `render` called from `world` is a different
/// node from `render` called from `ui`, which is the whole point of a
/// flamegraph. `parent` is an index into the same `nodes` vector, with
/// [`ROOT`] for a thread's outermost frame.
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) parent: u32,
    pub(crate) fn_id: u32,
    pub(crate) calls: u64,
    /// Nanoseconds spent in this node and **not** in anything it called.
    pub(crate) self_ns: u64,
    /// Bytes allocated while this node was on top of the stack.
    pub(crate) alloc_bytes: u64,
    /// Bytes allocated here and not yet freed.
    pub(crate) live_bytes: i64,
    /// The high-water mark of `live_bytes`.
    pub(crate) peak_live: u64,
}

/// The parent of a thread's outermost frame.
pub(crate) const ROOT: u32 = u32::MAX;

/// One frame of the shadow stack.
struct Frame {
    node: u32,
    entered: Monotonic,
    /// Time spent inside this frame's callees, subtracted on exit so the
    /// node keeps *self* time.
    child_ns: u64,
}

/// The shadow stack of one execution context, parked while another context
/// runs on the thread.
///
/// The thread's tree is shared by every context it runs, but the **stack** is
/// not: one stack for interleaved tasks would have one task's exit unwind
/// another's frames. So the switch trades stacks ([`swap_frames`]).
pub(crate) struct ContextFrames(Vec<Frame>);

impl ContextFrames {
    /// The stack of a context that has entered nothing yet.
    pub(crate) const fn new() -> ContextFrames {
        ContextFrames(Vec::new())
    }
}

/// Exchange this thread's live shadow stack with `saved` — called on both
/// sides of a context switch with the same value, like the exception state.
///
/// A thread that never ran a hook has no tree, and nothing to trade: the swap
/// neither creates one nor touches `saved`.
pub(crate) fn swap_frames(saved: &mut ContextFrames) {
    let tree = TREE.try_with(Cell::get).unwrap_or(ptr::null());
    if tree.is_null() {
        return;
    }
    // SAFETY: a non-null `TREE` was published from a `Box::leak`, so the
    // referent lives for the process.
    let tree = unsafe { &*tree };
    core::mem::swap(&mut tree.lock().stack, &mut saved.0);
}

/// Which node of which thread's tree an allocation was charged to — what a
/// free, on whichever thread it happens, is credited back to.
///
/// The tree travels with the node because an index means nothing outside its
/// own tree: a block freed on another carrier would credit an unrelated node.
#[derive(Clone, Copy)]
pub(crate) struct Charged {
    tree: &'static Mutex<ThreadTree>,
    node: u32,
}

impl PartialEq for Charged {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.tree, other.tree) && self.node == other.node
    }
}

impl Eq for Charged {}

/// One thread's tree and its live stack.
pub(crate) struct ThreadTree {
    pub(crate) nodes: Vec<Node>,
    /// `(parent, fn_id) → node`, so a repeated call path finds its node
    /// instead of growing a new one per call.
    ///
    /// Keyed on the pair packed into one `i64`, and hashed by the crate's own
    /// [`FxBuildHasher`] rather than by `std`'s default. Both choices are the
    /// same choice: `RandomState` seeds itself from the OS, which names
    /// `std::sys::random` and a `Once` from a function the compiler emits into
    /// *every* instrumented build — and this map's keys are indices the
    /// compiler minted, never input, so the seeding those symbols pay for
    /// protects against nothing here. Packing then costs the hasher one round
    /// instead of the eight a `(u32, u32)` takes through the byte fallback.
    index: HashMap<i64, u32, FxBuildHasher>,
    stack: Vec<Frame>,
}

/// The map key for one call path: a parent node and the function reached from
/// it, packed so the hasher sees a single `i64`.
fn path_key(parent: u32, fn_id: u32) -> i64 {
    ((u64::from(parent) << 32) | u64::from(fn_id)) as i64
}

impl ThreadTree {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            index: HashMap::default(),
            stack: Vec::new(),
        }
    }

    /// The node for `fn_id` under the current top of stack, created once.
    fn child(&mut self, fn_id: u32) -> u32 {
        let parent = self.stack.last().map_or(ROOT, |f| f.node);
        if let Some(existing) = self.index.get(&path_key(parent, fn_id)) {
            return *existing;
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(Node {
            parent,
            fn_id,
            calls: 0,
            self_ns: 0,
            alloc_bytes: 0,
            live_bytes: 0,
            peak_live: 0,
        });
        self.index.insert(path_key(parent, fn_id), id);
        id
    }

    /// Pop one frame and account for it.
    fn pop(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        let elapsed = Monotonic::now()
            .saturating_duration_since(frame.entered)
            .as_nanos() as u64;
        let self_ns = elapsed.saturating_sub(frame.child_ns);
        if let Some(node) = self.nodes.get_mut(frame.node as usize) {
            node.self_ns = node.self_ns.saturating_add(self_ns);
        }
        // The whole of this frame counts as the caller's child time, so the
        // caller keeps only what it spent itself.
        if let Some(caller) = self.stack.last_mut() {
            caller.child_ns = caller.child_ns.saturating_add(elapsed);
        }
    }
}

/// Every thread's tree, so a dump can read the ones still running.
///
/// A thread touches only its own, and the lock it takes to do so is
/// uncontended — the registry is walked once, at the end. Without it a worker
/// thread that is still alive when the program exits would contribute
/// nothing, and in a program with a thread pool that is most of the work.
///
/// The registry is the sole owner of every tree and never gives one back: a
/// thread that ends leaves its measurements behind for the dump to read. So
/// the entries are borrowed `&'static`, minted by leaking a `Box` — which says
/// that lifetime out loud, where an `Arc` would imply a sharing that does not
/// exist and a release that never happens.
///
/// [`crate::sync::Mutex`] rather than `std`'s, and a plain `static` rather
/// than a `OnceLock`: its constructor is `const`, so the table needs no
/// first-use gate — and a gate is what drags `std`'s `Once`, its poisoning
/// path and the panic printer behind it into every compiled program.
static REGISTRY: Mutex<Vec<&'static Mutex<ThreadTree>>> = Mutex::new(Vec::new());

thread_local! {
    /// A borrowed pointer to the tree [`REGISTRY`] owns, never a handle that
    /// owns it.
    ///
    /// The distinction is load-bearing rather than stylistic. A thread-local
    /// whose value has drop glue makes the compiler emit a TLS teardown
    /// callback; the PE/ELF TLS directory references it, so the linker keeps
    /// it as a **root** that `--gc-sections` cannot discard; and that root
    /// reaches std's TLS teardown, its panic hook, the backtrace printer and
    /// the symbol demangler. Those are then linked into every binary the
    /// compiler produces — including one whose `main` is `return 0`, since the
    /// edge is followed at link time whether or not the callback ever runs,
    /// and a staticlib fuses its codegen units into a single object. An
    /// `Arc<Mutex<ThreadTree>>` here would carry exactly that glue.
    ///
    /// [`crate::lazy_slot`] states the same reasoning for the per-thread
    /// caches.
    static TREE: Cell<*const Mutex<ThreadTree>> = const { Cell::new(ptr::null()) };
}

/// Run `f` against this thread's tree, registering the tree on first use.
///
/// Total: the registry's lock cannot fail — [`crate::sync::Mutex`] does not
/// poison, so a thread that dies holding it is not a case this has to answer
/// for — and the tree is leaked rather than owned, so there is no allocation
/// whose release could be missed.
fn with_tree<R>(f: impl FnOnce(&'static Mutex<ThreadTree>) -> R) -> R {
    TREE.with(|slot| {
        let cached = slot.get();
        if !cached.is_null() {
            // SAFETY: published below, from a `Box::leak` — the referent has
            // `'static` lifetime by construction, so no later registry write
            // and no thread ending can invalidate this pointer.
            return f(unsafe { &*cached });
        }
        let tree: &'static Mutex<ThreadTree> = Box::leak(Box::new(Mutex::new(ThreadTree::new())));
        REGISTRY.lock().push(tree);
        slot.set(tree as *const Mutex<ThreadTree>);
        f(tree)
    })
}

/// Enter `fn_id`. Returns the stack depth to unwind to on the way out.
///
/// A **depth**, not a promise that one exit follows one entry: an exception
/// leaves a function without running its exit hook, and a token that says
/// "put the stack back to here" repairs that at the next exit of an enclosing
/// frame. A plain pop would leave the stack one deeper for the rest of the
/// program, and every path recorded after it would be wrong.
///
/// # Safety
///
/// Called by generated code with an `fn_id` the compiler minted. Nothing is
/// dereferenced, so a wrong id costs a wrong name in the report and nothing
/// else.
#[no_mangle]
pub extern "C" fn __axle_prof_enter(fn_id: i64) -> i64 {
    interrupt::arm_once();
    with_tree(|tree| {
        let mut tree = tree.lock();
        let depth = tree.stack.len() as i64;
        let node = tree.child(fn_id as u32);
        if let Some(n) = tree.nodes.get_mut(node as usize) {
            n.calls = n.calls.saturating_add(1);
        }
        tree.stack.push(Frame {
            node,
            entered: Monotonic::now(),
            child_ns: 0,
        });
        depth
    })
}

/// Leave a function, unwinding the shadow stack to `depth`.
#[no_mangle]
pub extern "C" fn __axle_prof_exit(depth: i64) {
    with_tree(|tree| {
        let mut tree = tree.lock();
        let depth = depth.max(0) as usize;
        while tree.stack.len() > depth {
            tree.pop();
        }
    });
}

/// Charge `bytes` to the call path that is executing.
///
/// Called from the allocation shims of a profiling build. An allocation made
/// before any instrumented function ran — the runtime's own start-up — has no
/// path to charge and is dropped rather than attributed to whatever ran first.
pub(crate) fn note_alloc(bytes: u64) -> Option<Charged> {
    with_tree(|owner| {
        let mut tree = owner.lock();
        let node = tree.stack.last()?.node;
        let n = tree.nodes.get_mut(node as usize)?;
        n.alloc_bytes = n.alloc_bytes.saturating_add(bytes);
        n.live_bytes = n.live_bytes.saturating_add(bytes as i64);
        if n.live_bytes > 0 && n.live_bytes as u64 > n.peak_live {
            n.peak_live = n.live_bytes as u64;
        }
        Some(Charged { tree: owner, node })
    })
}

/// Return `bytes` to the node that allocated them.
///
/// The node, not the current path: a buffer is usually freed somewhere other
/// than where it was made, and charging the free to the freeing path would
/// make the two cancel out in the wrong places and leave every long-lived
/// allocation looking like a leak in whichever function happened to release
/// something else.
pub(crate) fn note_free(charged: Charged, bytes: u64) {
    let mut tree = charged.tree.lock();
    if let Some(n) = tree.nodes.get_mut(charged.node as usize) {
        n.live_bytes = n.live_bytes.saturating_sub(bytes as i64);
    }
}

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
pub fn is_active() -> bool {
    interrupt::armed()
}

/// Every thread's tree, for the dump. Locks each in turn.
///
/// Open frames are closed first, at the snapshot's instant. A program stopped
/// by its deadline or by Ctrl-C has its whole stack still live — for a game,
/// all of the work — and those frames' exit hooks never ran: unclosed, they
/// give a profile in which nothing took any time.
pub(crate) fn snapshot() -> Vec<Vec<Node>> {
    let all = REGISTRY.lock();
    all.iter()
        .map(|t| {
            let mut tree = t.lock();
            while !tree.stack.is_empty() {
                tree.pop();
            }
            tree.nodes.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Push one frame for `fn_id` onto this thread's live stack, the way the
    /// entry hook does, without arming the interrupt writer the hook arms.
    fn enter(fn_id: u32) {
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
            assert_eq!(parked.0.len(), 2, "and the second context's two are parked");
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
            assert!(TREE.with(Cell::get).is_null(), "no tree was created");
            assert!(saved.0.is_empty());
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
            note_free(charged, 64);
            let mine = with_tree(|tree| tree.lock().nodes[0].live_bytes);
            assert_eq!(
                mine, 64,
                "the free was credited to the freeing thread's node"
            );
        })
        .join()
        .expect("the freeing thread ends");
        let origin = charged.tree.lock().nodes[charged.node as usize].live_bytes;
        assert_eq!(origin, 0, "the allocating node got its bytes back");
    }
}
