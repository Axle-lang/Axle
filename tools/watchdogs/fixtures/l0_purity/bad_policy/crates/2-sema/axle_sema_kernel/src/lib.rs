//! A kernel reading Axle's object layout out of the half of `axle_common` it
//! is allowed to depend on. The dependency edge is legitimate; this use of it
//! is not — `ARRAY_CAP_OFFSET` names where a field of an *Axle* array lives,
//! which is the policy R-09 keeps above the kernel.
//!
//! No Axle type name appears anywhere below, which is why the type scan reads
//! this as clean.

use axle_common::limits::ARRAY_CAP_OFFSET;

/// The byte the allocation of a payload begins at.
pub fn base_of(payload: i64) -> i64 {
    payload + ARRAY_CAP_OFFSET
}
