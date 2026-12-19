//! What is settled about an allocation where it is made: its strategy, its
//! shape, whether it outlives its scope or stays in its frame, and what it
//! releases when its constructor raises.

pub mod abandoned;
pub mod alloc_strategy;
pub mod allocation_shape;
pub mod confinement;
pub mod escape;
pub mod fill_elision;
