//! IR-text guard for the element interval of a table whose stores read the table
//! itself (`hir_analyses::bounds::range::sealed_tables::inductive`).
//!
//! `ways[a] = (ways[a - 1] + ways[a - 2]) % 1000000007` is a dynamic-programming
//! recurrence: codegen lowers a signed `%` by a constant to a multiply-high
//! sequence (`%magic.mulhi`, a 128-bit product), and to a single `urem` when sema
//! proved both operands non-negative. The pair:
//!
//!   * `modular_table_recurrence_proven.axle` - the cells start at zero and one
//!     and every store is below the modulus, so the sum is non-negative and the
//!     remainder is the unsigned one.
//!   * `modular_table_recurrence_negative_keeps_signed_rem.axle` - the cells start
//!     at -5, a negative sum has a negative remainder, and the signed sequence must
//!     stay.
//!
//! Read raw, scoped to `main`: the proof is a property of what codegen emitted
//! for that `%`, and the optimiser would fold either form into the same machine
//! sequence for a constant divisor. Both samples exit through a comparison
//! against a second computation of the sequence, so the runtime corpus sees a
//! wrong remainder as an exit code.

use super::support::{function_body, raw_ir};

const PROVEN: &str = "tests/samples/compile_pass/optimize/modular_table_recurrence_proven.axle";
const NEGATIVE: &str =
    "tests/samples/compile_pass/optimize/modular_table_recurrence_negative_keeps_signed_rem.axle";

/// Lines of `main` in the raw module of `sample` that contain `instruction`.
fn instructions_in_main(sample: &str, instruction: &str) -> usize {
    let ir = raw_ir(sample);
    function_body(&ir, "main")
        .lines()
        .filter(|l| l.contains(instruction))
        .count()
}

/// The 128-bit products of the signed multiply-high sequence.
fn signed_magic_products(sample: &str) -> usize {
    instructions_in_main(sample, "= mul i128")
}

fn unsigned_remainders(sample: &str) -> usize {
    instructions_in_main(sample, "= urem i64")
}

#[test]
fn test_table_recurrence_bounded_by_its_modulus_takes_the_unsigned_remainder() {
    let signed = signed_magic_products(PROVEN);
    let unsigned = unsigned_remainders(PROVEN);
    assert_eq!(
        signed, 0,
        "every cell is in [0, M - 1], so the sum of two is non-negative and the `%` \
         needs no multiply-high sequence: {signed} left"
    );
    assert!(
        unsigned > 0,
        "the `%` must still be there, as an unsigned remainder — a program with no \
         remainder at all would pass the assertion above"
    );
}

#[test]
fn test_table_recurrence_over_negative_cells_keeps_the_signed_remainder() {
    let signed = signed_magic_products(NEGATIVE);
    assert!(
        signed > 0,
        "a negative sum has a negative remainder, so the signed multiply-high \
         sequence must stay — without this half the proven assertion would also pass \
         on a compiler that made every `%` unsigned"
    );
}
