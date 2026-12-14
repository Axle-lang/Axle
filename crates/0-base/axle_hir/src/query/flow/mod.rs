//! How control and values leave a body: jumps and terminators, where a result
//! comes from, the call a value is the result of, a range's constant trip count,
//! whether a body holds a loop, and the boolean probes and counts over a subtree.

pub mod call_result;
pub mod control_flow;
pub mod loop_presence;
pub mod probes;
pub mod return_sites;
pub mod search;
pub mod statement_count;
pub mod trip_count;
