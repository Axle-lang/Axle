//! The control-flow regions: each door, its edges, and that a refusal changes nothing.

mod cond_branch;
mod cond_guard;
mod counted_loop;
mod diamond;
mod fast_path;
mod guard_chain;
mod loop_skeleton;
mod null_guard;
mod refusal_changes_nothing;
mod region_edges;
mod synth_fn;
mod tag_routes;
mod tag_switch;
