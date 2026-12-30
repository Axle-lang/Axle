//! What an expression allocates and where its storage comes from: the
//! allocation a node is, its tier and placement, the proof on an array count,
//! the buffer a reallocation supersedes, and what fills a buffer or an aggregate.

pub mod aggregate_flow;
pub mod allocation;
pub mod allocation_site;
pub mod arena_placement;
pub mod buffer_fill;
pub mod count_proof;
pub mod literal_block;
pub mod new_array;
pub mod owned_value;
pub mod realloc;
pub mod storage_origin;
