//! Probes the sample-level tests read the recognisers through.

use axle_hir::program::HirProgram;

use super::write::bounded_writes;

/// The names of the functions the **write** channel recognises as bounded-write
/// accessors — the stamped shape plus the width and element facts the consumer
/// gates on, before any proof discharges anything.
///
/// The two halves fail independently and hide each other: a recogniser that
/// matches nothing looks exactly like a proof that discharges nothing. A test on
/// the end-to-end elision can only say "nothing happened"; this says *which*
/// shapes were accepted.
pub(crate) fn recognised_bounded_writes(program: &HirProgram) -> Vec<String> {
    let mut names: Vec<String> = bounded_writes(program)
        .keys()
        .filter_map(|fid| program.functions.get(fid.0 as usize))
        .map(|f| f.name.clone())
        .collect();
    names.sort();
    names
}
