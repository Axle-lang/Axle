//! Where every thread's tree lives: the process-wide registry that owns them,
//! the thread-local pointer that finds one's own, and the reads that cross
//! threads (a context switch's stack trade, the dump's snapshot).
//!
//! Entry: [`with_tree`], which registers a thread's tree on first use. Exit:
//! trees are leaked, never freed, so a thread that ends leaves its
//! measurements for the dump.

use core::cell::Cell;
use core::ptr;

use super::tree::{ContextFrames, Node, ThreadTree};
use crate::sync::Mutex;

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
pub(super) fn with_tree<R>(f: impl FnOnce(&'static Mutex<ThreadTree>) -> R) -> R {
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
    core::mem::swap(&mut tree.lock().stack, &mut saved.frames);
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

/// Whether this thread has a registered tree.
#[cfg(test)]
pub(super) fn has_tree() -> bool {
    !TREE.with(Cell::get).is_null()
}
