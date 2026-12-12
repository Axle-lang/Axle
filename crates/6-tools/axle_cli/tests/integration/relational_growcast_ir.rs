//! IR-text guard for the widening-cast peel in the positivity discharge
//! (`axle_sema_passes::hir_analyses::bounds::relational::container::positivity`).
//!
//! A capacity grow helper `__regrow(newCap)` rebinds `cap` from an unconstrained
//! parameter, so `cap >= 1` is a class invariant exactly when *every* call site
//! passes a `>= 1` argument. Sema spells a method argument literal as a widening
//! cast — `__regrow(64)` arrives as `64 as i64` — so the discharge must look
//! through that cast or no literal capacity ever keeps the floor, and every masked
//! index in the class keeps its check.
//!
//! The two samples differ only in the argument's spelling:
//!
//!   * `relational_growcast_literal_covered.axle` — `self.__regrow(64)`, a literal
//!     under a widening cast, so the discharge fires, `cap >= 1` is published, and
//!     the masked `self.buf[slot]` in the unbounded probe elides.
//!   * `relational_growcast_unprovable_uncovered.axle` — `self.__regrow(nc)`, a
//!     parameter the analysis cannot bound, so the discharge fails and the
//!     identical access keeps its check.
//!
//! Compared at O1 on the *relative* trap count: the covered sample must carry
//! strictly fewer `axle_panic_oob` traps than the control, which must itself carry
//! at least one, or the assertion would be satisfied vacuously. Without the peel
//! the literal is a `Cast` the discharge refuses, both samples keep the trap, and
//! the counts are equal — the fail-without-fix property.

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_growcast_literal_covered.axle";
const UNPROVABLE: &str =
    "tests/samples/compile_pass/optimize/relational_growcast_unprovable_uncovered.axle";

/// The out-of-bounds traps left in a sample's raw module — one per surviving
/// bounds check on the masked access.
fn oob_traps(sample: &str) -> usize {
    let path = workspace_root().join(sample);
    let ir = emit_ir_raw(&path, OptLevel::O1).unwrap_or_else(|e| panic!("O1 emit {sample}: {e}"));
    ir.matches(&format!("@{}", symbol::PANIC_OOB)).count()
}

/// A literal grow argument keeps the field's `>= 1` floor through its widening
/// cast, so the class-invariant discharge elides the masked access the
/// unprovable-argument control keeps. Removing the cast peel from `expr_ge_one`
/// makes the covered sample refuse `64 as i64` like the control and the two
/// counts collapse to equality.
#[test]
fn test_literal_grow_argument_keeps_the_capacity_floor_through_its_cast() {
    let covered = oob_traps(COVERED);
    let unprovable = oob_traps(UNPROVABLE);

    assert!(
        unprovable > 0,
        "the unprovable-argument control must keep at least one masked check, or \
         this test measures nothing"
    );
    assert!(
        covered < unprovable,
        "a literal grow argument must discharge `newCap >= 1` through its widening \
         cast, so the masked access elides the check the parameter-argument control \
         keeps:\n\
         covered traps = {covered}, unprovable traps = {unprovable}"
    );
}
