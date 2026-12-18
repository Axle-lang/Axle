//! Where an array's or buffer's length comes from — what an access compares
//! its index against.
//!
//! [`len_source`] completes the stamp on the declaration side, downgrading a
//! re-bound local's count to the header, and [`field_len`] refines a
//! field-rooted receiver to a constant. The order between the two is
//! load-bearing and stated in [`super::schedule`].

mod declarations;
#[cfg(test)]
mod declarations_tests;
pub(crate) mod entry_counts;
pub(crate) mod field_len;
pub(crate) mod len_source;
