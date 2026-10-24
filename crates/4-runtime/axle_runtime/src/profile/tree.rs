//! The calling-context tree of one thread and the shadow stack that drives it.
//!
//! Entry: [`ThreadTree::child`] and [`ThreadTree::pop`], called by the hooks
//! with the tree's lock held. Exit: nodes only grow, so a [`NodeId`] stays
//! valid in its own tree for the life of the process.

use std::collections::HashMap;

use crate::hash::FxBuildHasher;
use crate::os_time::Monotonic;

/// Index of a node in its own [`ThreadTree::nodes`]; meaningless in any other
/// tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NodeId(pub(crate) u32);

/// The parent of a thread's outermost frame.
pub(crate) const ROOT: NodeId = NodeId(u32::MAX);

impl NodeId {
    /// Position in the node vector.
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// The id the compiler minted for a function, which the dump carries in place
/// of a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FunctionId(pub(crate) u32);

impl FunctionId {
    /// The id behind the `i64` the entry hook receives. The compiler widens a
    /// `u32`, so the narrowing loses nothing a well-formed program sends.
    pub(crate) fn from_hook_argument(fn_id: i64) -> Self {
        Self(fn_id as u32)
    }
}

/// One node of the calling-context tree: a function reached by one path.
///
/// The path is the identity — `render` called from `world` is a different
/// node from `render` called from `ui`, which is the whole point of a
/// flamegraph. `parent` indexes the same `nodes` vector, with [`ROOT`] for a
/// thread's outermost frame.
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) parent: NodeId,
    pub(crate) fn_id: FunctionId,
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

/// One frame of the shadow stack.
pub(super) struct Frame {
    pub(super) node: NodeId,
    pub(super) entered: Monotonic,
    /// Time spent inside this frame's callees, subtracted on exit so the
    /// node keeps *self* time.
    pub(super) child_ns: u64,
}

/// The shadow stack of one execution context, parked while another context
/// runs on the thread.
///
/// The thread's tree is shared by every context it runs, but the **stack** is
/// not: one stack for interleaved tasks would have one task's exit unwind
/// another's frames. So the switch trades stacks ([`super::swap_frames`]).
pub(crate) struct ContextFrames {
    pub(super) frames: Vec<Frame>,
}

impl ContextFrames {
    /// The stack of a context that has entered nothing yet.
    pub(crate) const fn new() -> ContextFrames {
        ContextFrames { frames: Vec::new() }
    }
}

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
    index: HashMap<i64, NodeId, FxBuildHasher>,
    pub(super) stack: Vec<Frame>,
}

/// The map key for one call path: a parent node and the function reached from
/// it, packed so the hasher sees a single `i64`.
fn path_key(parent: NodeId, fn_id: FunctionId) -> i64 {
    ((u64::from(parent.0) << 32) | u64::from(fn_id.0)) as i64
}

impl ThreadTree {
    pub(super) fn new() -> Self {
        Self {
            nodes: Vec::new(),
            index: HashMap::default(),
            stack: Vec::new(),
        }
    }

    /// The node for `fn_id` under the current top of stack, created once.
    pub(super) fn child(&mut self, fn_id: FunctionId) -> NodeId {
        let parent = self.stack.last().map_or(ROOT, |f| f.node);
        if let Some(existing) = self.index.get(&path_key(parent, fn_id)) {
            return *existing;
        }
        let id = NodeId(self.nodes.len() as u32);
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
    pub(super) fn pop(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        let elapsed = Monotonic::now()
            .saturating_duration_since(frame.entered)
            .as_nanos() as u64;
        let self_ns = elapsed.saturating_sub(frame.child_ns);
        if let Some(node) = self.nodes.get_mut(frame.node.index()) {
            node.self_ns = node.self_ns.saturating_add(self_ns);
        }
        // The whole of this frame counts as the caller's child time, so the
        // caller keeps only what it spent itself.
        if let Some(caller) = self.stack.last_mut() {
            caller.child_ns = caller.child_ns.saturating_add(elapsed);
        }
    }
}
