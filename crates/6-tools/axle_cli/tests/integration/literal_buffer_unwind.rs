//! Where a dynamic array literal's buffer is released when an element raises.
//!
//! A `T[]` literal targeting a dynamic slot allocates its buffer *before* it
//! evaluates any element, and the binding that owns it is written only once all
//! of them have produced their values. On the normal path the scope exit frees
//! it; on an exit taken from inside an element the buffer is still an anonymous
//! allocation and nothing in the frame names it, so it leaks — once per literal
//! reached.
//!
//! Read off `--alloc-stats` rather than the IR: the answer is a shape sema
//! rewrote, and the freed block is the only thing that says whether it did. The
//! sample corpus asserts exit codes, and a leak changes no answer and crashes
//! nothing, so it passes over the whole family without a word.
//!
//! **Buffers, not every release.** The report counts the exception object a
//! turn raises on both sides, allocated through the redirect and released by
//! the runtime, so a raising turn reads one release more than the buffers the
//! program freed. Each case below states the buffer count it owes, read through
//! [`releases_excluding_exceptions`] so the exception is named where it is
//! taken off rather than folded into the expectation. The shapes differ in one
//! element expression and in nothing else, so the numbers are comparable.

use super::alloc_stats::{build_source_and_run, releases_excluding_exceptions, AllocCounter};

/// Turns of the loop every shape runs. The buffers owed are this many and
/// nothing else — one literal per turn.
const TURNS: u64 = 100;

/// The program, with a hole for the turn count and one for the middle element.
const PROGRAM: &str = r#"
exception Boom { constructor(message : string) { super(message); } }

fn boom() : i32 ! Boom { throw Boom("x"); }
fn base() : i32 { return 1; }

fn main() : i32 {
    let mut i : i32 = 0;
    while (i < @TURNS@) {
        try {
            let xs : i32[] = [1, @ELEMENT@, 3];
            if (xs.length != 3) { return 1; }
            if (xs[0] != 1) { return 2; }
        } catch e : Boom { }
        i = i + 1;
    }
    return 0;
}
"#;

/// What the middle element does on its way to producing its value.
enum Raise {
    /// A call that throws, written as the element itself.
    Direct,
    /// The same call nested under an operator, so the raising site is not the
    /// element's root.
    Nested,
    /// Nothing — the element is a constant expression.
    Quiet,
}

impl Raise {
    /// The expression this shape writes in the element hole.
    fn element(&self) -> &'static str {
        match self {
            Raise::Direct => "boom()",
            Raise::Nested => "base() + boom()",
            Raise::Quiet => "2",
        }
    }

    /// Exceptions one turn of this shape raises: the element's call throws, or
    /// it does not.
    fn raises_per_turn(&self) -> u64 {
        match self {
            Raise::Direct | Raise::Nested => 1,
            Raise::Quiet => 0,
        }
    }

    /// Distinguishes this shape's built binary from another's.
    fn tag(&self) -> &'static str {
        match self {
            Raise::Direct => "literal_raise_direct",
            Raise::Nested => "literal_raise_nested",
            Raise::Quiet => "literal_quiet",
        }
    }
}

/// Build and run one shape, checking it answers correctly, and report how many
/// buffers it handed back: every release but the exception objects it raised.
fn frees_of(raise: Raise) -> u64 {
    let source = PROGRAM
        .replace("@TURNS@", &TURNS.to_string())
        .replace("@ELEMENT@", raise.element());
    let (code, report) = build_source_and_run(&source, AllocCounter::Counted, raise.tag());
    assert_eq!(
        code,
        Some(0),
        "the shape must still answer correctly — {}:\n{report}",
        raise.tag()
    );
    releases_excluding_exceptions(&report, TURNS * raise.raises_per_turn())
}

/// A literal whose element throws releases its buffer on the edge that element
/// leaves by.
///
/// The buffer is allocated before `boom` runs and named only after it returns,
/// so on the unwind edge nothing in the frame reaches it: the count was `0`,
/// every turn's buffer left behind.
#[test]
fn test_a_raising_element_releases_the_literals_buffer() {
    assert_eq!(
        frees_of(Raise::Direct),
        TURNS,
        "one buffer per turn, released once each — the element's unwind edge is \
         the only exit that can free them"
    );
}

/// The same verdict when the raising site sits under an operator rather than at
/// the element's root.
///
/// `base() + boom()` is one expression with a call at each end and the raise
/// under the addition. A reading that asked only whether the element *is* a
/// raising node would call this one quiet and leave its buffer behind, so this
/// case is what separates "the element's subtree unwinds" from "the element
/// raises".
#[test]
fn test_a_nested_raising_site_releases_the_literals_buffer() {
    assert_eq!(
        frees_of(Raise::Nested),
        TURNS,
        "the raise is under the element's root and still ends the turn, so the \
         walk has to reach it"
    );
}

/// A literal no element can end early releases its buffer at the scope exit, at
/// exactly the same count.
///
/// The control the two cases above are read against: it fixes what the counter
/// reports for a literal allocated and freed with nothing going wrong, so a
/// raise that changed the count is a buffer released differently rather than a
/// buffer that was never there.
#[test]
fn test_a_quiet_literal_releases_its_buffer_once_per_turn() {
    assert_eq!(
        frees_of(Raise::Quiet),
        TURNS,
        "one buffer per turn on the ordinary path — the baseline the raising \
         shapes are read against"
    );
}
