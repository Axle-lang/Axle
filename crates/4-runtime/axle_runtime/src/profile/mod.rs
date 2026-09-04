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
//! allows unprivileged sampling, and the machine this was written on does not.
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
//! # Present only when asked for
//!
//! Nothing here runs in an ordinary build. The hooks are emitted by codegen
//! only under the profiling flag, so a release binary contains no call to
//! them and this module's statics are never touched.

mod dump;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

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
    entered: Instant,
    /// Time spent inside this frame's callees, subtracted on exit so the
    /// node keeps *self* time.
    child_ns: u64,
}

/// One thread's tree and its live stack.
pub(crate) struct ThreadTree {
    pub(crate) nodes: Vec<Node>,
    /// `(parent, fn_id) → node`, so a repeated call path finds its node
    /// instead of growing a new one per call.
    index: HashMap<(u32, u32), u32>,
    stack: Vec<Frame>,
}

impl ThreadTree {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            index: HashMap::new(),
            stack: Vec::new(),
        }
    }

    /// The node for `fn_id` under the current top of stack, created once.
    fn child(&mut self, fn_id: u32) -> u32 {
        let parent = self.stack.last().map_or(ROOT, |f| f.node);
        if let Some(existing) = self.index.get(&(parent, fn_id)) {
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
        self.index.insert((parent, fn_id), id);
        id
    }

    /// Pop one frame and account for it.
    fn pop(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        let elapsed = frame.entered.elapsed().as_nanos() as u64;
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
type Registry = Mutex<Vec<Arc<Mutex<ThreadTree>>>>;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

thread_local! {
    /// This thread's tree, also held by the registry.
    static TREE: Arc<Mutex<ThreadTree>> = {
        let tree = Arc::new(Mutex::new(ThreadTree::new()));
        if let Ok(mut all) = registry().lock() {
            all.push(Arc::clone(&tree));
        }
        tree
    };
}

/// Set once the exit paths are armed, so arming happens on the first call and
/// not on every one.
static ARMED: AtomicBool = AtomicBool::new(false);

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
    arm_once();
    TREE.with(|tree| {
        let Ok(mut tree) = tree.lock() else {
            return 0;
        };
        let depth = tree.stack.len() as i64;
        let node = tree.child(fn_id as u32);
        if let Some(n) = tree.nodes.get_mut(node as usize) {
            n.calls = n.calls.saturating_add(1);
        }
        tree.stack.push(Frame {
            node,
            entered: Instant::now(),
            child_ns: 0,
        });
        depth
    })
}

/// Leave a function, unwinding the shadow stack to `depth`.
#[no_mangle]
pub extern "C" fn __axle_prof_exit(depth: i64) {
    TREE.with(|tree| {
        let Ok(mut tree) = tree.lock() else {
            return;
        };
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
pub(crate) fn note_alloc(bytes: u64) -> Option<u32> {
    TREE.with(|tree| {
        let mut tree = tree.lock().ok()?;
        let node = tree.stack.last()?.node;
        let n = tree.nodes.get_mut(node as usize)?;
        n.alloc_bytes = n.alloc_bytes.saturating_add(bytes);
        n.live_bytes = n.live_bytes.saturating_add(bytes as i64);
        if n.live_bytes > 0 && n.live_bytes as u64 > n.peak_live {
            n.peak_live = n.live_bytes as u64;
        }
        Some(node)
    })
}

/// Return `bytes` to the node that allocated them.
///
/// The node, not the current path: a buffer is usually freed somewhere other
/// than where it was made, and charging the free to the freeing path would
/// make the two cancel out in the wrong places and leave every long-lived
/// allocation looking like a leak in whichever function happened to release
/// something else.
pub(crate) fn note_free(node: u32, bytes: u64) {
    TREE.with(|tree| {
        if let Ok(mut tree) = tree.lock() {
            if let Some(n) = tree.nodes.get_mut(node as usize) {
                n.live_bytes = n.live_bytes.saturating_sub(bytes as i64);
            }
        }
    });
}

/// Arm the two ways a profiled program ends.
///
/// `atexit` covers a program that returns from `main`. The `SIGINT` handler
/// covers the one that does not — a game, a server, anything with a main loop
/// — which is stopped by the profiler's deadline or by the user's Ctrl-C, and
/// which would otherwise die with everything it measured still in memory.
/// That is the ordinary way to profile such a program, so it is not an edge
/// case to leave out.
fn arm_once() {
    if ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    // SAFETY: `dump::at_exit` is an `extern "C"` fn taking no arguments, which
    // is what `atexit` requires, and it only reads this module's statics.
    unsafe {
        libc::atexit(dump::at_exit);
    }
    #[cfg(unix)]
    {
        // SAFETY: `on_sigint` sets one atomic and returns — the only thing a
        // handler may safely do here.
        unsafe {
            libc::signal(libc::SIGINT, on_sigint as libc::sighandler_t);
        }
        spawn_interrupt_writer();
    }
}

/// Set by the `SIGINT` handler, read by the writer thread.
#[cfg(unix)]
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// The `SIGINT` handler: one atomic store, and nothing else.
///
/// **It must not write the dump itself.** A handler runs on whichever thread
/// took the signal, interrupting it wherever it was — and writing the dump
/// allocates, opens a file and formats. A signal that arrived while that
/// thread was inside `malloc` would deadlock against the allocator's own
/// lock, which is exactly what happened: the profile of a program stopped by
/// its deadline was empty, and the process sat until it was killed.
///
/// So the handler only says *that* it happened, and a thread with a stack of
/// its own does the work.
#[cfg(unix)]
extern "C" fn on_sigint(_sig: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// A thread that waits for the interrupt and writes the dump.
///
/// Polling rather than a self-pipe: the poll costs one relaxed load every
/// 20 ms for the life of a profiled run, and a pipe would need a file
/// descriptor and a write from the handler — one more thing that can fail
/// inside a signal.
#[cfg(unix)]
fn spawn_interrupt_writer() {
    let _ = std::thread::Builder::new()
        .name("axle-prof-writer".into())
        .spawn(|| loop {
            if INTERRUPTED.load(Ordering::SeqCst) {
                dump::write_dump();
                // The interrupted program has no reason to carry on, and
                // `_exit` skips the `atexit` hook that would write the dump a
                // second time.
                // SAFETY: ends the process; the dump is already on disk.
                unsafe { libc::_exit(130) };
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        });
}

/// Whether the profiler's hooks have run in this process.
///
/// The one question another module needs to ask: `--alloc-stats`'s tally and
/// this profile are two readings of the same run, and printing both puts
/// noise on top of an answer.
pub fn is_active() -> bool {
    ARMED.load(Ordering::SeqCst)
}

/// Every thread's tree, for the dump. Locks each in turn.
///
/// Open frames are closed first, as of now. A program stopped by its deadline
/// or by Ctrl-C has its whole stack still live — for a game, that is `main`
/// and everything under it, which is to say all of the work — and their time
/// was never accounted because their exit hooks never ran. Reading the tree
/// without closing them gives a profile in which nothing took any time, which
/// is what the first version of this produced.
pub(crate) fn snapshot() -> Vec<Vec<Node>> {
    let Ok(all) = registry().lock() else {
        return Vec::new();
    };
    all.iter()
        .filter_map(|t| {
            let mut tree = t.lock().ok()?;
            while !tree.stack.is_empty() {
                tree.pop();
            }
            Some(tree.nodes.clone())
        })
        .collect()
}
