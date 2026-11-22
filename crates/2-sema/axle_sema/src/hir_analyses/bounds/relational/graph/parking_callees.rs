//! The functions whose call may park the caller's task, lifted off the
//! program for the field-barrier scan.
//!
//! While a frame is parked another task holding the object through a `Shared`
//! may rebind any of its fields, so a relation over a field cannot outlive a call
//! that parks, whatever the call was handed. The fact is the suspension fixpoint
//! `axle_hir_facts` already derives for E0767 — a native's `@wait(parks)`, an
//! `await` on the frame, or a call to either, transitively — read once per
//! program rather than re-derived here.
//!
//! **Entry**: a lowered program. **Exit**: an owned set the units can hold while
//! the stamping walk borrows the program mutably.
//!
//! **Which way it errs**: toward parking. A function whose frame reaches a call
//! the program cannot name (a function value, an import) is in the set, since
//! any body may sit behind it; and when the suspension graph cannot be built every
//! function is in the set. A wrongly parking function only keeps a check; a
//! wrongly returning one is an out-of-bounds read.

use std::collections::HashSet;

use axle_hir::{FunctionId, HirProgram};
use axle_hir_facts::call::from_hir::TraitPolicy;
use axle_hir_facts::call::suspending::{self, FrameSuspension};
use axle_hir_facts::call::trait_rows::TraitRows;

/// Every function a call to which may let another task run before it returns.
#[derive(Debug, Default)]
pub(crate) struct ParkingCallees {
    functions: HashSet<FunctionId>,
}

impl ParkingCallees {
    /// Derive the set from the suspension fixpoint over `program`.
    ///
    /// Trait slots are expanded over the implementor rows the way the E0767
    /// check expands them, so a body that parks behind a trait call is found.
    pub(crate) fn of(program: &HirProgram) -> Self {
        let rows = TraitRows::of(program);
        let ids = program.functions.iter().map(|f| f.id);
        let functions = match suspending::derive(program, TraitPolicy::Expand(&rows)) {
            Ok(frames) => ids
                .filter(|&fid| {
                    frames.frame_suspension(fid) == FrameSuspension::Suspends
                        || frames.frame_reaches_unnameable(program, fid)
                })
                .collect(),
            Err(_) => ids.collect(),
        };
        Self { functions }
    }

    /// A set naming exactly `functions`, for a scan test that needs a parking
    /// callee without compiling a program.
    #[cfg(test)]
    pub(crate) fn naming(functions: impl IntoIterator<Item = FunctionId>) -> Self {
        Self {
            functions: functions.into_iter().collect(),
        }
    }

    /// Whether a call to `fid` may park the caller.
    pub(crate) fn contains(&self, fid: FunctionId) -> bool {
        self.functions.contains(&fid)
    }
}

#[cfg(test)]
mod tests {
    use super::ParkingCallees;
    use crate::tests::{analyze_code, user_fn};

    /// A function that awaits, and the function that calls it, park; a function
    /// that only computes does not. Reddens when the set stops following the call
    /// chain of a suspension.
    #[test]
    fn test_parking_callees_follow_a_suspension_through_its_callers() {
        let hir = analyze_code(
            "use std::concurrent::Async;\n\
             fn waits() : i32 { await Async::sleep(1); return 1; }\n\
             fn relays() : i32 { return waits(); }\n\
             fn computes() : i32 { return 2; }\n\
             fn main() : i32 { return 0; }\n",
        )
        .expect("the guard program must compile");
        let parking = ParkingCallees::of(&hir);
        assert!(parking.contains(user_fn(&hir, "waits").id));
        assert!(parking.contains(user_fn(&hir, "relays").id));
        assert!(!parking.contains(user_fn(&hir, "computes").id));
    }
}
