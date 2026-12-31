//! What a value is owed when it is released: the shape of its release, a
//! coroutine's pieces, an array's elements and the evidence their release
//! requires, an enum's payload, a value nobody consumes, what a call leaves its caller,
//! the decrement that frees, the shared release of a trait's objects, what a launch
//! owes an argument, the way a value leaves its frame, and who releases the block a
//! constructor abandons by raising.

pub mod departure_kind;
pub mod element_cleanup;
pub mod element_ownership;
pub mod enum_payload;
pub mod frame_drop;
pub mod handed_release;
pub mod inline_slots;
pub mod last_drop;
pub mod release_shape;
pub mod returned_storage;
pub mod trait_release;
pub mod unwind_owner;
pub mod value_release;
