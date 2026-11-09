//! The functions the compiler emits calls to, and the allocation accounting the
//! `--alloc-stats` shims feed into the same tree.
//!
//! Entry: [`__axle_prof_enter`], [`__axle_prof_exit`] and [`__axle_prof_catch`]
//! from generated code, [`note_alloc`] / [`Charged::release`] from the allocation
//! shims. Exit: the calling thread's tree is updated under its own lock and
//! nothing else.

use core::ptr;

use super::interrupt;
use super::registry::with_tree;
use super::tree::{Frame, FunctionId, NodeId, ThreadTree};
use crate::os_time::Monotonic;
use crate::sync::Mutex;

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
        let node = tree.child(FunctionId::from_hook_argument(fn_id));
        if let Some(n) = tree.nodes.get_mut(node.index()) {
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

/// A `catch` took control back in the function that entered at `depth`: drop the
/// frames the exception abandoned and keep that function's own, which sits at
/// `depth`.
///
/// The abandoned frames are popped, not discarded, so the time the thrower spent
/// is still credited to it and to its callers up to the catching function.
#[no_mangle]
pub extern "C" fn __axle_prof_catch(depth: i64) {
    with_tree(|tree| {
        let mut tree = tree.lock();
        let own_frame_top = (depth.max(0) as usize).saturating_add(1);
        while tree.stack.len() > own_frame_top {
            tree.pop();
        }
    });
}

/// A node of a thread's call tree: the path that asked for a block when it is
/// the one an allocation was charged to, the path that returned it when it is
/// only recorded. The same pair either way, so the type is one.
pub(crate) type CallPath = Charged;

/// Which node of which thread's tree an allocation was charged to — what a
/// free, on whichever thread it happens, is credited back to.
///
/// The tree travels with the node because an index means nothing outside its
/// own tree: a block freed on another carrier would credit an unrelated node.
#[derive(Clone, Copy)]
pub(crate) struct Charged {
    pub(super) tree: &'static Mutex<ThreadTree>,
    pub(super) node: NodeId,
}

impl PartialEq for Charged {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.tree, other.tree) && self.node == other.node
    }
}

impl Eq for Charged {}

impl Charged {
    /// The `fn_id` chain, outermost first and `;`-separated, of the call path
    /// this allocation was charged to — the same rendering the dump writes, for a
    /// diagnostic that has to say where a block came from.
    pub(crate) fn call_path(self) -> Option<String> {
        let tree = self.tree.lock();
        super::dump::render_path(&tree.nodes, self.node)
    }

    /// Return `bytes` to the node that allocated them.
    ///
    /// The node, not the current path: a buffer is usually freed somewhere
    /// other than where it was made, and charging the free to the freeing path
    /// would make the two cancel out in the wrong places and leave every
    /// long-lived allocation looking like a leak in whichever function happened
    /// to release something else.
    pub(crate) fn release(self, bytes: u64) {
        let mut tree = self.tree.lock();
        if let Some(n) = tree.nodes.get_mut(self.node.index()) {
            n.live_bytes = n.live_bytes.saturating_sub(bytes as i64);
        }
    }
}

/// The call path that is executing, charged with nothing — what a diagnostic
/// records at a release so it can say later where the block went.
pub(crate) fn current_path() -> Option<CallPath> {
    with_tree(|owner| {
        let tree = owner.lock();
        let node = tree.stack.last()?.node;
        Some(Charged { tree: owner, node })
    })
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
        let n = tree.nodes.get_mut(node.index())?;
        n.alloc_bytes = n.alloc_bytes.saturating_add(bytes);
        n.live_bytes = n.live_bytes.saturating_add(bytes as i64);
        if n.live_bytes > 0 && n.live_bytes as u64 > n.peak_live {
            n.peak_live = n.live_bytes as u64;
        }
        Some(Charged { tree: owner, node })
    })
}
