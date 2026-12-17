//! What a caller says to the vectorisation engine: the description of its
//! loop, the lane-wise operators a node computes with, how an access moves with
//! the induction, and the width and class of one lane.
//!
//! Entry: nothing — this is vocabulary, it decides nothing. Exit: the types a
//! caller builds a [`description::Loop`] from.

pub mod access;
pub mod description;
pub mod lane;
pub mod operators;
