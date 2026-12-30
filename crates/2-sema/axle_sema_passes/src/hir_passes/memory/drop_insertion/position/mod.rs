//! Where a block or a store sits, and whether anybody reads its value.
//!
//! Entry: a node and the position it is met in. Exit: a named position. The tables of
//! `program` and the steps of `walk` and `reclaim` read the same answer, and nothing here
//! reads any of them.

mod block_position;
pub(super) mod discarded_value;
mod store_site;

pub(super) use block_position::BlockPosition;
pub(super) use store_site::StoreSite;
