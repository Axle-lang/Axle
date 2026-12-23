//! `await Future::all(..)`: a frame of its own over an array of handles.
//!
//! [`create`] builds and registers it, [`resume`] is the state machine that polls
//! each handle, and [`narrow`] turns the collected words into the array.

pub(super) mod create;
pub(super) mod narrow;
pub(super) mod resume;
