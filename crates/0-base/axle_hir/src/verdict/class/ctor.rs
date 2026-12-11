//! What the constructor-inlining pass did with one allocation site.
//!
//! Carried by [`crate::HirAllocation`]; written by `axle_sema`'s constructor
//! inlining, read by codegen's allocation lowering and by the sema passes that
//! ask where a container's fields were first written — `drop_insertion`'s
//! field-store rule and the owned-graph stack promotion.

use serde::{Deserialize, Serialize};

/// Whether this allocation site still owes a constructor call.
///
/// Both errors are visible at run time and neither is subtle: emitting the call
/// for a site whose constructor body was already spliced in runs the constructor
/// twice, and skipping it for a site that was not spliced leaves the object
/// unconstructed. The fact rides on the allocation node so a cloned or inlined
/// subtree carries its own answer.
///
/// # Which way "conservative" runs
///
/// [`CtorDisposition::Invoked`] emits the call. It is the shape every allocation
/// has before the inlining pass runs, so an un-run pass constructs every object
/// exactly once — correct, merely uninlined. It is only wrong for a site the
/// pass *did* splice, and the pass rewrites the field in the same step it
/// splices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CtorDisposition {
    /// The constructor is called normally. The default, and what an un-run
    /// inlining pass leaves behind.
    #[default]
    Invoked,
    /// The constructor's body was spliced into this site as field-initialising
    /// statements. Codegen still emits the allocation, the zeroing and the RTTI
    /// header — but not the call.
    InlinedAtSite,
    /// The class registers no constructor, so there is no call to emit and
    /// nothing was inlined.
    NoConstructor,
}

impl CtorDisposition {
    /// Whether codegen emits the constructor invocation at this site.
    pub fn emits_call(self) -> bool {
        matches!(self, CtorDisposition::Invoked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ctor_disposition_default_invokes_the_constructor_once() {
        let d = CtorDisposition::default();
        assert_eq!(d, CtorDisposition::Invoked);
        assert!(d.emits_call());
    }

    #[test]
    fn test_ctor_disposition_spliced_and_absent_both_suppress_the_call() {
        // They suppress it for opposite reasons — one because the body is
        // already here, one because there is no body — and a dump must separate
        // them, which a single boolean cannot.
        assert!(!CtorDisposition::InlinedAtSite.emits_call());
        assert!(!CtorDisposition::NoConstructor.emits_call());
        assert_ne!(
            CtorDisposition::InlinedAtSite,
            CtorDisposition::NoConstructor
        );
    }

    #[test]
    fn test_ctor_disposition_round_trips_through_bincode() {
        let cfg = bincode::config::standard();
        for d in [
            CtorDisposition::Invoked,
            CtorDisposition::InlinedAtSite,
            CtorDisposition::NoConstructor,
        ] {
            let bytes = bincode::serde::encode_to_vec(d, cfg).expect("encode");
            let (back, _): (CtorDisposition, usize) =
                bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
            assert_eq!(back, d);
        }
    }
}
