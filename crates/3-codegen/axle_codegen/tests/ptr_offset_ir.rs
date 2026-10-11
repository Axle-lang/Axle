//! IR-shape gate for the pointer-offset fold.
//!
//! `(p as i64 + k) as ptr<T>` is a byte offset spelled as an integer round trip:
//! `ptrtoint` the base, add `k`, `inttoptr` the sum. The result is a pointer with
//! no provenance — every access through it blocks the alias analysis, the
//! hoisting and the vectoriser. Sema folds the chain (`hir_passes::ptr_offset`)
//! into the address `base + k` bytes, and the back end emits it through the
//! in-bounds GEP door.
//!
//! The property is only observable in the *emitted* IR and only through the real
//! front end — a hand-built `HirProgram` proves agreement with the test author's
//! model of sema, not with sema. So both assertions run on the module codegen
//! wrote, per `common`.
//!
//! The second half matters as much as the first: a `Reinterpret` that is **not**
//! part of such a chain — `addr as ptr<T>` on an integer that never came from a
//! pointer — is the author asking for an address, and must keep its `inttoptr`.
//! A fold that reshaped those would be rewriting a program it was not asked to.

mod common;

use std::cell::Cell;

use common::{merged_stdlib_metadata, raw_ir_of, sweep_corpus};

/// The canonical chain, kept live by reading through the offset pointer: the
/// source the fold exists for.
const ROUND_TRIP: &str = r#"
use std::ffi::libc::mem::libc_malloc;

fn main() : i32 {
    let raw : ptr = libc_malloc(2);
    let mut sum : i32 = 0;
    unsafe {
        let p : ptr<i8> = raw as ptr<i8>;
        let mut q : ptr<i8> = (p as i64 + 1) as ptr<i8>;
        *q = 5 as i8;
        sum = (*q) as i32;
    }
    return sum;
}
"#;

/// The escape hatch: an integer that never came from a pointer, cast to one.
/// `bufferAddr` makes the address a runtime value, so the `inttoptr` is not a
/// constant the front end could fold away.
const BARE_INT_TO_PTR: &str = r#"
use std::text::bufferAddr;

fn main() : i32 {
    let buf : i8[] = malloc<i8>(8);
    let addr : i64 = bufferAddr(buf);
    let mut sum : i32 = 0;
    unsafe {
        let mut q : ptr<i8> = addr as ptr<i8>;
        *q = 5 as i8;
        sum = (*q) as i32;
    }
    return sum;
}
"#;

/// The folded chain reaches emission as `getelementptr inbounds i8`, with no
/// `inttoptr` surviving anywhere in the module.
#[test]
fn test_ptr_offset_round_trip_emits_an_inbounds_byte_gep() {
    let ir = raw_ir_of(ROUND_TRIP, &merged_stdlib_metadata()).expect("the chain must compile");

    assert!(
        ir.contains("getelementptr inbounds i8, ptr"),
        "the offset must reach emission as an in-bounds byte GEP:\n{ir}"
    );
    assert_eq!(
        ir.matches("inttoptr").count(),
        0,
        "the fold must remove the round trip; a surviving `inttoptr` is the \
         provenance loss this exists to remove:\n{ir}"
    );
}

/// The escape hatch is not touched: a bare `i64 → ptr` cast keeps its
/// `inttoptr`, because the integer carries no base to offset from. That the
/// node is left alone — rather than merely coming out the same — is the sema
/// unit test's half (`ptr_offset::tests::test_bare_ptr_to_int_cast_is_not_folded`);
/// here the module must still carry the instruction.
#[test]
fn test_bare_int_to_ptr_cast_keeps_its_inttoptr() {
    let ir =
        raw_ir_of(BARE_INT_TO_PTR, &merged_stdlib_metadata()).expect("the bare cast must compile");

    assert!(
        ir.contains("inttoptr i64"),
        "an `i64 → ptr` cast of a non-pointer must keep its `inttoptr`:\n{ir}"
    );
}

/// A corpus sweep for the same escape hatch: some `compile_pass` sample casts a
/// plain integer to a pointer (`addr as ptr<u32>` in the raw-pointer samples),
/// and no fold may have reshaped it away.
///
/// A total of zero is not "the fold worked" — it is the fold reaching casts it
/// must leave, which this asserts against.
#[test]
fn test_bare_int_to_ptr_cast_survives_across_the_corpus() {
    let total = Cell::new(0usize);
    sweep_corpus(|_name, ir| total.set(total.get() + ir.matches("inttoptr").count()));
    assert!(
        total.get() > 0,
        "no `inttoptr` survives anywhere in the corpus — the fold is reshaping \
         casts it must leave alone"
    );
}
