//! Where an array's or buffer's length comes from — what an access compares
//! its index against.
//!
//! [`len_source`] completes the stamp on the declaration side, [`buf_count`]
//! invalidates it on a re-binding, [`field_len`] refines a field-rooted
//! receiver to a constant, and [`length_narrowing`] reads the finished stamp
//! to shrink an index. The order among the first three is load-bearing and
//! stated in [`super::schedule`].

pub(crate) mod buf_count;
pub(crate) mod field_len;
pub(crate) mod len_source;
pub(crate) mod length_narrowing;
