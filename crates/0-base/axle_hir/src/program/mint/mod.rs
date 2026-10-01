//! The program-wide `HirNodeId` space: how an id is handed out, and
//! how its uniqueness is audited.
//!
//! Node-id uniqueness is what the `HirNodeId`-keyed tables on
//! `HirProgram` rest on, so the counter is moved only through the
//! minting API here and never handed out for a caller to rewind.

pub mod node_id_alloc;
pub mod node_id_uniqueness;
