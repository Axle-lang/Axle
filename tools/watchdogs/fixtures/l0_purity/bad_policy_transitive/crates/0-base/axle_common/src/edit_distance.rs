//! A mechanism module that reaches into the policy half: every kernel reading
//! it reads `limits` too.

use crate::limits;

pub fn within(distance: usize) -> bool {
    distance <= limits::SUGGESTION_MAX_EDIT_DISTANCE
}
