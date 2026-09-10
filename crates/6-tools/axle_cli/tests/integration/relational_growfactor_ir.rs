//! IR-text guard for the `>= 1` floor of a field whose growth factor is a local.
//!
//! A container's capacity keeps its floor through the shape of what is stored
//! into it: `self.cap = newCap` is proven when the argument at every call site is
//! `>= 1`. Written `self.cap * 2` that is a literal and reads directly; written
//!
//! ```text
//! let factor : i64 = 2;
//! if (self.cap < LIMIT) { factor = 4; }
//! self.__grow(self.cap * factor);
//! ```
//!
//! the factor is a local, and reading only the literal shape leaves the product
//! unproven. The field then loses `cap >= 1`, `mask == cap - 1` bounds nothing,
//! and **every** masked index in the class keeps a bounds check — a growth policy
//! rewritten with no behavioural change, silently paying for it.
//!
//! The two samples differ by one branch:
//!
//!   * `relational_growfactor_local_covered.axle` — every value the local can
//!     take is a positive literal, so the masked `self.buf[slot]` elides.
//!   * `relational_growfactor_local_zero.axle` — one branch puts `0` in it, so
//!     the floor is not proven and the check stays. That branch is unreachable at
//!     runtime, which is the point: the rule is flow-insensitive over the writes,
//!     so a value the local never actually takes still withdraws the floor.
//!
//! Compared at O1, on the *relative* trap count. Without the local rule both
//! samples keep the trap and the counts are equal — the fail-without-fix
//! property, and the reason the assertion is a comparison rather than `== 0`.

use axle_codegen::OptLevel;

use super::support::{emit_ir, workspace_root};

const COVERED: &str =
    "tests/samples/compile_pass/optimize/relational_growfactor_local_covered.axle";
const ZERO: &str = "tests/samples/compile_pass/optimize/relational_growfactor_local_zero.axle";

/// Out-of-bounds traps left in the emitted module.
fn traps(sample: &str) -> usize {
    let path = workspace_root().join(sample);
    let ir = emit_ir(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {sample}: {e}"));
    ir.matches("call void @axle_panic_oob").count()
}

#[test]
fn test_growfactor_local_positive_elides_the_masked_write() {
    let covered = traps(COVERED);
    let zero = traps(ZERO);
    assert!(
        covered < zero,
        "a growth factor whose every written value is a positive literal must keep \
         the capacity's `>= 1` floor, so the masked write elides: covered={covered} \
         traps, control={zero}"
    );
    assert_eq!(
        covered, 0,
        "the masked write is the only checked access in the covered sample"
    );
}

#[test]
fn test_growfactor_local_reaching_zero_keeps_the_check() {
    assert!(
        traps(ZERO) > 0,
        "a factor one branch can set to `0` proves no floor — the masked write \
         must keep its check even though that branch is unreachable at runtime"
    );
}
