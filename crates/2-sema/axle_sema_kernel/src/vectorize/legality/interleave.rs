//! The rule for a buffer read a record at a time.
//!
//! Entry: every load of the body, in body order, and the buffers it stores
//! into. Exit: `Ok`, or the reason a wide read of whole records would not be
//! the scalar loop's reads.
//!
//! A read at a stride takes a whole record at once, so the records it reads
//! must be wholly the loop's own to read:
//!
//! - the members the body reads, per `(buffer, stride)`, cover the record: the
//!   wide read then touches exactly the elements the scalar iterations read,
//!   and no neighbour the scalar loop never reached;
//! - no buffer read at a stride may be one the body writes: the wide read comes
//!   before the stores of its chunk, where a later lane's read would have
//!   followed an earlier lane's write. Distinct is the caller's proof; any
//!   other pair may overlap.

use super::loads::{PlacedLoad, PlacedStore};
use crate::vectorize::access::AccessShape;
use crate::vectorize::description::{BufferId, Loop};
use crate::vectorize::refusal::Refusal;

/// The members of one record layout the body reads, as a set of bits.
struct RecordReads {
    buffer: BufferId,
    stride: u32,
    members: u32,
}

/// Check every record read of `loads` against the stores of the body.
pub(in crate::vectorize) fn check_interleaving(
    loop_: &Loop,
    loads: &[PlacedLoad],
    stores: &[PlacedStore],
) -> Result<(), Refusal> {
    let mut records: Vec<RecordReads> = Vec::new();

    for load in loads.iter().map(|load| &load.site) {
        let AccessShape::Member { stride, member } = load.shape else {
            continue;
        };

        if stores
            .iter()
            .any(|store| loop_.may_alias(load.buffer, store.buffer))
        {
            return Err(Refusal::InterleavedBufferMayBeWritten);
        }

        let seen = bit_of(member)?;
        match records
            .iter_mut()
            .find(|read| read.buffer == load.buffer && read.stride == stride)
        {
            Some(read) => read.members |= seen,
            None => records.push(RecordReads {
                buffer: load.buffer,
                stride,
                members: seen,
            }),
        }
    }

    for read in records {
        let whole = bit_of(read.stride)? - 1;
        if read.members != whole {
            return Err(Refusal::InterleaveGroupHasGap);
        }
    }

    Ok(())
}

/// The bit standing for member `member` in a record's set of members read.
fn bit_of(member: u32) -> Result<u32, Refusal> {
    1u32.checked_shl(member)
        .ok_or(Refusal::MalformedDescription)
}
