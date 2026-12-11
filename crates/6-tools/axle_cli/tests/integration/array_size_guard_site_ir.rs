//! IR-text guard that asks **which site** an array byte-size computation
//! belongs to, rather than how many of them the module holds.
//!
//! One formula — `count * sizeof(T) + ARRAY_HEADER_SIZE` — is emitted at two
//! kinds of site with opposite answers about the overflow trap
//! ([`axle_codegen`]'s `CountBound`): an allocation from an unbounded count
//! keeps the checked pair, and a teardown recomputing the total from a live
//! `[capacity|length]` header discharges it, because the allocation that wrote
//! that capacity already proved the total fits.
//!
//! Counting `umul.with.overflow` across a module cannot separate those. The
//! count matches whether the guard sits at the allocation or at the teardown,
//! so a change that moved it from the first to the second keeps every tally
//! intact while removing the only guard that was load-bearing. The sibling
//! module [`super::new_array_count_guard_ir`] works around that by *constructing*
//! samples in which only one kind of site can emit anything ("the allocation
//! folds to a literal, so every checked multiply left in the module is a
//! free's") — a property of the sample, which the next edit to that sample
//! silently retires.
//!
//! The axis here is the module's own use-def chain, which survives inlining:
//! take the byte-size operand of each `@malloc` / `@__axle_runtime_huge_free`
//! call and look at the instruction that defines it. An `extractvalue` off
//! `@llvm.uadd.with.overflow.i64` is a guarded total; a plain `add` is an
//! unguarded one; a literal is a folded one. That is the same question the
//! function name would answer if the functions still existed at the opt level
//! the module is read at — and they do not, since a straight-line constructor
//! is inlined into its caller.

use std::collections::HashMap;

use axle_common::abi::symbol;

use axle_codegen::OptLevel;

use super::support::{call_needle, emit_ir, workspace_root};

/// A constructor allocating from an unbounded count and a synthesised
/// destructor releasing the same buffer: both size computations, same module.
const TWO_SITES: &str =
    "tests/samples/compile_pass/optimize/array_size_guard_sites_are_distinct.axle";
/// A literal-count allocation, whose total folds in codegen before any
/// intrinsic is reachable.
const FOLDED: &str =
    "tests/samples/compile_pass/optimize/dynamic_array_free_needs_no_overflow_guard.axle";
/// A count the interval pass bounded, in a buffer a class field keeps past its
/// frame, so the allocation is a libc call whose own trap is discharged by a
/// proven ceiling rather than by folding. A buffer only its frame reaches lives
/// in the frame's arena and never reaches `@malloc` at all.
const CEILING: &str = "tests/samples/compile_pass/optimize/new_array_count_bounded_in_a_field.axle";

/// How the byte-size operand of an allocation / release call was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TotalShape {
    /// `extractvalue` off `@llvm.uadd.with.overflow.i64` — the checked pair
    /// with its trap.
    Checked,
    /// A plain `add` / `mul` instruction — the trap was discharged.
    Bare,
    /// An immediate literal — the whole total folded at compile time.
    Folded,
}

/// The emitted module. Read at `O1`: enough to inline the straight-line
/// constructor (which is what makes the function-name axis useless and this
/// one necessary) without the aggressive rewrites that would renumber the
/// chain past recognition.
fn module(sample: &str) -> String {
    let path = workspace_root().join(sample);
    emit_ir(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {sample}: {e}"))
}

/// Map every SSA name in the module to the text of the instruction defining it.
fn definitions(ir: &str) -> HashMap<String, String> {
    ir.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (lhs, rhs) = line.split_once(" = ")?;
            let name = lhs.strip_prefix('%')?;
            Some((name.to_string(), rhs.to_string()))
        })
        .collect()
}

/// The byte-size argument of every call to `callee`, as the shape of the
/// instruction that produced it.
///
/// The argument is the last `i64` operand of the call — the only one for
/// `@malloc`, the length for `@__axle_runtime_huge_free(ptr, i64)`. A literal
/// there is [`TotalShape::Folded`]; an SSA name is resolved through
/// [`definitions`], and once through an `extractvalue` to the intrinsic that
/// fed it, since the checked pair's total is always read out of the aggregate
/// the intrinsic returns.
fn total_shapes(ir: &str, callee: &str) -> Vec<TotalShape> {
    let defs = definitions(ir);
    ir.lines()
        .filter(|l| l.contains(callee) && l.contains("call") && !l.contains("declare"))
        .filter_map(last_i64_operand)
        .map(|operand| classify(&defs, &operand))
        .collect()
}

/// [`total_shapes`] over every array allocation call: a zeroed buffer is one
/// `calloc` member of the byte total, an unzeroed one a `malloc`.
fn allocation_shapes(ir: &str) -> Vec<TotalShape> {
    let mut shapes = total_shapes(ir, &call_needle(symbol::MALLOC));
    shapes.extend(total_shapes(ir, &call_needle(symbol::CALLOC)));
    shapes
}

/// The final `i64 <operand>` of a call instruction's argument list.
fn last_i64_operand(line: &str) -> Option<String> {
    let args = line.rsplit_once('(')?.1;
    let args = args.split_once(')').map(|(a, _)| a).unwrap_or(args);
    args.split(',')
        .filter_map(|arg| arg.trim().strip_prefix("i64 "))
        .next_back()
        .map(|v| v.trim().to_string())
}

/// Classify one byte-size operand by walking back to what defined it.
fn classify(defs: &HashMap<String, String>, operand: &str) -> TotalShape {
    let Some(name) = operand.strip_prefix('%') else {
        return TotalShape::Folded;
    };
    let Some(def) = defs.get(name) else {
        // A value with no definition in this module is a parameter or a global
        // — neither is a total this compiler computed, so it cannot be read as
        // a discharged guard.
        return TotalShape::Bare;
    };
    if let Some(rest) = def.strip_prefix("extractvalue ") {
        // `extractvalue { i64, i1 } %arr.size.add, 0` — the aggregate is the
        // first `%`-prefixed token. Splitting on commas would find the one
        // inside the struct type instead, and read the guard as absent.
        let aggregate = rest
            .split_whitespace()
            .find(|t| t.starts_with('%'))
            .map(|t| t.trim_end_matches(','))
            .unwrap_or_default();
        return match aggregate.strip_prefix('%').and_then(|n| defs.get(n)) {
            Some(src) if src.contains("with.overflow") => TotalShape::Checked,
            _ => TotalShape::Bare,
        };
    }
    TotalShape::Bare
}

/// The load-bearing half: an allocation whose count nothing bounds must have
/// its byte total produced by the checked pair, and the teardown of that same
/// buffer must not.
///
/// Both sites live in one module and, after inlining, in one function — so a
/// module-wide count of `umul.with.overflow` reports `1` whichever of the two
/// emitted it. Reading the operand chain says which.
#[test]
fn test_unbounded_allocation_is_checked_while_its_teardown_is_not() {
    let ir = module(TWO_SITES);

    let allocs = allocation_shapes(&ir);
    assert!(
        !allocs.is_empty(),
        "the sample must reach `@malloc` or `@calloc` — with no allocation site the \
         assertions below compare nothing"
    );
    assert!(
        allocs.iter().all(|s| *s == TotalShape::Checked),
        "an allocation from a count nothing bounds must size itself through \
         the checked pair; got {allocs:?}"
    );

    let frees = total_shapes(&ir, &call_needle(symbol::HUGE_FREE));
    assert!(
        !frees.is_empty(),
        "the sample must reach the tier-dispatching release — with no teardown \
         site this test would pass on a compiler that emits none"
    );
    assert!(
        frees.iter().all(|s| *s != TotalShape::Checked),
        "a teardown must never size itself through the checked pair — the total \
         a completed allocation proved cannot overflow; got {frees:?}"
    );
    assert!(
        frees.iter().all(|s| *s == TotalShape::Folded),
        "a build that does not report freed sizes passes the release a constant, \
         not a header-derived total; got {frees:?}"
    );
}

/// A literal count folds in codegen, ahead of `CountBound` entirely — LLVM
/// rejects `mul` / `add` constant *expressions* in bitcode, so the total must
/// arrive at the call as an immediate rather than as either kind of
/// instruction.
#[test]
fn test_literal_count_allocation_passes_a_folded_total() {
    let ir = module(FOLDED);
    let allocs = allocation_shapes(&ir);
    assert!(
        !allocs.is_empty(),
        "the sample must reach `@malloc` or `@calloc`, or nothing below is measured"
    );
    assert!(
        allocs.iter().all(|s| *s == TotalShape::Folded),
        "a literal-count allocation's byte total must be an immediate; \
         got {allocs:?}"
    );
}

/// The third shape, and the one the two above cannot produce: a *dynamic*
/// count whose ceiling the interval pass proved. The total is a real
/// instruction — nothing folded — and it is a bare one, because
/// `ceiling * sizeof(T) + header` was shown to fit.
///
/// Read together with `test_unbounded_allocation_is_checked_while_its_teardown_is_not`,
/// this is what pins the discharge to the *proof* rather than to the site: the
/// same allocation site emits `Checked` without a ceiling and `Bare` with one.
#[test]
fn test_ceiling_bounded_allocation_passes_a_bare_total() {
    let ir = module(CEILING);
    let allocs = allocation_shapes(&ir);
    assert!(
        !allocs.is_empty(),
        "the sample must reach `@malloc` or `@calloc`, or nothing below is measured"
    );
    assert!(
        allocs.iter().all(|s| *s != TotalShape::Checked),
        "a count proven at most 1023 cannot overflow `count * 8 + header`, so \
         the allocation must not size itself through the checked pair; \
         got {allocs:?}"
    );
}
